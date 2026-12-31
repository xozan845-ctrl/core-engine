//! Cliente RabbitMQ (AD-02/AD-04): exchanges topic, DLQ, reintentos y
//! publicación confirmada con timeouts.
//!
//! Los mensajes que agotan `REINTENTOS_MAXIMOS` no se descartan: el poller los
//! aparca de forma durable en `<schema>.dead_letters` mediante el callback de
//! `Parking`. El backoff de los reintentos corre en una tarea independiente
//! para no bloquear el resto de colas.

use self::protocolo::{
    dead_letter, espera_backoff_ms, headers_a_amqp, headers_entrega_a_json, leer_cabecera_bool,
    leer_cabecera_texto, leer_intentos, publicar_confirmado, siguiente_intento,
};
use crate::campos;
use crate::logs;
use crate::metrics::Metrics;
use futures_util::future::BoxFuture;
use futures_util::StreamExt;
use lapin::options::{
    BasicAckOptions, BasicConsumeOptions, BasicGetOptions, BasicNackOptions, BasicQosOptions,
    ConfirmSelectOptions, ExchangeDeclareOptions, QueueBindOptions, QueueDeclareOptions,
};
use lapin::types::{AMQPValue, FieldTable, ShortString};
use lapin::{BasicProperties, Channel, Connection, ConnectionProperties, ExchangeKind};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, Semaphore};

mod protocolo;

pub const EXCHANGE_EVENTS: &str = "core-engine.events";
pub const EXCHANGE_DLQ: &str = "core-engine.dlq";
pub const REINTENTOS_MAXIMOS: u32 = 3;
pub const BACKOFF_BASE_MS: u64 = 500;
pub const BACKOFF_MAX_MS: u64 = 30_000;
pub const TIMEOUT_PUBLICACION_MS: u64 = 5_000;
pub const TIMEOUT_CONFIRMACION_MS: u64 = 5_000;
const RECONEXION_BASE_MS: u64 = 1_000;
const RECONEXION_MAX_MS: u64 = 30_000;
const LIMITE_LOTE_DLQ: usize = 50;
const REINTENTOS_EN_VUELO: usize = 64;
const TIMEOUT_SONDA_DLQ: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColaConfig {
    pub nombre: String,
    pub routing_keys: Vec<String>,
}

pub type Handler = Arc<dyn Fn(Value) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;

/// Mensaje terminal que se entrega al parking durable del servicio.
#[derive(Debug, Clone)]
pub struct MensajeMuerto {
    pub cola: String,
    pub routing_key: String,
    pub payload: Vec<u8>,
    pub headers: Value,
    pub error: String,
    pub intentos: u32,
}

pub type Parking =
    Arc<dyn Fn(MensajeMuerto) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;

struct Estado {
    canal: Option<Channel>,
    conectado: bool,
}

pub struct Rabbit {
    url: String,
    consumidor: String,
    metrics: Option<Arc<Metrics>>,
    parking: Option<Parking>,
    reintentos_en_vuelo: Arc<Semaphore>,
    estado: Arc<Mutex<Estado>>,
    consumidores: Mutex<HashMap<String, Handler>>,
    colas: Mutex<Vec<ColaConfig>>,
}

impl Rabbit {
    pub fn nueva(url: &str, consumidor: &str) -> Self {
        let url = if url.contains("heartbeat=") {
            url.to_string()
        } else {
            format!(
                "{url}{}heartbeat=30",
                if url.contains('?') { '&' } else { '?' }
            )
        };
        Self {
            url,
            consumidor: consumidor.to_string(),
            metrics: None,
            parking: None,
            reintentos_en_vuelo: Arc::new(Semaphore::new(REINTENTOS_EN_VUELO)),
            estado: Arc::new(Mutex::new(Estado {
                canal: None,
                conectado: false,
            })),
            consumidores: Mutex::new(HashMap::new()),
            colas: Mutex::new(Vec::new()),
        }
    }

