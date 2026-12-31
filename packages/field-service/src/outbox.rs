//! Outbox transaccional de `field-service` (R-AR-3): el evento nace en la misma
//! transacción que la parada completada y el publicador lo confirma a RabbitMQ.
//!
//! La tabla se toma de `OUTBOX_TABLA` (nunca hardcodeada en el flujo).

use crate::campos;
use crate::db::Db;
use crate::errors::ApiError;
use crate::logs::contexto_actual;
use crate::metrics::{ahora_iso, Metrics};
use crate::rabbit::Rabbit;
use serde_json::{json, Map, Value};
use sqlx::{Postgres, Row, Transaction};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

pub const PARADA_COMPLETADA: &str = "field.parada.completada";
pub const METRICA_DURACION: &str = "core_engine_outbox_publish_duration_seconds";

fn error_db() -> ApiError {
    ApiError::interno()
}

#[derive(Clone)]
pub struct Outbox {
    tabla: String,
}

impl Outbox {
    pub fn nueva(tabla: impl Into<String>) -> Self {
        Self {
            tabla: tabla.into(),
        }
    }

    pub fn tabla(&self) -> &str {
        &self.tabla
    }

    pub async fn insertar_en_transaccion(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        tipo: &str,
        data: Value,
    ) -> Result<String, ApiError> {
        let event_id = Uuid::new_v4();
        let mut evento = Map::new();
        evento.insert("event_id".into(), json!(event_id.to_string()));
        evento.insert("tipo".into(), json!(tipo));
        evento.insert("ocurrido_en".into(), json!(ahora_iso()));
        if let Some(ctx) = contexto_actual() {
            if !ctx.request_id.is_empty() {
                evento.insert("request_id".into(), json!(ctx.request_id));
            }
        }
        evento.insert("data".into(), data);
        let payload = Value::Object(evento);
        let sql = format!(
            "INSERT INTO {} (event_id, tipo, payload, estado, creado_en)
             VALUES ($1, $2, $3, 'pendiente', NOW())",
            self.tabla
        );
        sqlx::query(&sql)
            .bind(event_id)
            .bind(tipo)
            .bind(sqlx::types::Json(&payload))
            .execute(&mut **tx)
            .await
            .map_err(|_| error_db())?;
        Ok(event_id.to_string())
    }

    pub async fn publicar_pendientes(
        &self,
        db: &Db,
        rabbit: &Rabbit,
        metrics: &Metrics,
    ) -> Result<(), ApiError> {
        let mut tx = db.transaccion_servicio().await.map_err(|_| error_db())?;
        let sql_conteo = format!(
            "SELECT COUNT(*)::bigint FROM {} WHERE estado = 'pendiente'",
            self.tabla
        );
        let pendientes: i64 = sqlx::query_scalar(&sql_conteo)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| error_db())?;
        metrics.registrar_gauge("core_engine_outbox_pending_events", pendientes as f64);

        // Reclama el lote y confirma la transacción ANTES de hablar con el
        // broker: así no se mantienen filas bloqueadas ni se agota el pool
        // esperando la confirmación de RabbitMQ. La marca `publicado_en` actúa
        // como lease de 5 min si el proceso muere a mitad de la publicación.
        let sql = format!(
            "WITH lote AS (
               SELECT event_id FROM {}
               WHERE estado = 'pendiente'
                 AND (publicado_en IS NULL OR publicado_en < NOW() - INTERVAL '5 minutes')
               ORDER BY creado_en ASC
               LIMIT 50
               FOR UPDATE SKIP LOCKED
             )
             UPDATE {} AS o
             SET publicado_en = NOW()
             FROM lote
             WHERE o.event_id = lote.event_id
             RETURNING o.event_id::text AS event_id, o.payload",
            self.tabla, self.tabla
        );
        let filas = sqlx::query(&sql)
            .fetch_all(&mut *tx)
            .await
            .map_err(|_| error_db())?;
        tx.commit().await.map_err(|_| error_db())?;

        let mut resultados: Vec<(String, bool)> = Vec::with_capacity(filas.len());
        for fila in filas {
            let event_id: String = fila.try_get("event_id").map_err(|_| error_db())?;
            let payload: Value = fila.try_get("payload").map_err(|_| error_db())?;
            let inicio_publicacion = std::time::Instant::now();
            let publicado = rabbit.publicar(&payload).await;
            metrics
                .observar_histograma(METRICA_DURACION, inicio_publicacion.elapsed().as_secs_f64());
            if !publicado {
                crate::logs::error(
                    "outbox",
                    crate::campos! {
                        "msg": "Fallo al publicar evento outbox",
                        "event_id": event_id,
                    },
                );
            }
            resultados.push((event_id, publicado));
        }

        let mut tx = db.transaccion_servicio().await.map_err(|_| error_db())?;
        for (event_id, publicado) in resultados {
            let sql_update = if publicado {
                format!(
                    "UPDATE {} SET estado = 'publicado', publicado_en = NOW()
                     WHERE event_id = $1::uuid AND estado = 'pendiente'",
                    self.tabla
                )
            } else {
                format!(
                    "UPDATE {} SET publicado_en = NULL
                     WHERE event_id = $1::uuid AND estado = 'pendiente'",
                    self.tabla
                )
            };
            sqlx::query(&sql_update)
                .bind(&event_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| error_db())?;
        }
        tx.commit().await.map_err(|_| error_db())?;
        Ok(())
    }
}

pub fn iniciar_publicador(
    outbox: Outbox,
    db: Arc<Db>,
    rabbit: Arc<Rabbit>,
    metrics: Arc<Metrics>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(1));
        loop {
            ticker.tick().await;
            if let Err(error) = outbox.publicar_pendientes(&db, &rabbit, &metrics).await {
                crate::logs::error(
                    "outbox",
                    campos! {
                        "msg": "Fallo el publicador del outbox",
                        "err": error.mensaje,
                    },
                );
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_leer_la_tabla_desde_configuracion_y_nombrar_el_evento() {
        assert_eq!(Outbox::nueva("field.outbox").tabla(), "field.outbox");
        assert_eq!(PARADA_COMPLETADA, "field.parada.completada");
        assert_eq!(
            METRICA_DURACION,
            "core_engine_outbox_publish_duration_seconds"
        );
    }
}
