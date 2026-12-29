//! Rutas HTTP de zonas de cobertura logística (`/api/v2/logistica/zonas`).

use crate::auth::UsuarioContexto;
use crate::envios::{CambioZona, NuevaZona};
use crate::errors::ApiError;
use crate::http::Cuerpo;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;

const ROLES_ADMIN: [&str; 2] = ["super_admin", "platform_admin"];
const ROLES_EMPRESA: [&str; 1] = ["empresario"];
const ROLES_ZONAS: [&str; 3] = ["super_admin", "platform_admin", "empresario"];
const CAP_FULFILLMENT: &[&str] = &["fulfillment_delivery"];

fn error_campo(campo: &str, restricciones: &[&str]) -> Value {
    json!({ "campo": campo, "restricciones": restricciones })
}

fn validar_texto(
    valor: Option<&Value>,
    campo: &str,
    min: usize,
    max: usize,
    requerido: bool,
    errores: &mut Vec<Value>,
) -> Option<String> {
    match valor {
        None | Some(Value::Null) => {
            if requerido {
                errores.push(error_campo(campo, &["isString", "length"]));
            }
            None
        }
        Some(Value::String(texto)) => {
            let limpio = texto.trim();
            if limpio.len() < min || limpio.len() > max {
                errores.push(error_campo(campo, &["length"]));
                None
            } else {
                Some(limpio.to_string())
            }
        }
        _ => {
            errores.push(error_campo(campo, &["isString"]));
            None
        }
    }
}

fn validar_codigo(valor: Option<&Value>, errores: &mut Vec<Value>) -> Option<String> {
    let Some(Value::String(texto)) = valor else {
        errores.push(error_campo("codigo", &["isString", "matches"]));
        return None;
    };
    let codigo = texto.trim().to_lowercase();
    let valido = (2..=32).contains(&codigo.len())
        && codigo
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        && codigo
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-');
    if !valido {
        errores.push(error_campo("codigo", &["matches"]));
        return None;
    }
    Some(codigo)
}

fn validar_uuid_opcional(
    valor: Option<&Value>,
    campo: &str,
    errores: &mut Vec<Value>,
) -> Option<String> {
    match valor {
        None | Some(Value::Null) => None,
        Some(Value::String(texto)) if texto.trim().is_empty() => None,
        Some(Value::String(texto)) => {
            if uuid::Uuid::parse_str(texto.trim()).is_err() {
                errores.push(error_campo(campo, &["isUuid"]));
                None
            } else {
                Some(texto.trim().to_string())
            }
        }
        _ => {
            errores.push(error_campo(campo, &["isUuid"]));
            None
        }
    }
}

fn es_admin(usuario: &UsuarioContexto) -> bool {
    ROLES_ADMIN.contains(&usuario.rol.as_str())
}

async fn exigir_acceso(state: &AppState, usuario: &UsuarioContexto) -> Result<(), ApiError> {
    usuario.exigir_roles(&ROLES_ZONAS, &[])?;
    if !es_admin(usuario) {
        state.exigir_capacidades(usuario, CAP_FULFILLMENT).await?;
    }
    Ok(())
}

fn empresa_de(
    usuario: &UsuarioContexto,
    params: &HashMap<String, String>,
) -> Result<Option<String>, ApiError> {
    if es_admin(usuario) {
        match params
            .get("empresa_id")
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
        {
            None => Ok(None),
            Some(valor) => {
                if uuid::Uuid::parse_str(valor).is_err() {
                    return Err(ApiError::validacion(Value::Array(vec![error_campo(
                        "empresa_id",
                        &["isUuid"],
                    )])));
                }
                Ok(Some(valor.to_string()))
            }
        }
    } else {
        Ok(Some(usuario.tenant()?.to_string()))
    }
}

/// `GET /api/v2/logistica/zonas`: zonas activas/no eliminadas.
pub async fn listar(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    exigir_acceso(&state, &usuario).await?;
    let empresa = empresa_de(&usuario, &params)?;
    let zonas = state.envios.listar_zonas(empresa.as_deref()).await?;
    Ok(Json(serde_json::to_value(zonas).unwrap_or(Value::Null)))
}