    /// Inyecta el registro de métricas del servicio (R-TM-5).
    pub fn con_metrics(mut self, metrics: Arc<Metrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    /// Inyecta el parking durable que recibe los mensajes muertos.
    pub fn con_parking(mut self, parking: Parking) -> Self {
        self.parking = Some(parking);
        self
    }

    pub fn con_consumidor(mut self, consumidor: &str) -> Self {
        self.consumidor = consumidor.to_string();
        self
    }

    pub async fn conectar(&self) -> Result<(), lapin::Error> {
        let conexion = Connection::connect(&self.url, ConnectionProperties::default()).await?;
        let canal = conexion.create_channel().await?;
        canal
            .confirm_select(ConfirmSelectOptions::default())
            .await?;
        for exchange in [EXCHANGE_EVENTS, EXCHANGE_DLQ] {
            canal
                .exchange_declare(
                    exchange.into(),
                    ExchangeKind::Topic,
                    ExchangeDeclareOptions {
                        durable: true,
                        ..Default::default()
                    },
                    FieldTable::default(),
                )
                .await?;
        }
        {
            let mut estado = self.estado.lock().await;
            estado.canal = Some(canal);
            estado.conectado = true;
        }
        if let Err(error) = self.redeclarar().await {
            self.marcar_desconectado().await;
            return Err(error);
        }
        self.iniciar_consumidores().await;
        logs::info(
            "rabbitmq",
            campos! { "msg": "Broker conectado", "exchange": EXCHANGE_EVENTS },
        );
        Ok(())
    }

    pub async fn declarar_colas(&self, colas: Vec<ColaConfig>) -> Result<(), String> {
        {
            let mut guardadas = self.colas.lock().await;
            guardadas.extend(colas);
        }
        self.redeclarar().await.map_err(|error| error.to_string())
    }

    pub async fn consumir(&self, cola: &str, handler: Handler) {
        {
            let mut consumidores = self.consumidores.lock().await;
            consumidores.insert(cola.to_string(), handler.clone());
        }
        let canal = self.canal().await;
        if let Some(canal) = canal {
            self.iniciar_consumo(canal, cola.to_string(), handler);
        }
    }

    /// Publica un evento con confirmación y timeouts acotados.
    pub async fn publicar(&self, evento: &Value) -> bool {
        let Some(canal) = self.canal().await else {
            logs::warn(
                "rabbitmq",
                campos! { "msg": "Canal RabbitMQ no disponible al publicar" },
            );
            return false;
        };
        let Some(tipo) = evento.get("tipo").and_then(Value::as_str) else {
            return false;
        };
        let mut props = BasicProperties::default()
            .with_delivery_mode(2)
            .with_content_type("application/json".into());
        if let Some(request_id) = evento.get("request_id").and_then(Value::as_str) {
            let mut headers = FieldTable::default();
            headers.insert(
                ShortString::from("x-request-id"),
                AMQPValue::LongString(request_id.into()),
            );
            props = props.with_headers(headers);
        }
        match publicar_confirmado(
            &canal,
            EXCHANGE_EVENTS,
            tipo,
            evento.to_string().as_bytes(),
            props,
        )
        .await
        {
            Ok(()) => true,
            Err(error) => {
                logs::error(
                    "rabbitmq",
                    campos! {
                        "msg": "Fallo al publicar evento",
                        "tipo": tipo,
                        "err": error,
                    },
                );
                self.marcar_desconectado().await;
                false
            }
        }
    }

    /// Republica manualmente un mensaje desde el parking de muertos. Limpia
    /// `x-muerto` y reinicia `x-intentos` para dar un ciclo nuevo de reintentos.
    pub async fn republicar(&self, routing_key: &str, payload: &[u8], headers: &Value) -> bool {
        let Some(canal) = self.canal().await else {
            logs::warn(
                "rabbitmq",
                campos! { "msg": "Canal RabbitMQ no disponible al republicar mensaje muerto" },
            );
            return false;
        };
        let props = BasicProperties::default()
            .with_delivery_mode(2)
            .with_content_type("application/json".into())
            .with_headers(headers_a_amqp(headers));
        match publicar_confirmado(&canal, EXCHANGE_EVENTS, routing_key, payload, props).await {
            Ok(()) => true,
            Err(error) => {
                logs::error(
                    "rabbitmq",
                    campos! {
                        "msg": "Fallo al republicar mensaje muerto",
                        "routing_key": routing_key,
                        "err": error,
                    },
                );
                self.marcar_desconectado().await;
                false
            }
        }
    }

    /// Poller de reintento de DLQ (cada 10 s en el arranque real). Los
    /// mensajes agotados se aparcan en `dead_letters`; los reintentos esperan
    /// su backoff en tareas independientes para no bloquear el poller.
    pub fn activar_reintento(self: &Arc<Self>, intervalo: Duration) {
        let rabbit = Arc::clone(self);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(intervalo);
            loop {
                ticker.tick().await;
                let colas = rabbit.colas.lock().await.clone();
                // Cada cola tiene su propia tarea: una DLQ lenta o bloqueada
                // no retrasa el reintento de las demás colas del servicio.
                for cola in colas {
                    let rabbit_cola = Arc::clone(&rabbit);
                    tokio::spawn(async move {
                        match tokio::time::timeout(
                            TIMEOUT_SONDA_DLQ,
                            rabbit_cola.reintentar_desde_dlq(&cola.nombre),
                        )
                        .await
                        {
                            Ok(Ok(_)) => {}
                            Ok(Err(error)) => logs::error(
                                "rabbitmq",
                                campos! {
                                    "msg": "Fallo el poller de reintento DLQ",
                                    "cola": cola.nombre,
                                    "err": error,
                                },
                            ),
                            Err(_) => logs::error(
                                "rabbitmq",
                                campos! {
                                    "msg": "Timeout en el poller de reintento DLQ",
                                    "cola": cola.nombre,
                                },
                            ),
                        }
                    });
                }
            }
        });
    }

    /// Supervisor de reconexión con backoff (1 s → 30 s).
    pub fn iniciar_supervisor(self: &Arc<Self>) {
        let rabbit = Arc::clone(self);
        tokio::spawn(async move {
            let mut intentos: u32 = 0;
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let conectado = rabbit.estado.lock().await.conectado;
                if conectado {
                    intentos = 0;
                    continue;
                }
                let espera = std::cmp::min(
                    RECONEXION_MAX_MS,
                    RECONEXION_BASE_MS * 2u64.pow(intentos.min(5)),
                );
                tokio::time::sleep(Duration::from_millis(espera)).await;
                if let Err(error) = rabbit.conectar().await {
                    intentos += 1;
                    logs::warn(
                        "rabbitmq",
                        campos! {
                            "msg": "Fallo al reconectar con RabbitMQ",
                            "err": error.to_string(),
                            "espera_ms": espera,
                        },
                    );
                }
            }
        });
    }

    /// Indica si el cliente conserva una conexión y canal activos para
    /// publicar/consumir (usado por `/ready`).
    pub async fn disponible(&self) -> bool {
        let estado = self.estado.lock().await;
        estado.conectado && estado.canal.is_some()
    }

    pub async fn cerrar(&self) {
        let mut estado = self.estado.lock().await;
        estado.conectado = false;
        estado.canal = None;
    }

    async fn canal(&self) -> Option<Channel> {
        self.estado.lock().await.canal.clone()
    }

    async fn marcar_desconectado(&self) {
        let mut estado = self.estado.lock().await;
        estado.conectado = false;
        estado.canal = None;
    }

    async fn redeclarar(&self) -> Result<(), lapin::Error> {
        let Some(canal) = self.canal().await else {
            return Ok(());
        };
        let colas = self.colas.lock().await.clone();
        for cola in colas {
            let dlq = format!("{}.dlq", cola.nombre);
            let mut args = FieldTable::default();
            args.insert(
                ShortString::from("x-dead-letter-exchange"),
                AMQPValue::LongString(EXCHANGE_DLQ.into()),
            );
            args.insert(
                ShortString::from("x-dead-letter-routing-key"),
                AMQPValue::LongString(cola.nombre.clone().into()),
            );
            canal
                .queue_declare(
                    cola.nombre.as_str().into(),
                    QueueDeclareOptions {
                        durable: true,
                        ..Default::default()
                    },
                    args,
                )
                .await?;
            canal
                .queue_declare(
                    dlq.as_str().into(),
                    QueueDeclareOptions {
                        durable: true,
                        ..Default::default()
                    },
                    FieldTable::default(),
                )
                .await?;
            for routing in &cola.routing_keys {
                canal
                    .queue_bind(
                        cola.nombre.as_str().into(),
                        EXCHANGE_EVENTS.into(),
                        routing.as_str().into(),
                        QueueBindOptions::default(),
                        FieldTable::default(),
                    )
                    .await?;
            }
            canal
                .queue_bind(
                    dlq.as_str().into(),
                    EXCHANGE_DLQ.into(),
                    cola.nombre.as_str().into(),
                    QueueBindOptions::default(),
                    FieldTable::default(),
                )
                .await?;
        }
        Ok(())
    }

    async fn iniciar_consumidores(&self) {
        let Some(canal) = self.canal().await else {
            return;
        };
        let consumidores = self.consumidores.lock().await.clone();
        for (cola, handler) in consumidores {
            self.iniciar_consumo(canal.clone(), cola, handler);
        }
    }

    fn iniciar_consumo(&self, canal: Channel, cola: String, handler: Handler) {
        let estado = Arc::clone(&self.estado);
        let metrics = self.metrics.clone();
        let consumidor = self.consumidor.clone();
        tokio::spawn(async move {
            if let Err(error) = canal.basic_qos(1, BasicQosOptions::default()).await {
                logs::error(
                    "rabbitmq",
                    campos! { "msg": "Fallo al fijar prefetch", "err": error.to_string() },
                );
                marcar_desconectado(&estado).await;
                return;
            }
            let mut consumidor_amqp = match canal
                .basic_consume(
                    cola.as_str().into(),
                    format!("{consumidor}-{cola}").into(),
                    BasicConsumeOptions::default(),
                    FieldTable::default(),
                )
                .await
            {
                Ok(consumidor_amqp) => consumidor_amqp,
                Err(error) => {
                    logs::error(
                        "rabbitmq",
                        campos! {
                            "msg": "No se pudo consumir la cola",
                            "cola": cola,
                            "err": error.to_string(),
                        },
                    );
                    marcar_desconectado(&estado).await;
                    return;
                }
            };

            while let Some(entrega) = consumidor_amqp.next().await {
                let Ok(entrega) = entrega else {
                    break;
                };
                let intentos = leer_intentos(&entrega);
                let cuerpo: Value = match serde_json::from_slice(entrega.data.as_slice()) {
                    Ok(cuerpo) => cuerpo,
                    Err(error) => {
                        let mensaje = format!("JSON invalido: {error}");
                        let _ = dead_letter(
                            &canal,
                            &cola,
                            &entrega,
                            REINTENTOS_MAXIMOS,
                            &mensaje,
                            true,
                            metrics.as_deref(),
                        )
                        .await;
                        continue;
                    }
                };
                match handler(cuerpo).await {
                    Ok(()) => {
                        let _ = entrega.ack(BasicAckOptions::default()).await;
                    }
                    Err(error) => {
                        let (siguiente, muerto) = siguiente_intento(intentos);
                        logs::warn(
                            "rabbitmq",
                            campos! {
                                "msg": "Fallo el handler; mensaje a DLQ",
                                "cola": cola,
                                "intentos": siguiente,
                                "muerto": muerto,
                                "err": error,
                            },
                        );
                        let _ = dead_letter(
                            &canal,
                            &cola,
                            &entrega,
                            siguiente,
                            &error,
                            muerto,
                            metrics.as_deref(),
                        )
                        .await;
                    }
                }
            }
            marcar_desconectado(&estado).await;
        });
    }

    async fn reintentar_desde_dlq(&self, cola: &str) -> Result<usize, String> {
        let Some(canal) = self.canal().await else {
            return Ok(0);
        };
        let dlq = format!("{cola}.dlq");
        let mut atendidos = 0;
        for _ in 0..LIMITE_LOTE_DLQ {
            let permiso = match self.reintentos_en_vuelo.clone().try_acquire_owned() {
                Ok(permiso) => permiso,
                Err(_) => break,
            };
            let mensaje = match tokio::time::timeout(
                TIMEOUT_SONDA_DLQ,
                canal.basic_get(dlq.as_str().into(), BasicGetOptions { no_ack: false }),
            )
            .await
            {
                Ok(Ok(mensaje)) => mensaje,
                Ok(Err(error)) => return Err(error.to_string()),
                Err(_) => return Err("timeout al consultar la DLQ".to_string()),
            };
            let Some(mensaje) = mensaje else {
                break;
            };
            atendidos += 1;
            let entrega = mensaje.delivery;
            let intentos = leer_intentos(&entrega);
            let muerto = leer_cabecera_bool(&entrega, "x-muerto") || intentos >= REINTENTOS_MAXIMOS;
            if muerto {
                let Some(parking) = &self.parking else {
                    logs::error(
                        "rabbitmq",
                        campos! {
                            "msg": "Mensaje muerto sin parking durable configurado; se rechaza sin descartar",
                            "cola": cola,
                            "intentos": intentos,
                        },
                    );
                    let _ = entrega
                        .nack(BasicNackOptions {
                            requeue: true,
                            multiple: false,
                        })
                        .await;
                    return Err("parking durable no configurado".to_string());
                };
                let routing_key = leer_cabecera_texto(&entrega, "x-routing-key-original")
                    .unwrap_or_else(|| entrega.routing_key.to_string());
                let error = leer_cabecera_texto(&entrega, "x-error")
                    .unwrap_or_else(|| "sin detalle de error".to_string());
                let mensaje_muerto = MensajeMuerto {
                    cola: cola.to_string(),
                    routing_key: routing_key.clone(),
                    payload: entrega.data.clone(),
                    headers: headers_entrega_a_json(&entrega),
                    error,
                    intentos,
                };
                match parking(mensaje_muerto).await {
                    Ok(()) => {
                        if let Err(error) = entrega.ack(BasicAckOptions::default()).await {
                            logs::error(
                                "rabbitmq",
                                campos! {
                                    "msg": "No se pudo confirmar el ack del mensaje aparcado",
                                    "cola": cola,
                                    "err": error.to_string(),
                                },
                            );
                            return Err(error.to_string());
                        }
                        logs::warn(
                            "rabbitmq",
                            campos! {
                                "msg": "Mensaje muerto aparcado en dead_letters",
                                "cola": cola,
                                "routing_key": routing_key,
                                "intentos": intentos,
                            },
                        );
                        drop(permiso);
                        continue;
                    }
                    Err(error) => {
                        logs::error(
                            "rabbitmq",
                            campos! {
                                "msg": "No se pudo aparcar el mensaje muerto; se conserva en DLQ",
                                "cola": cola,
                                "err": error,
                            },
                        );
                        let _ = entrega
                            .nack(BasicNackOptions {
                                requeue: true,
                                multiple: false,
                            })
                            .await;
                        return Err(error);
                    }
                }
            }

            let espera_ms = espera_backoff_ms(intentos);
            let estado = Arc::clone(&self.estado);
            let cola_tarea = cola.to_string();
            let canal_tarea = canal.clone();
            tokio::spawn(async move {
                let _permiso = permiso;
                tokio::time::sleep(Duration::from_millis(espera_ms)).await;
                let routing = leer_cabecera_texto(&entrega, "x-routing-key-original")
                    .unwrap_or_else(|| entrega.routing_key.to_string());
                let mut headers = entrega.properties.headers().clone().unwrap_or_default();
                headers.insert(ShortString::from("x-reintentado"), AMQPValue::Boolean(true));
                let props = BasicProperties::default()
                    .with_delivery_mode(2)
                    .with_headers(headers);
                match publicar_confirmado(
                    &canal_tarea,
                    EXCHANGE_EVENTS,
                    &routing,
                    &entrega.data,
                    props,
                )
                .await
                {
                    Ok(()) => {
                        if let Err(error) = entrega.ack(BasicAckOptions::default()).await {
                            logs::error(
                                "rabbitmq",
                                campos! {
                                    "msg": "No se pudo confirmar ack tras reintento DLQ",
                                    "cola": cola_tarea,
                                    "err": error.to_string(),
                                },
                            );
                        }
                    }
                    Err(error) => {
                        logs::error(
                            "rabbitmq",
                            campos! {
                                "msg": "No se pudo reprogramar el mensaje desde DLQ",
                                "cola": cola_tarea,
                                "err": error,
                            },
                        );
                        let _ = entrega
                            .nack(BasicNackOptions {
                                requeue: true,
                                multiple: false,
                            })
                            .await;
                        marcar_desconectado(&estado).await;
                    }
                }
            });
        }
        Ok(atendidos)
    }
}

