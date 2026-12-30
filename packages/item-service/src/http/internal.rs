//! Endpoints internos protegidos por `x-internal-key`.

use crate::auth::clave_interna_valida;
use crate::errors::ApiError;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;

fn exigir_clave(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    if clave_interna_valida(headers, state.config.internal_api_key.as_deref()) {
        Ok(())
    } else {
        Err(ApiError::acceso_denegado("Clave interna invalida."))
    }
}

fn ok(valor: Value) -> Result<Response, ApiError> {
    Ok(Json(valor).into_response())
}

fn ids_de_lote(valor: &str) -> Vec<String> {
    valor
        .split(',')
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect()
}

/// Contrato v2: metadata del item sin `precio` ni `stock`.
fn sin_proyecciones(mut valor: Value) -> Value {
    if let Some(objeto) = valor.as_object_mut() {
        objeto.remove("precio");
        objeto.remove("stock");
        objeto.remove("seriales_disponibles");
    }
    valor
}

/// `GET /internal/v2/items/lote`.
pub async fn lote_items_v2(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    exigir_clave(&state, &headers)?;
    let skus = ids_de_lote(query.get("skus").map(String::as_str).unwrap_or(""));
    let items = state.items()?.lote_por_skus(&skus).await?;
    ok(Value::Array(
        items.into_iter().map(sin_proyecciones).collect(),
    ))
}

/// `GET /internal/v2/items/:id`.
pub async fn item_por_id_v2(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    exigir_clave(&state, &headers)?;
    let item = state
        .items()?
        .encontrar_por_id(&id, None)
        .await?
        .ok_or_else(|| ApiError::no_encontrado("Item", &id))?;
    ok(sin_proyecciones(item))
}

/// `GET /internal/v2/items/empresa/:empresa_id/productos`.
///
/// Catálogo activo de productos del negocio (enriquecido con precio y stock)
/// para que stores-service genere las ofertas automáticas de cada tienda.
pub async fn productos_para_tiendas(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(empresa_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    exigir_clave(&state, &headers)?;
    let negocio_id = query
        .get("negocio_id")
        .map(String::as_str)
        .map(str::trim)
        .filter(|valor| !valor.is_empty());
    let mut salida = Vec::new();
    let mut pagina = 1i64;
    loop {
        let mut filtros = json!({
            "empresa_id": empresa_id,
            "tipo": "producto",
            "pagina": pagina.to_string(),
            "limite": "100",
        });
        if let Some(negocio_id) = negocio_id {
            filtros["negocio_id"] = json!(negocio_id);
        }
        let respuesta = state.items()?.listar_enriquecido(&filtros).await?;
        let items = respuesta
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let total = respuesta.get("total").and_then(Value::as_i64).unwrap_or(0);
        let recibidos = items.len() as i64;
        salida.extend(items.into_iter().filter(|item| {
            item.get("precio")
                .and_then(Value::as_str)
                .is_some_and(|precio| !precio.trim().is_empty())
        }));
        if recibidos == 0 || pagina * 100 >= total || pagina >= 100 {
            break;
        }
        pagina += 1;
    }
    ok(Value::Array(salida))
}

/// POST /internal/item/tenant/exportar
pub async fn exportar_tenant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(dto): Json<crate::lifecycle::TenantRequest>,
) -> Result<Response, ApiError> {
    exigir_clave(&state, &headers)?;
    let datos = crate::lifecycle::exportar(state.db()?, &dto)
        .await
        .map_err(error_interno)?;
    ok(json!({ "servicio": "item", "estado": "completado", "datos": datos }))
}

/// POST /internal/item/tenant/purgar
pub async fn purgar_tenant(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(dto): Json<crate::lifecycle::TenantRequest>,
) -> Result<Response, ApiError> {
    exigir_clave(&state, &headers)?;
    let detalle = crate::lifecycle::purgar(state.db()?, &dto)
        .await
        .map_err(error_interno)?;
    ok(json!({ "servicio": "item", "estado": "completado", "detalle": detalle }))
}

fn error_interno(_: sqlx::Error) -> ApiError {
    ApiError::interno()
}
