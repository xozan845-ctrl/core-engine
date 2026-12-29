//! Alta de empresa logística independiente (`/api/v2/logistics/companies`).
//!
//! Reutiliza el alta de empresas con la vertical y pack de flota, marca el
//! tenant como logística independiente y deja al actor como empresario del
//! nuevo tenant.

use super::empresas::{capacidades_extra, PERFIL};
use super::validacion::{campo, validar, Regla, ReglaCampo};
use super::Cuerpo;
use crate::auth::UsuarioContexto;
use crate::dominio::empresas::CrearEmpresa;
use crate::errors::ApiError;
use crate::state::AppState;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::{json, Value};

const VERTICAL_LOGISTICA: &str = "flota";
const PACK_LOGISTICA: &str = "pack_flota";
const PACK_LOGISTICA_VERSION: i32 = 1;

pub(crate) const CREAR_EMPRESA_LOGISTICA: &[ReglaCampo] = &[
    campo("nombre", true, &[Regla::Texto, Regla::Longitud(2, 160)]),
    campo("slug", false, &[Regla::Texto, Regla::Longitud(2, 80)]),
    campo(
        "negocio_nombre",
        false,
        &[Regla::Texto, Regla::Longitud(2, 120)],
    ),
    campo(
        "region_tributaria",
        false,
        &[Regla::Texto, Regla::MaxLongitud(16)],
    ),
    campo("capacidades_extra", false, &[Regla::Arreglo]),
];

/// POST /api/v2/logistics/companies
pub async fn crear(
    State(state): State<AppState>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(CREAR_EMPRESA_LOGISTICA, &dto)?;
    validar(PERFIL, &dto)?;
    let actor = UsuarioContexto::desde_headers_o_error(&headers)?;
    actor.exigir_roles(&["empresario", "vendedor"], &[])?;
    let nombre = dto
        .get("nombre")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let slug = dto
        .get("slug")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .map(str::to_string);
    let negocio_nombre = dto
        .get("negocio_nombre")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .map(str::to_string);
    let region_tributaria = dto
        .get("region_tributaria")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .map(str::to_string);
    let capacidades = capacidades_extra(&dto)?;

    let servicios = state.servicios()?;
    servicios.suscripciones.exigir_empresa_extra(&actor).await?;
    let empresa = servicios
        .empresas
        .crear(CrearEmpresa {
            usuario_id: actor.user_id,
            nombre: nombre.clone(),
            slug,
            perfil: json!({ "nombre": nombre }),
            vertical_id: Some(VERTICAL_LOGISTICA.to_string()),
            pack_codigo: Some(PACK_LOGISTICA.to_string()),
            pack_version: Some(PACK_LOGISTICA_VERSION),
            negocio_nombre,
            region_tributaria,
            capacidades_extra: capacidades,
            es_empresa_logistica: true,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(empresa)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_validar_alta_de_empresa_logistica() {
        assert!(validar(
            CREAR_EMPRESA_LOGISTICA,
            &json!({"nombre": "Rutas del Pacífico", "slug": "rutas-del-pacifico"})
        )
        .is_ok());
        assert!(validar(
            CREAR_EMPRESA_LOGISTICA,
            &json!({"nombre": "x", "slug": " "})
        )
        .is_err());
        assert!(validar(
            CREAR_EMPRESA_LOGISTICA,
            &json!({"nombre": "Rutas", "capacity": []})
        )
        .is_ok());
    }
}
