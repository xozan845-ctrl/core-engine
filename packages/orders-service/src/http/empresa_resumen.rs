//! Resumen operativo de empresa (`GET /orders/empresa/resumen`).

use super::{ok, query};
use crate::errors::ApiError;
use crate::state::AppState;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};
use std::collections::HashMap;
use uuid::Uuid;

pub fn rutas() -> Router<AppState> {
    Router::new().route("/api/v2/orders/empresa/resumen", get(resumen_por_negocio))
}

async fn resumen_por_negocio(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(
        &headers,
        &["super_admin", "empresario", "platform_admin"],
        &["ordenes.leer"],
    )?;
    let empresa = if usuario.es_empresario_o_rol_configurable() {
        usuario.tenant()?.to_string()
    } else {
        query(&params, "empresaId")
            .filter(|valor| !valor.is_empty())
            .map(str::to_string)
            .ok_or_else(|| {
                ApiError::dominio("EMPRESA_REQUERIDA", "Indique la empresa a consultar.")
            })?
    };
    let desde = fecha_resumen(query(&params, "desde"))?;
    let hasta = fecha_resumen(query(&params, "hasta"))?;
    if query(&params, "formato") == Some("inicio") {
        let negocio = match query(&params, "negocioId") {
            Some(valor) => Some(validar_uuid_consulta(valor)?),
            None => None,
        };
        let resumen = state
            .vistas()?
            .resumen_inicio_empresa(
                state.db()?,
                &empresa,
                negocio.as_deref(),
                desde.as_deref(),
                hasta.as_deref(),
            )
            .await?;
        return ok(resumen);
    }
    let negocio = usuario
        .negocio_id
        .clone()
        .or_else(|| query(&params, "negocioId").map(ToString::to_string));
    let filas = state
        .vistas()?
        .resumen_por_negocio(
            state.db()?,
            &empresa,
            negocio.as_deref(),
            desde.as_deref(),
            hasta.as_deref(),
        )
        .await?;
    ok(Value::Array(filas))
}

fn validar_uuid_consulta(valor: &str) -> Result<String, ApiError> {
    let limpio = valor.trim();
    if Uuid::parse_str(limpio).is_err() {
        return Err(ApiError::validacion(json!([
            {"campo": "negocioId", "restricciones": ["isUuid"]}
        ])));
    }
    Ok(limpio.to_string())
}

fn fecha_resumen(valor: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(valor) = valor.filter(|valor| !valor.is_empty()) else {
        return Ok(None);
    };
    let valido = chrono::NaiveDate::parse_from_str(valor, "%Y-%m-%d").is_ok()
        || chrono::DateTime::parse_from_rfc3339(valor).is_ok();
    if !valido {
        return Err(ApiError::validacion(json!([
            {"campo": "fecha", "restricciones": ["isDate"]}
        ])));
    }
    Ok(Some(valor.to_string()))
}