/// `POST /api/v2/logistica/zonas`: crea una zona de cobertura.
pub async fn crear(
    State(state): State<AppState>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    exigir_acceso(&state, &usuario).await?;
    let objeto = cuerpo.as_object().cloned().unwrap_or_default();
    let mut errores = Vec::new();
    let nombre = validar_texto(objeto.get("nombre"), "nombre", 2, 120, true, &mut errores)
        .unwrap_or_default();
    let codigo = validar_codigo(objeto.get("codigo"), &mut errores).unwrap_or_default();
    let color = validar_texto(objeto.get("color"), "color", 0, 32, false, &mut errores);
    let negocio_id = validar_uuid_opcional(objeto.get("negocio_id"), "negocio_id", &mut errores);
    let empresa_id = if es_admin(&usuario) {
        match validar_uuid_opcional(objeto.get("empresa_id"), "empresa_id", &mut errores) {
            Some(valor) => valor,
            None => {
                errores.push(error_campo("empresa_id", &["isUuid", "required"]));
                String::new()
            }
        }
    } else {
        usuario.tenant()?.to_string()
    };
    if !errores.is_empty() {
        return Err(ApiError::validacion(Value::Array(errores)));
    }
    let zona = state
        .envios
        .crear_zona(&NuevaZona {
            empresa_id,
            negocio_id,
            nombre,
            codigo,
            color,
        })
        .await?;
    Ok(Json(serde_json::to_value(zona).unwrap_or(Value::Null)))
}

/// `PATCH /api/v2/logistica/zonas/{id}`: actualiza nombre/código/color/activo.
pub async fn actualizar(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    exigir_acceso(&state, &usuario).await?;
    let objeto = cuerpo.as_object().cloned().unwrap_or_default();
    let mut errores = Vec::new();
    let nombre = validar_texto(objeto.get("nombre"), "nombre", 2, 120, false, &mut errores);
    let codigo = if objeto.get("codigo").is_some() {
        validar_codigo(objeto.get("codigo"), &mut errores)
    } else {
        None
    };
    let color = if objeto.contains_key("color") {
        validar_texto(objeto.get("color"), "color", 0, 32, false, &mut errores)
    } else {
        None
    };
    let activo = objeto.get("activo").and_then(Value::as_bool);
    if objeto.get("activo").is_some_and(|v| !v.is_boolean()) {
        errores.push(error_campo("activo", &["isBoolean"]));
    }
    if nombre.is_none() && codigo.is_none() && !objeto.contains_key("color") && activo.is_none() {
        errores.push(error_campo("cambios", &["required"]));
    }
    if !errores.is_empty() {
        return Err(ApiError::validacion(Value::Array(errores)));
    }
    let empresa = if es_admin(&usuario) {
        None
    } else {
        Some(usuario.tenant()?.to_string())
    };
    let zona = state
        .envios
        .actualizar_zona(
            &id,
            empresa.as_deref(),
            &CambioZona {
                nombre,
                codigo,
                color,
                activo,
            },
        )
        .await?;
    Ok(Json(serde_json::to_value(zona).unwrap_or(Value::Null)))
}

/// `DELETE /api/v2/logistica/zonas/{id}`: borrado lógico de la zona.
pub async fn eliminar(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    exigir_acceso(&state, &usuario).await?;
    let empresa = if es_admin(&usuario) {
        None
    } else {
        Some(usuario.tenant()?.to_string())
    };
    state.envios.eliminar_zona(&id, empresa.as_deref()).await?;
    Ok(Json(json!({ "id": id, "eliminado": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_validar_codigo_de_zona() {
        let mut errores = Vec::new();
        assert_eq!(
            validar_codigo(Some(&json!("Centro-1")), &mut errores).as_deref(),
            Some("centro-1")
        );
        assert!(errores.is_empty());
        assert!(validar_codigo(Some(&json!("x")), &mut errores).is_none());
        assert!(validar_codigo(Some(&json!("con espacio")), &mut errores).is_none());
        assert!(!errores.is_empty());
    }

    #[test]
    fn debe_validar_nombre_y_campos_requeridos() {
        let mut errores = Vec::new();
        assert_eq!(
            validar_texto(
                Some(&json!(" Centro ")),
                "nombre",
                2,
                120,
                true,
                &mut errores
            )
            .as_deref(),
            Some("Centro")
        );
        assert!(validar_texto(Some(&json!("x")), "nombre", 2, 120, true, &mut errores).is_none());
        assert!(validar_texto(None, "color", 0, 32, false, &mut errores).is_none());
        assert!(errores.len() == 1);
    }
}
