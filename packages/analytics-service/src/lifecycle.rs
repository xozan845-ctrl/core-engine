//! Ciclo de vida del tenant en analítica.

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
    for (nombre, tabla) in [
        ("hechos_venta", "analytics.hechos_venta"),
        ("comisiones", "analytics.comisiones"),
        ("reportes_programados", "analytics.reportes_programados"),
        ("reporte_ejecuciones", "analytics.reporte_ejecuciones"),
    ] {
        let valor: Value = sqlx::query_scalar(&format!(
            "SELECT COALESCE(jsonb_agg(to_jsonb(t)), '[]'::jsonb)
               FROM {tabla} t WHERE t.empresa_id = $1"
        ))
        .bind(empresa)
        .fetch_one(&mut *tx)
        .await?;
        datos.insert(nombre.into(), valor);
    }
    tx.commit().await?;
    Ok(Value::Object(datos))
}

pub async fn purgar(db: &Db, req: &TenantRequest) -> Result<Value, sqlx::Error> {
    let empresa = empresa(req).map_err(sqlx::Error::Protocol)?;
    let mut tx = db.transaccion_servicio().await?;
    for tabla in [
        "analytics.reporte_ejecuciones",
        "analytics.reportes_programados",
        "analytics.comisiones",
        "analytics.hechos_venta",
    ] {
        sqlx::query(&format!("DELETE FROM {tabla} WHERE empresa_id = $1"))
            .bind(empresa)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(json!({ "empresa_id": req.empresa_id, "purgado": true }))
}