/// Marca el canal como caído al terminar el stream (dispara el supervisor).
async fn marcar_desconectado(estado: &Arc<Mutex<Estado>>) {
    let mut estado = estado.lock().await;
    estado.conectado = false;
    estado.canal = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debe_normalizar_el_heartbeat_de_la_url() {
        let rabbit = Rabbit::nueva("amqp://guest:guest@localhost:5672", "notifications-service");
        assert!(rabbit.url.ends_with("?heartbeat=30"));
        let rabbit = Rabbit::nueva("amqp://localhost:5672?vhost=/core", "notifications-service");
        assert!(rabbit.url.ends_with("&heartbeat=30"));
        let rabbit = Rabbit::nueva(
            "amqp://localhost:5672?heartbeat=15",
            "notifications-service",
        );
        assert_eq!(rabbit.url, "amqp://localhost:5672?heartbeat=15");
    }

    #[test]
    fn debe_respetar_los_limites_de_reintento() {
        assert_eq!(REINTENTOS_MAXIMOS, 3);
        assert_eq!(BACKOFF_BASE_MS, 500);
        assert_eq!(BACKOFF_MAX_MS, 30_000);
    }

    #[test]
    fn debe_marcar_muerto_al_alcanzar_el_maximo_sin_off_by_one() {
        assert_eq!(siguiente_intento(0), (1, false));
        assert_eq!(siguiente_intento(1), (2, false));
        assert_eq!(siguiente_intento(2), (3, true));
        assert_eq!(siguiente_intento(3), (4, true));
    }

    #[test]
    fn debe_calcular_backoff_acotado() {
        assert_eq!(espera_backoff_ms(0), 500);
        assert_eq!(espera_backoff_ms(1), 1_000);
        assert_eq!(espera_backoff_ms(10), 30_000);
        assert_eq!(espera_backoff_ms(99), 30_000);
    }

    #[test]
    fn debe_limpiar_headers_muertos_al_republicar() {
        let headers = json!({
            "x-intentos": 3,
            "x-muerto": true,
            "x-request-id": "req-1"
        });
        let tabla = headers_a_amqp(&headers);
        assert!(!tabla.contains_key("x-muerto"));
        assert_eq!(
            tabla.inner().get("x-intentos"),
            Some(&AMQPValue::LongUInt(0))
        );
        assert_eq!(
            tabla.inner().get("x-reintentado"),
            Some(&AMQPValue::Boolean(true))
        );
        assert!(tabla.contains_key("x-request-id"));
    }

    #[test]
    fn debe_exponer_timeouts_de_publicacion_y_confirmacion() {
        assert_eq!(TIMEOUT_PUBLICACION_MS, 5_000);
        assert_eq!(TIMEOUT_CONFIRMACION_MS, 5_000);
    }

    #[test]
    fn debe_conservar_el_nombre_del_consumidor() {
        let rabbit = Rabbit::nueva("amqp://localhost", "notifications-service");
        assert_eq!(rabbit.consumidor, "notifications-service");
    }
}
