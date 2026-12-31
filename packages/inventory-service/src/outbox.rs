//! Outbox (ADR-03): el evento se persiste en la misma transacción del negocio.
//!
//! La tabla viene de `OUTBOX_TABLA` (`inventory.outbox` en compose) y el
//! publicador corre cada segundo, con lote de 50 y `FOR UPDATE SKIP LOCKED`.

use crate::db::{interno, Db};
use crate::errors::ApiError;
use crate::logs::contexto_actual;
use crate::metrics::{ahora_iso, Metrics};
use crate::rabbit::Rabbit;
use serde_json::{json, Map, Value};
use sqlx::{Postgres, Row, Transaction};
use uuid::Uuid;

pub const METRICAS_OUTBOX: [&str; 4] = [
    "core_engine_outbox_pending_events",
    "core_engine_outbox_published_events_total",
    "core_engine_outbox_publish_failures_total",
    "core_engine_outbox_publish_duration_seconds",
];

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

    /// Reclama y publica hasta 50 eventos pendientes.
    pub async fn publicar_pendientes(
        &self,
        db: &Db,
        rabbit: &Rabbit,
        metrics: &Metrics,
    ) -> Result<(), ApiError> {
        let mut tx = db.transaccion_servicio().await.map_err(interno)?;
        let sql_conteo = format!(
            "SELECT COUNT(*)::bigint FROM {} WHERE estado = 'pendiente'",
            self.tabla
        );
        let pendientes: i64 = sqlx::query_scalar(&sql_conteo)
            .fetch_one(&mut *tx)
            .await
            .map_err(interno)?;
        metrics.registrar_gauge(METRICAS_OUTBOX[0], pendientes as f64);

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
            .map_err(interno)?;
        tx.commit().await.map_err(interno)?;

        let mut resultados: Vec<(String, bool)> = Vec::with_capacity(filas.len());
        for fila in filas {
            let event_id: String = fila.try_get("event_id").map_err(interno)?;
            let payload: Value = fila.try_get("payload").map_err(interno)?;
            let inicio_publicacion = std::time::Instant::now();
            let publicado = rabbit.publicar(&payload).await;
            metrics.observar_histograma(
                METRICAS_OUTBOX[3],
                inicio_publicacion.elapsed().as_secs_f64(),
            );
            if !publicado {
                crate::logs::error(
                    "outbox",
                    crate::campos! {
                        "msg": "Fallo al publicar evento outbox",
                        "event_id": event_id,
                    },
                );
                metrics.incrementar_contador(METRICAS_OUTBOX[2]);
            } else {
                metrics.incrementar_contador(METRICAS_OUTBOX[1]);
            }
            resultados.push((event_id, publicado));
        }

        let mut tx = db.transaccion_servicio().await.map_err(interno)?;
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
                .map_err(interno)?;
        }
        tx.commit().await.map_err(interno)?;
        Ok(())
    }

    /// Publica `stock.updated` (RN-02) dentro de la transacción del cambio de
    /// stock. `origen` identifica la operación y `tipo_evento` el motivo.
    pub async fn insertar_stock_updated(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        origen: &str,
        tipo_evento: &str,
        items: Vec<Value>,
    ) -> Result<(), ApiError> {
        if items.is_empty() {
            return Ok(());
        }
        self.insertar_en_transaccion(
            tx,
            "stock.updated",
            json!({
                "order_id": origen,
                "tipo": tipo_evento,
                "items": items,
            }),
        )
        .await?;
        Ok(())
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
        // La política RLS del outbox es admin/servicio (ADR-0054). Si la
        // transacción corre con claims de usuario (p. ej. empresario), se
        // eleva solo durante el INSERT y se restauran los claims al terminar
        // para no debilitar el aislamiento del resto de la transacción.
        let claims_previos: Option<String> =
            sqlx::query_scalar("SELECT current_setting('request.jwt.claims', true)")
                .fetch_one(&mut **tx)
                .await
                .map_err(interno)?;
        let elevar = claims_previos.as_deref() != Some(crate::db::CLAIMS_SERVICIO);
        if elevar {
            sqlx::query("SELECT set_config('request.jwt.claims', $1, true)")
                .bind(crate::db::CLAIMS_SERVICIO)
                .execute(&mut **tx)
                .await
                .map_err(interno)?;
        }
        let resultado = sqlx::query(&sql)
            .bind(event_id)
            .bind(tipo)
            .bind(sqlx::types::Json(&payload))
            .execute(&mut **tx)
            .await;
        if elevar && resultado.is_ok() {
            let previos = claims_previos
                .as_deref()
                .unwrap_or(crate::db::CLAIMS_SERVICIO);
            sqlx::query("SELECT set_config('request.jwt.claims', $1, true)")
                .bind(previos)
                .execute(&mut **tx)
                .await
                .map_err(interno)?;
        }
        resultado.map_err(interno)?;
        Ok(event_id.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_crear_la_tabla_desde_la_configuracion() {
        let outbox = Outbox::nueva("inventory.outbox");
        assert_eq!(outbox.tabla(), "inventory.outbox");
    }
}
