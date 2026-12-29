//! Outbox (ADR-03): el evento se persiste en la misma transacción del negocio.
//!
//! La tabla viene de `OUTBOX_TABLA` (`finance.outbox` en compose) y el
//! publicador corre cada segundo, con lote de 50 y `FOR UPDATE SKIP LOCKED`.

use crate::db::{jsonb, uuid_texto, Db};
use crate::errors::error_db;
use crate::logs::contexto_actual;
use crate::metrics::{ahora_iso, Metrics};
use crate::rabbit::Rabbit;
use serde_json::{json, Map, Value};
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

pub const ASIENTO_REGISTRADO: &str = "asiento.registrado";
pub const DECLARACION_GENERADA: &str = "declaracion.generada";
pub const COMPROBANTE_EMITIDO: &str = "comprobante.emitido";

pub const METRICAS_OUTBOX: [&str; 4] = [
    "core_engine_outbox_pending_events",
    "core_engine_outbox_published_events_total",
    "core_engine_outbox_publish_failures_total",
    "core_engine_outbox_publish_duration_seconds",
];

#[derive(Clone)]
pub struct Outbox {
    tabla: String,
}

impl Outbox {
    /// La tabla viene de `OUTBOX_TABLA` (R-AR-3), nunca hardcodeada.
    pub fn nueva(tabla: impl Into<String>) -> Self {
        Self {
            tabla: tabla.into(),
        }
    }

    pub fn tabla(&self) -> &str {
        &self.tabla
    }

    /// Reclama y publica hasta 50 eventos pendientes. La transacción mantiene
    /// el `FOR UPDATE SKIP LOCKED` mientras se confirma la publicación.
    pub async fn publicar_pendientes(
        &self,
        db: &Db,
        rabbit: &Rabbit,
        metrics: &Metrics,
    ) -> Result<(), crate::errors::ApiError> {
        let mut tx = db.transaccion_servicio().await.map_err(error_db)?;

        let sql_conteo = format!(
            "SELECT COUNT(*)::bigint FROM {} WHERE estado = 'pendiente'",
            self.tabla
        );
        let pendientes: i64 = sqlx::query_scalar(&sql_conteo)
            .fetch_one(&mut *tx)
            .await
            .map_err(error_db)?;
        metrics.registrar_gauge(METRICAS_OUTBOX[0], pendientes as f64);

        let sql = format!(
            "SELECT event_id, payload FROM {}
             WHERE estado = 'pendiente'
             ORDER BY creado_en ASC LIMIT 50
             FOR UPDATE SKIP LOCKED",
            self.tabla
        );
        let filas = sqlx::query(&sql)
            .fetch_all(&mut *tx)
            .await
            .map_err(error_db)?;

        for fila in filas {
            let event_id: String = uuid_texto(&fila, "event_id").map_err(error_db)?;
            let payload = jsonb(&fila, "payload").map_err(error_db)?;
            let inicio_publicacion = std::time::Instant::now();
            let publicado = rabbit.publicar(&payload).await;
            metrics.observar_histograma(
                METRICAS_OUTBOX[3],
                inicio_publicacion.elapsed().as_secs_f64(),
            );
            if publicado {
                let sql_update = format!(
                    "UPDATE {} SET estado = 'publicado', publicado_en = NOW()
                     WHERE event_id = $1 AND estado = 'pendiente'",
                    self.tabla
                );
                sqlx::query(&sql_update)
                    .bind(
                        Uuid::parse_str(&event_id)
                            .map_err(|_| crate::errors::ApiError::interno())?,
                    )
                    .execute(&mut *tx)
                    .await
                    .map_err(error_db)?;
                metrics.incrementar_contador(METRICAS_OUTBOX[1]);
            } else {
                crate::logs::error(
                    "outbox",
                    crate::campos! {
                        "msg": "Fallo al publicar evento outbox",
                        "event_id": event_id.to_string(),
                    },
                );
                metrics.incrementar_contador(METRICAS_OUTBOX[2]);
            }
        }

        tx.commit().await.map_err(error_db)?;
        Ok(())
    }

    pub async fn insertar_en_transaccion(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        tipo: &str,
        data: Value,
    ) -> Result<String, crate::errors::ApiError> {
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
            .map_err(error_db)?;
        Ok(event_id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_crear_la_tabla_desde_la_configuracion() {
        let outbox = Outbox::nueva("finance.outbox");
        assert_eq!(outbox.tabla(), "finance.outbox");
    }

    #[test]
    fn debe_nombrar_los_eventos_igual_que_el_contrato() {
        assert_eq!(ASIENTO_REGISTRADO, "asiento.registrado");
        assert_eq!(DECLARACION_GENERADA, "declaracion.generada");
        assert_eq!(COMPROBANTE_EMITIDO, "comprobante.emitido");
    }
}
