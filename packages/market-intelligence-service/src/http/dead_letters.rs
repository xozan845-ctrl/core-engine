//! Endpoints internos para inspeccionar y reprocesar mensajes muertos (R-AR-4).
//!
//! Requieren `x-internal-key` (R-DS-5). El replay es idempotente: una vez que
//! la fila queda `reprocesado`, las llamadas siguientes no vuelven a publicar.

use crate::dead_letters::DeadLetters;
use crate::errors::ApiError;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

pub fn rutas() -> Router<AppState> {
    Router::new()
        .route("/internal/intelligence/dead-letters", get(listar))
        .route("/internal/intelligence/dead-letters/{id}", get(detalle))
        .route(
            "/internal/intelligence/dead-letters/{id}/replay",
            post(replay),
        )
}

fn exigir_clave(state: &AppState, headers: &HeaderMap) -> Result<(), ApiError> {
    let esperada = state.config.internal_api_key.as_deref().unwrap_or("");
    let recibida = headers
        .get("x-internal-key")
        .and_then(|valor| valor.to_str().ok())
        .unwrap_or("");
    if esperada.is_empty() || recibida != esperada {
        return Err(ApiError::acceso_denegado("Clave interna invalida."));
    }
    Ok(())
}

fn parsear_id(id: &str) -> Result<Uuid, ApiError> {
    Uuid::parse_str(id).map_err(|_| {
        ApiError::validacion(json!([{
            "campo": "id",
            "restricciones": ["isUuid"],
        }]))
    })
}

fn filtros(params: &HashMap<String, String>) -> Result<(Option<String>, i64), ApiError> {
    let estado = match params
        .get("estado")
        .map(String::as_str)
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
    {
        None => None,
        Some("pendiente") => Some("pendiente".to_string()),
        Some("reprocesado") => Some("reprocesado".to_string()),
        Some(_) => {
            return Err(ApiError::validacion(json!([{
                "campo": "estado",
                "restricciones": ["in:pendiente,reprocesado"],
            }])))
        }
    };
    let limite = params
        .get("limite")
        .and_then(|valor| valor.parse::<i64>().ok())
        .unwrap_or(50)
        .clamp(1, 200);
    Ok((estado, limite))
}

fn error_dlq(operacion: &str, error: impl std::fmt::Display) -> ApiError {
    crate::logs::error(
        "dlq",
        crate::campos! {
            "msg": "Fallo al operar sobre dead_letters",
            "operacion": operacion,
            "err": error.to_string(),
        },
    );
    ApiError::interno()
}

/// GET `/internal/intelligence/dead-letters` — lista el parking durable.
pub async fn listar(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    exigir_clave(&state, &headers)?;
    let (estado, limite) = filtros(&params)?;
    let db = state.db()?;
    let dead_letters = DeadLetters::nueva(Arc::clone(db), Arc::clone(&state.metrics));
    let mensajes = dead_letters
        .listar(estado.as_deref(), limite)
        .await
        .map_err(|error| error_dlq("listar", error))?;
    Ok(Json(json!({
        "servicio": "intelligence",
        "total": mensajes.len(),
        "mensajes": mensajes,
    })))
}

/// GET `/internal/intelligence/dead-letters/{id}` — detalle de un mensaje muerto.
pub async fn detalle(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    exigir_clave(&state, &headers)?;
    let id = parsear_id(&id)?;
    let db = state.db()?;
    let dead_letters = DeadLetters::nueva(Arc::clone(db), Arc::clone(&state.metrics));
    let mensaje = dead_letters
        .obtener(id)
        .await
        .map_err(|error| error_dlq("obtener", error))?
        .ok_or_else(|| ApiError::no_encontrado("Mensaje muerto", &id.to_string()))?;
    Ok(Json(mensaje))
}

/// POST `/internal/intelligence/dead-letters/{id}/replay` — reinyecta el mensaje una sola vez.
pub async fn replay(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    exigir_clave(&state, &headers)?;
    let id = parsear_id(&id)?;
    let db = state.db()?;
    let rabbit = state.rabbit()?.clone();
    let actor = headers
        .get("x-request-id")
        .and_then(|valor| valor.to_str().ok())
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .unwrap_or("internal-replay")
        .to_string();
    let dead_letters = DeadLetters::nueva(Arc::clone(db), Arc::clone(&state.metrics));
    let resultado = dead_letters
        .reproducir(id, &actor, move |routing_key, payload, headers| {
            let rabbit = Arc::clone(&rabbit);
            async move { rabbit.republicar(&routing_key, &payload, &headers).await }
        })
        .await
        .map_err(|error| {
            crate::logs::error(
                "dlq",
                crate::campos! {
                    "msg": "Fallo al reprocesar mensaje muerto",
                    "id": id.to_string(),
                    "err": error.to_string(),
                },
            );
            ApiError::nueva(
                "DLQ_REPLAY_FALLIDO",
                "No se pudo reprocesar el mensaje muerto.",
                StatusCode::SERVICE_UNAVAILABLE,
            )
        })?
        .ok_or_else(|| ApiError::no_encontrado("Mensaje muerto", &id.to_string()))?;
    Ok(Json(json!({
        "servicio": "intelligence",
        "id": id.to_string(),
        "reprocesado": resultado.reproducido,
        "mensaje": resultado.mensaje,
    })))
}
