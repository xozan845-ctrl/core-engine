//! Parking durable de mensajes muertos (R-AR-4 / P0-3).
//!
//! El poller de DLQ solo confirma el `ack` en RabbitMQ después de persistir
//! aquí el payload original, sus cabeceras, el error y los intentos. El replay
//! interno bloquea la fila con `FOR UPDATE`, republica el evento y marca la
//! fila como `reprocesado`; dos llamadas concurrentes no publican dos veces.

use crate::db::Db;
use crate::metrics::Metrics;
use crate::rabbit::{MensajeMuerto, Parking};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};
use sqlx::Row;
use std::sync::Arc;
use uuid::Uuid;

pub const METRICAS_DLQ: [&str; 4] = [
    "core_engine_dlq_messages_total",
    "core_engine_dlq_dead_total",
    "core_engine_dlq_replayed_total",
    "core_engine_dlq_pending_messages",
];

#[derive(Clone)]
pub struct DeadLetters {
    db: Arc<Db>,
    metrics: Arc<Metrics>,
}

#[derive(Debug, Clone)]
pub struct ReplayResultado {
    /// `true` si esta llamada publicó el mensaje; `false` si ya estaba
    /// reprocesado (replay idempotente).
    pub reproducido: bool,
    pub mensaje: Value,
}

impl DeadLetters {
    pub fn nueva(db: Arc<Db>, metrics: Arc<Metrics>) -> Self {
        Self { db, metrics }
    }

    /// Callback que el cliente RabbitMQ invoca para aparcar un mensaje muerto.
    pub fn parking(self: &Arc<Self>) -> Parking {
        let dead_letters = Arc::clone(self);
        Arc::new(move |mensaje: MensajeMuerto| {
            let dead_letters = Arc::clone(&dead_letters);
            Box::pin(async move {
                dead_letters
                    .guardar(mensaje)
                    .await
                    .map(|_| ())
                    .map_err(|error| error.to_string())
            })
        })
    }

    /// Persiste el mensaje muerto. Devuelve el id de la fila creada.
    pub async fn guardar(&self, mensaje: MensajeMuerto) -> Result<String, String> {
        let mut tx = self
            .db
            .transaccion_servicio()
            .await
            .map_err(|error| error.to_string())?;
        let intentos = mensaje.intentos.min(i32::MAX as u32) as i32;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO notifications.dead_letters
               (cola, routing_key, payload, headers, error, intentos)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id",
        )
        .bind(&mensaje.cola)
        .bind(&mensaje.routing_key)
        .bind(mensaje.payload.as_slice())
        .bind(sqlx::types::Json(&mensaje.headers))
        .bind(&mensaje.error)
        .bind(intentos)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
        tx.commit().await.map_err(|error| error.to_string())?;

