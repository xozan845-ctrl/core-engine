//! Handlers del enlace compartible para crear tiendas.

use super::validacion::{campo, validar, Regla, ReglaCampo};
use super::Cuerpo;
use crate::auth::UsuarioContexto;
use crate::dominio::personal::{AceptarInvitacionTienda, CrearInvitacionTienda};
use crate::errors::ApiError;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;
use std::collections::HashMap;

const CREAR: &[ReglaCampo] = &[campo("negocio_id", false, &[Regla::Uuid])];

const ACEPTAR: &[ReglaCampo] = &[
    campo("correo", true, &[Regla::Correo]),
    campo("nombre", true, &[Regla::Texto, Regla::Longitud(2, 120)]),
    campo("contrasena", true, &[Regla::Texto, Regla::MinLongitud(12)]),
];

fn created(valor: Value) -> Result<Response, ApiError> {
    Ok((StatusCode::CREATED, Json(valor)).into_response())
}

fn ok(valor: Value) -> Result<Response, ApiError> {
    Ok(Json(valor).into_response())
}

fn actor(headers: &HeaderMap) -> Result<UsuarioContexto, ApiError> {
    UsuarioContexto::desde_headers_o_error(headers)
}

pub async fn listar(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let negocio_id = query
        .get("negocio_id")
        .map(String::as_str)
        .map(str::trim)
        .filter(|valor| !valor.is_empty());
    let invitaciones = state
        .servicios()?
        .personal
        .listar_invitaciones_tienda(&actor, &empresa_id, negocio_id)
        .await?;
    ok(Value::Array(invitaciones))
}

pub async fn crear(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(CREAR, &dto)?;
    let actor = actor(&headers)?;
    let invitacion = state
        .servicios()?
        .personal
        .crear_invitacion_tienda(
            &actor,
            &empresa_id,
            CrearInvitacionTienda {
                negocio_id: dto
                    .get("negocio_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            },
        )
        .await?;
    created(invitacion)
}

pub async fn revocar(
    State(state): State<AppState>,
    Path((empresa_id, invitacion_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let respuesta = state
        .servicios()?
        .personal
        .revocar_invitacion_tienda(&actor, &empresa_id, &invitacion_id)
        .await?;
    ok(respuesta)
}

pub async fn consultar(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let invitacion = state
        .servicios()?
        .personal
        .consultar_invitacion_tienda(&token)
        .await?;
    ok(invitacion)
}

pub async fn aceptar(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(ACEPTAR, &dto)?;
    let sesion = state
        .servicios()?
        .personal
        .aceptar_invitacion_tienda(
            &token,
            AceptarInvitacionTienda {
                correo: texto(&dto, "correo"),
                nombre: texto(&dto, "nombre"),
                contrasena: texto(&dto, "contrasena"),
            },
        )
        .await?;
    created(sesion)
}

pub async fn aceptar_existente(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let sesion = state
        .servicios()?
        .personal
        .aceptar_invitacion_tienda_existente(&token, &actor)
        .await?;
    created(sesion)
}

fn texto(valor: &Value, clave: &str) -> String {
    valor
        .get(clave)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debe_validar_los_dtos_de_invitacion_tienda() {
        assert!(validar(CREAR, &json!({})).is_ok());
        assert!(validar(
            CREAR,
            &json!({"negocio_id": "11111111-1111-4111-8111-111111111111"})
        )
        .is_ok());
        assert!(validar(CREAR, &json!({"negocio_id": "no-uuid"})).is_err());
        assert!(validar(
            ACEPTAR,
            &json!({
                "correo": "persona@empresa.test",
                "nombre": "Persona",
                "contrasena": "ClaveSegura2026!"
            })
        )
        .is_ok());
        assert!(validar(
            ACEPTAR,
            &json!({
                "correo": "persona@empresa.test",
                "nombre": "Persona",
                "contrasena": "corta"
            })
        )
        .is_err());
    }
}
