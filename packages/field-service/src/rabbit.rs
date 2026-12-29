//! Cliente RabbitMQ mínimo para eventos transaccionales de `field-service`.
//!
//! Publica con confirmación del broker y timeouts acotados (R-AR-4); si el
//! canal cae se marca desconectado y el siguiente intento reconecta.

use crate::campos;
use crate::logs::error;
use crate::metrics::Metrics;
use lapin::options::{BasicPublishOptions, ConfirmSelectOptions, ExchangeDeclareOptions};
use lapin::types::{AMQPValue, FieldTable, ShortString};
use lapin::{
    BasicProperties, Channel, Confirmation, Connection, ConnectionProperties, ExchangeKind,
};
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;

pub const EXCHANGE_EVENTS: &str = "core-engine.events";
pub const TIMEOUT_PUBLICACION_MS: u64 = 5_000;
pub const TIMEOUT_CONFIRMACION_MS: u64 = 5_000;

struct Estado {
    canal: Option<Channel>,
    _conexion: Option<Connection>,
}

pub struct Rabbit {
    url: String,
    metrics: Option<Arc<Metrics>>,
    conectado: AtomicBool,
    estado: Mutex<Estado>,
}

impl Rabbit {
    pub fn nueva(url: &str) -> Self {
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
            metrics: None,
            conectado: AtomicBool::new(false),
            estado: Mutex::new(Estado {
                canal: None,
                _conexion: None,
            }),
        }
    }

    pub fn con_metrics(mut self, metrics: Arc<Metrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    pub async fn conectar(&self) -> Result<(), lapin::Error> {
        let conexion = Connection::connect(&self.url, ConnectionProperties::default()).await?;
        let canal = conexion.create_channel().await?;
        canal
            .confirm_select(ConfirmSelectOptions::default())
            .await?;
        canal
            .exchange_declare(
                EXCHANGE_EVENTS.into(),
                ExchangeKind::Topic,
                ExchangeDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await?;
        {
            let mut estado = self.estado.lock().await;
            estado.canal = Some(canal);
            estado._conexion = Some(conexion);
        }
        self.conectado.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub async fn marcar_desconectado(&self) {
        let mut estado = self.estado.lock().await;
        estado.canal = None;
        estado._conexion = None;
        self.conectado.store(false, Ordering::SeqCst);
    }

    async fn canal(&self) -> Option<Channel> {
        self.estado.lock().await.canal.clone()
    }

    /// Publica un evento con confirmación individual y timeouts acotados.
    pub async fn publicar(&self, evento: &Value) -> bool {
        let Some(tipo) = evento.get("tipo").and_then(Value::as_str) else {
            return false;
        };
        let mut canal = self.canal().await;
        if canal.is_none() {
            if self.conectar().await.is_err() {
                return false;
            }
            canal = self.canal().await;
        }
        let Some(canal) = canal else {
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
        let payload = evento.to_string();
        let resultado = tokio::time::timeout(
            Duration::from_millis(TIMEOUT_PUBLICACION_MS),
            canal.basic_publish(
                EXCHANGE_EVENTS.into(),
                tipo.into(),
                BasicPublishOptions::default(),
                payload.as_bytes(),
                props,
            ),
        )
        .await;
        let confirmacion = match resultado {
            Ok(Ok(confirmacion)) => confirmacion,
            Ok(Err(error_publicacion)) => {
                error(
                    "rabbitmq",
                    campos! {
                        "msg": "Fallo al publicar evento",
                        "tipo": tipo,
                        "err": error_publicacion.to_string(),
                    },
                );
                self.marcar_desconectado().await;
                return false;
            }
            Err(_) => {
                error(
                    "rabbitmq",
                    campos! {
                        "msg": "Timeout al publicar evento",
                        "tipo": tipo,
                        "timeout_ms": TIMEOUT_PUBLICACION_MS,
                    },
                );
                self.marcar_desconectado().await;
                return false;
            }
        };
        let confirmado = match tokio::time::timeout(
            Duration::from_millis(TIMEOUT_CONFIRMACION_MS),
            confirmacion,
        )
        .await
        {
            Ok(Ok(Confirmation::Ack(None))) => true,
            Ok(Ok(Confirmation::Ack(Some(retorno)))) => {
                error(
                    "rabbitmq",
                    campos! {
                        "msg": "Evento no ruteable",
                        "tipo": tipo,
                        "reply": retorno.reply_text,
                    },
                );
                false
            }
            Ok(Ok(Confirmation::Nack(_))) => {
                error(
                    "rabbitmq",
                    campos! { "msg": "Broker rechazo la publicacion (nack)", "tipo": tipo },
                );
                false
            }
            Ok(Ok(Confirmation::NotRequested)) => false,
            Ok(Err(error_confirmacion)) => {
                error(
                    "rabbitmq",
                    campos! {
                        "msg": "Fallo esperando confirmacion",
                        "tipo": tipo,
                        "err": error_confirmacion.to_string(),
                    },
                );
                false
            }
            Err(_) => {
                error(
                    "rabbitmq",
                    campos! {
                        "msg": "Timeout esperando confirmacion",
                        "tipo": tipo,
                        "timeout_ms": TIMEOUT_CONFIRMACION_MS,
                    },
                );
                false
            }
        };
        if confirmado {
            if let Some(metrics) = &self.metrics {
                metrics.incrementar_contador("core_engine_outbox_published_events_total");
            }
            true
        } else {
            if let Some(metrics) = &self.metrics {
                metrics.incrementar_contador("core_engine_outbox_publish_failures_total");
            }
            self.marcar_desconectado().await;
            false
        }
    }
}