        self.metrics.incrementar_contador(METRICAS_DLQ[1]);
        self.actualizar_gauge().await;
        Ok(id.to_string())
    }

    /// Lista mensajes muertos, opcionalmente filtrados por estado.
    pub async fn listar(&self, estado: Option<&str>, limite: i64) -> Result<Vec<Value>, String> {
        let limite = limite.clamp(1, 500);
        let mut tx = self
            .db
            .transaccion_servicio()
            .await
            .map_err(|error| error.to_string())?;
        let filas = sqlx::query(
            "SELECT id, cola, routing_key, payload, headers, error, intentos, estado,
                    creado_en, reprocesado_en, reprocesado_por
               FROM notifications.dead_letters
              WHERE ($1::text IS NULL OR estado = $1)
              ORDER BY creado_en DESC
              LIMIT $2",
        )
        .bind(estado)
        .bind(limite)
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
        tx.commit().await.map_err(|error| error.to_string())?;
        filas.iter().map(fila_a_json).collect()
    }

    /// Devuelve un mensaje muerto por id.
    pub async fn obtener(&self, id: Uuid) -> Result<Option<Value>, String> {
        let mut tx = self
            .db
            .transaccion_servicio()
            .await
            .map_err(|error| error.to_string())?;
        let fila = sqlx::query(
            "SELECT id, cola, routing_key, payload, headers, error, intentos, estado,
                    creado_en, reprocesado_en, reprocesado_por
               FROM notifications.dead_letters
              WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
        tx.commit().await.map_err(|error| error.to_string())?;
        fila.as_ref().map(fila_a_json).transpose()
    }

    /// Replay idempotente: si la fila está pendiente republica el payload y la
    /// marca como reprocesada en la misma transacción; si ya lo estaba,
    /// devuelve la fila sin volver a publicar.
    pub async fn reproducir<F, Fut>(
        &self,
        id: Uuid,
        actor: &str,
        publicar: F,
    ) -> Result<Option<ReplayResultado>, String>
    where
        F: FnOnce(String, Vec<u8>, Value) -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        let mut tx = self
            .db
            .transaccion_servicio()
            .await
            .map_err(|error| error.to_string())?;
        let fila = sqlx::query(
            "SELECT id, cola, routing_key, payload, headers, error, intentos, estado,
                    creado_en, reprocesado_en, reprocesado_por
               FROM notifications.dead_letters
              WHERE id = $1
              FOR UPDATE",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
        let Some(fila) = fila else {
            tx.commit().await.map_err(|error| error.to_string())?;
            return Ok(None);
        };
        let estado: String = fila.try_get("estado").map_err(|error| error.to_string())?;
        let mut mensaje = fila_a_json(&fila)?;
        if estado == "reprocesado" {
            tx.commit().await.map_err(|error| error.to_string())?;
            return Ok(Some(ReplayResultado {
                reproducido: false,
                mensaje,
            }));
        }

        let routing_key: String = fila
            .try_get("routing_key")
            .map_err(|error| error.to_string())?;
        let payload: Vec<u8> = fila.try_get("payload").map_err(|error| error.to_string())?;
        let headers: Value = fila.try_get("headers").map_err(|error| error.to_string())?;
        if !publicar(routing_key, payload, headers).await {
            return Err("No se pudo republicar el mensaje muerto en RabbitMQ.".to_string());
        }
        let reprocesado_en: DateTime<Utc> = sqlx::query_scalar(
            "UPDATE notifications.dead_letters
                SET estado = 'reprocesado', reprocesado_en = NOW(), reprocesado_por = $2
              WHERE id = $1 AND estado = 'pendiente'
              RETURNING reprocesado_en",
        )
        .bind(id)
        .bind(actor)
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| error.to_string())?;
        tx.commit().await.map_err(|error| error.to_string())?;
        if let Some(objeto) = mensaje.as_object_mut() {
            objeto.insert("estado".to_string(), json!("reprocesado"));
            objeto.insert("reprocesado_en".to_string(), json!(iso_ms(reprocesado_en)));
            objeto.insert("reprocesado_por".to_string(), json!(actor));
        }
        self.metrics.incrementar_contador(METRICAS_DLQ[2]);
        self.actualizar_gauge().await;
        Ok(Some(ReplayResultado {
            reproducido: true,
            mensaje,
        }))
    }

    /// Actualiza el gauge de mensajes pendientes en el parking durable.
    pub async fn actualizar_gauge(&self) {
        let resultado = async {
            let mut tx = self.db.transaccion_servicio().await?;
            let pendientes: i64 = sqlx::query_scalar(
                "SELECT COUNT(*)::bigint FROM notifications.dead_letters WHERE estado = 'pendiente'",
            )
            .fetch_one(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok::<i64, sqlx::Error>(pendientes)
        }
        .await;
        if let Ok(pendientes) = resultado {
            self.metrics
                .registrar_gauge(METRICAS_DLQ[3], pendientes as f64);
        }
    }
}

fn iso_ms(fecha: DateTime<Utc>) -> String {
    fecha.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn payload_json(payload: &[u8]) -> Value {
    serde_json::from_slice(payload)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(payload).into_owned()))
}

fn fila_a_json(fila: &sqlx::postgres::PgRow) -> Result<Value, String> {
    let id: Uuid = fila.try_get("id").map_err(|error| error.to_string())?;
    let cola: String = fila.try_get("cola").map_err(|error| error.to_string())?;
    let routing_key: String = fila
        .try_get("routing_key")
        .map_err(|error| error.to_string())?;
    let payload: Vec<u8> = fila.try_get("payload").map_err(|error| error.to_string())?;
    let headers: Value = fila.try_get("headers").map_err(|error| error.to_string())?;
    let error: String = fila.try_get("error").map_err(|error| error.to_string())?;
    let intentos: i32 = fila
        .try_get("intentos")
        .map_err(|error| error.to_string())?;
    let estado: String = fila.try_get("estado").map_err(|error| error.to_string())?;
    let creado_en: DateTime<Utc> = fila
        .try_get("creado_en")
        .map_err(|error| error.to_string())?;
    let reprocesado_en: Option<DateTime<Utc>> = fila
        .try_get("reprocesado_en")
        .map_err(|error| error.to_string())?;
    let reprocesado_por: Option<String> = fila
        .try_get("reprocesado_por")
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "id": id.to_string(),
        "cola": cola,
        "routing_key": routing_key,
        "payload": payload_json(&payload),
        "headers": headers,
        "error": error,
        "intentos": intentos,
        "estado": estado,
        "creado_en": iso_ms(creado_en),
        "reprocesado_en": reprocesado_en.map(iso_ms),
        "reprocesado_por": reprocesado_por,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_nombrar_las_metricas_del_parking() {
        assert_eq!(METRICAS_DLQ[0], "core_engine_dlq_messages_total");
        assert_eq!(METRICAS_DLQ[1], "core_engine_dlq_dead_total");
        assert_eq!(METRICAS_DLQ[2], "core_engine_dlq_replayed_total");
        assert_eq!(METRICAS_DLQ[3], "core_engine_dlq_pending_messages");
    }

    #[test]
    fn debe_conservar_payload_json_y_payload_crudo() {
        assert_eq!(
            payload_json(br#"{"event_id":"1"}"#),
            json!({"event_id": "1"})
        );
        assert_eq!(payload_json(b"no-json"), json!("no-json"));
    }
}
