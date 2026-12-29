//! Ciclo de vida del tenant en logística.

use crate::db::Db;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

#[derive(Debug, Deserialize)]
pub struct TenantRequest {
    pub empresa_id: String,
    #[serde(default)]
    pub negocio_ids: Vec<String>,
    #[serde(default)]
    pub usuario_ids: Vec<String>,
}

fn empresa(req: &TenantRequest) -> Result<Uuid, String> {
    Uuid::parse_str(&req.empresa_id).map_err(|_| "empresa_id debe ser UUID".to_string())
}

pub async fn exportar(db: &Db, req: &TenantRequest) -> Result<Value, sqlx::Error> {
    let mut tx = db.transaccion_servicio().await?;
    let empresa = empresa(req).map_err(sqlx::Error::Protocol)?;
    let mut datos = Map::new();
    let envios: Value = sqlx::query_scalar(
        "SELECT COALESCE(jsonb_agg(to_jsonb(t)), '[]'::jsonb)
           FROM logistics.envios t WHERE t.empresa_id = $1",
    )
    .bind(empresa)
    .fetch_one(&mut *tx)
    .await?;
    datos.insert("envios".into(), envios);
    let asignaciones: Value = sqlx::query_scalar(
        "SELECT COALESCE(jsonb_agg(to_jsonb(t)), '[]'::jsonb)
           FROM logistics.asignaciones_envio t
          WHERE t.envio_id IN (SELECT id FROM logistics.envios WHERE empresa_id = $1)",
    )
    .bind(empresa)
    .fetch_one(&mut *tx)
    .await?;
    datos.insert("asignaciones".into(), asignaciones);
    let outbox: Value = sqlx::query_scalar(
        "SELECT COALESCE(jsonb_agg(to_jsonb(t)), '[]'::jsonb)
           FROM logistics.outbox t
          WHERE t.payload->'data'->>'empresa_id' = $1::text
             OR t.payload->'data'->>'order_id' IN (
                  SELECT order_id::text FROM logistics.envios WHERE empresa_id = $1
                )",
    )
    .bind(empresa)
    .fetch_one(&mut *tx)
    .await?;
    datos.insert("outbox".into(), outbox);
    let dead_letters: Value = sqlx::query_scalar(
        "SELECT COALESCE(jsonb_agg(to_jsonb(t)), '[]'::jsonb)
           FROM logistics.dead_letters t
          WHERE encode(t.payload, 'escape') LIKE '%' || $2 || '%'
             OR EXISTS (
                  SELECT 1 FROM logistics.envios e
                   WHERE e.empresa_id = $1
                     AND encode(t.payload, 'escape') LIKE '%' || e.order_id::text || '%'
                )",
    )
    .bind(empresa)
    .bind(empresa.to_string())
    .fetch_one(&mut *tx)
    .await?;
    datos.insert("dead_letters".into(), dead_letters);
    tx.commit().await?;
    Ok(Value::Object(datos))
}

pub async fn purgar(db: &Db, req: &TenantRequest) -> Result<Value, sqlx::Error> {
    let empresa = empresa(req).map_err(sqlx::Error::Protocol)?;
    let mut tx = db.transaccion_servicio().await?;
    sqlx::query(
        "DELETE FROM logistics.dead_letters t
          WHERE encode(t.payload, 'escape') LIKE '%' || $1 || '%'
             OR EXISTS (
                  SELECT 1 FROM logistics.envios e
                   WHERE e.empresa_id = $2
                     AND encode(t.payload, 'escape') LIKE '%' || e.order_id::text || '%'
                )",
    )
    .bind(empresa.to_string())
    .bind(empresa)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM logistics.outbox t
          WHERE t.payload->'data'->>'empresa_id' = $1::text
             OR t.payload->'data'->>'order_id' IN (
                  SELECT order_id::text FROM logistics.envios WHERE empresa_id = $1
                )",
    )
    .bind(empresa)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "DELETE FROM logistics.asignaciones_envio
          WHERE envio_id IN (SELECT id FROM logistics.envios WHERE empresa_id = $1)",
    )
    .bind(empresa)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM logistics.envios WHERE empresa_id = $1")
        .bind(empresa)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(json!({ "empresa_id": req.empresa_id, "purgado": true }))
}
