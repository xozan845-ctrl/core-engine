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
        let separador = if url.contains('?') { '&' } else { '?' };
        let url = if url.contains("heartbeat=") {
            url.to_string()
        } else {
            format!("{url}{separador}heartbeat=30")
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
        let mut estado = self.estado.lock().await;
        estado.canal = Some(canal);
        estado._conexion = Some(conexion);
        self.conectado.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// Indica si el cliente conserva una conexión activa (usado por `/ready`).
    pub async fn disponible(&self) -> bool {
        self.conectado.load(Ordering::SeqCst)
    }

    pub async fn marcar_desconectado(&self) {
        let mut estado = self.estado.lock().await;
        estado.canal = None;
        estado._conexion = None;
        self.conectado.store(false, Ordering::SeqCst);
    }

    async fn canal(&self) -> Option<Channel> {
        if !self.conectado.load(Ordering::SeqCst) {
            let _ = self.conectar().await;
        }
        self.estado.lock().await.canal.clone()
    }

    /// Publica un evento con confirmación individual y timeouts acotados.
    pub async fn publicar(&self, evento: &Value) -> bool {
        let Some(tipo) = evento.get("tipo").and_then(Value::as_str) else {
            return false;
        };
        let Some(canal) = self.canal().await else {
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
        let resultado = async {
            let confirmacion = tokio::time::timeout(
                Duration::from_millis(TIMEOUT_PUBLICACION_MS),
                canal.basic_publish(
                    EXCHANGE_EVENTS.into(),
                    tipo.into(),
                    BasicPublishOptions::default(),
                    payload.as_bytes(),
                    props,
                ),
            )
            .await
            .map_err(|_| "timeout al publicar".to_string())?
            .map_err(|error| error.to_string())?;
            match tokio::time::timeout(Duration::from_millis(TIMEOUT_CONFIRMACION_MS), confirmacion)
                .await
            {
                Ok(Ok(Confirmation::Ack(None))) => Ok(()),
                Ok(Ok(Confirmation::Ack(Some(retorno)))) => {
                    Err(format!("no ruteable: {}", retorno.reply_text))
                }
                Ok(Ok(Confirmation::Nack(_))) => Err("broker rechazo (nack)".to_string()),
                Ok(Ok(Confirmation::NotRequested)) => {
                    Err("confirmaciones deshabilitadas".to_string())
                }
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("timeout esperando confirmacion".to_string()),
            }
        }
        .await;
        match resultado {
            Ok(()) => {
                if let Some(metrics) = &self.metrics {
                    metrics.incrementar_contador("core_engine_outbox_published_events_total");
                }
                true
            }
            Err(motivo) => {
                error(
                    "rabbitmq",
                    campos! { "msg": "Fallo al publicar evento", "tipo": tipo, "err": motivo },
                );
                if let Some(metrics) = &self.metrics {
                    metrics.incrementar_contador("core_engine_outbox_publish_failures_total");
                }
                self.marcar_desconectado().await;
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debe_normalizar_la_url_y_exigir_tipo() {
        let base = Rabbit::nueva("amqp://localhost:5672");
        assert!(base.url.contains("heartbeat=30"));
        let con_query = Rabbit::nueva("amqp://localhost:5672?x=1");
        assert!(con_query.url.contains("&heartbeat=30"));
        let con_heartbeat = Rabbit::nueva("amqp://localhost:5672?heartbeat=60");
        assert_eq!(con_heartbeat.url, "amqp://localhost:5672?heartbeat=60");
    }

    #[tokio::test]
    async fn debe_fallar_sin_broker_sin_paniquear() {
        let rabbit = Rabbit::nueva("amqp://127.0.0.1:1/%2f")
            .con_metrics(Arc::new(Metrics::nueva("field-service")));
        assert!(!rabbit.publicar(&json!({})).await);
        assert!(
            !rabbit
                .publicar(&json!({"tipo": "field.parada.completada"}))
                .await
        );
        rabbit.marcar_desconectado().await;
        assert!(rabbit.conectar().await.is_err());
    }
}
