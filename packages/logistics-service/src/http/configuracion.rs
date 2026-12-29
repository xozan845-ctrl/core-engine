//! Configuración operativa de logística (`/api/v2/logistica/configuracion`).

use crate::auth::UsuarioContexto;
use crate::envios::CambioConfiguracion;
use crate::errors::ApiError;
use crate::http::Cuerpo;
use crate::state::AppState;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;

const ROLES_ADMIN: [&str; 2] = ["super_admin", "platform_admin"];
const ROLES_EMPRESA: [&str; 1] = ["empresario"];
const ROLES_CONFIG: [&str; 3] = ["super_admin", "platform_admin", "empresario"];
const CAP_FULFILLMENT: &[&str] = &["fulfillment_delivery"];

fn error_campo(campo: &str, restricciones: &[&str]) -> Value {
    json!({ "campo": campo, "restricciones": restricciones })
}

fn es_admin(usuario: &UsuarioContexto) -> bool {
    ROLES_ADMIN.contains(&usuario.rol.as_str())
}

async fn exigir_acceso(state: &AppState, usuario: &UsuarioContexto) -> Result<(), ApiError> {
    usuario.exigir_roles(&ROLES_CONFIG, &[])?;
    if !es_admin(usuario) {
        state.exigir_capacidades(usuario, CAP_FULFILLMENT).await?;
    }
    Ok(())
}

fn validar_uuid(valor: Option<&Value>, campo: &str, errores: &mut Vec<Value>) -> Option<String> {
    match valor {
        Some(Value::String(texto)) if !texto.trim().is_empty() => {
            if uuid::Uuid::parse_str(texto.trim()).is_err() {
                errores.push(error_campo(campo, &["isUuid"]));
                None
            } else {
                Some(texto.trim().to_string())
            }
        }
        _ => {
            errores.push(error_campo(campo, &["isUuid", "required"]));
            None
        }
    }
}

fn es_correo_valido(valor: &str) -> bool {
    if valor.len() > 160 || valor.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((usuario, dominio)) = valor.split_once('@') else {
        return false;
    };
    !usuario.is_empty()
        && dominio.contains('.')
        && !dominio.starts_with('.')
        && !dominio.ends_with('.')
}

fn es_hora_valida(valor: &str) -> bool {
    let mut partes = valor.split(':');
    let (Some(hora), Some(minuto), None) = (partes.next(), partes.next(), partes.next()) else {
        return false;
    };
    if hora.len() != 2
        || minuto.len() != 2
        || !hora.bytes().all(|byte| byte.is_ascii_digit())
        || !minuto.bytes().all(|byte| byte.is_ascii_digit())
    {
        return false;
    }
    let Ok(hora) = hora.parse::<u8>() else {
        return false;
    };
    let Ok(minuto) = minuto.parse::<u8>() else {
        return false;
    };
    hora <= 23 && minuto <= 59
}

fn leer_texto_limpiable(
    objeto: &serde_json::Map<String, Value>,
    campo: &str,
    max: usize,
    errores: &mut Vec<Value>,
) -> Option<String> {
    if !objeto.contains_key(campo) {
        return None;
    }
    match objeto.get(campo) {
        None | Some(Value::Null) => Some(String::new()),
        Some(Value::String(texto)) => {
            let limpio = texto.trim();
            if limpio.chars().count() > max {
                errores.push(error_campo(campo, &["maxLength"]));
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

fn leer_booleano(
    objeto: &serde_json::Map<String, Value>,
    campo: &str,
    errores: &mut Vec<Value>,
) -> Option<bool> {
    if !objeto.contains_key(campo) {
        return None;
    }
    match objeto.get(campo) {
        Some(Value::Bool(valor)) => Some(*valor),
        _ => {
            errores.push(error_campo(campo, &["isBoolean"]));
            None
        }
    }
}

fn validar_cambios(
    objeto: &serde_json::Map<String, Value>,
) -> Result<CambioConfiguracion, ApiError> {
    let mut errores = Vec::new();
    let nombre_operacion = if objeto.contains_key("nombre_operacion") {
        match objeto.get("nombre_operacion") {
            Some(Value::String(texto)) => {
                let limpio = texto.trim();
                if !(2..=120).contains(&limpio.chars().count()) {
                    errores.push(error_campo("nombre_operacion", &["length"]));
                    None
                } else {
                    Some(limpio.to_string())
                }
            }
            _ => {
                errores.push(error_campo("nombre_operacion", &["isString"]));
                None
            }
        }
    } else {
        None
    };
    let telefono_contacto = leer_texto_limpiable(objeto, "telefono_contacto", 32, &mut errores);
    let correo_contacto = leer_texto_limpiable(objeto, "correo_contacto", 160, &mut errores);
    if let Some(correo) = correo_contacto.as_deref() {
        if !correo.is_empty() && !es_correo_valido(correo) {
            errores.push(error_campo("correo_contacto", &["isEmail"]));
        }
    }
    let hora_corte = leer_texto_limpiable(objeto, "hora_corte", 5, &mut errores);
    if let Some(hora) = hora_corte.as_deref() {
        if !hora.is_empty() && !es_hora_valida(hora) {
            errores.push(error_campo("hora_corte", &["matches"]));
        }
    }
    let permitir_contraentrega = leer_booleano(objeto, "permitir_contraentrega", &mut errores);
    let notificar_incidencias = leer_booleano(objeto, "notificar_incidencias", &mut errores);
    let hay_cambios = nombre_operacion.is_some()
        || telefono_contacto.is_some()
        || correo_contacto.is_some()
        || hora_corte.is_some()
        || permitir_contraentrega.is_some()
        || notificar_incidencias.is_some();
    if !hay_cambios && errores.is_empty() {
        errores.push(error_campo("cambios", &["required"]));
    }
    if !errores.is_empty() {
        return Err(ApiError::validacion(Value::Array(errores)));
    }
    Ok(CambioConfiguracion {
        nombre_operacion,
        telefono_contacto,
        correo_contacto,
        hora_corte,
        permitir_contraentrega,
        notificar_incidencias,
    })
}

fn empresa_consulta(
    usuario: &UsuarioContexto,
    params: &HashMap<String, String>,
) -> Result<String, ApiError> {
    if es_admin(usuario) {
        let valor = params
            .get("empresa_id")
            .map(|texto| texto.trim())
            .filter(|texto| !texto.is_empty())
            .ok_or_else(|| {
                ApiError::validacion(Value::Array(vec![error_campo(
                    "empresa_id",
                    &["isUuid", "required"],
                )]))
            })?;
        if uuid::Uuid::parse_str(valor).is_err() {
            return Err(ApiError::validacion(Value::Array(vec![error_campo(
                "empresa_id",
                &["isUuid"],
            )])));
        }
        Ok(valor.to_string())
    } else {
        Ok(usuario.tenant()?.to_string())
    }
}

/// `GET /api/v2/logistica/configuracion`: configuración de la empresa.
pub async fn obtener(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    exigir_acceso(&state, &usuario).await?;
    let empresa = empresa_consulta(&usuario, &params)?;
    let configuracion = state.envios.obtener_configuracion(&empresa).await?;
    Ok(Json(
        serde_json::to_value(configuracion).unwrap_or(Value::Null),
    ))
}

/// `PATCH /api/v2/logistica/configuracion`: actualiza o crea la configuración.
pub async fn actualizar(
    State(state): State<AppState>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    exigir_acceso(&state, &usuario).await?;
    let Some(objeto) = cuerpo.as_object() else {
        return Err(ApiError::validacion(Value::Array(vec![error_campo(
            "body",
            &["isObject"],
        )])));
    };
    let cambio = validar_cambios(objeto)?;
    let empresa = if es_admin(&usuario) {
        let mut errores = Vec::new();
        let empresa = validar_uuid(objeto.get("empresa_id"), "empresa_id", &mut errores);
        if !errores.is_empty() {
            return Err(ApiError::validacion(Value::Array(errores)));
        }
        empresa.expect("empresa validada")
    } else {
        usuario.tenant()?.to_string()
    };
    let configuracion = state
        .envios
        .actualizar_configuracion(&empresa, &cambio)
        .await?;
    Ok(Json(
        serde_json::to_value(configuracion).unwrap_or(Value::Null),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn objeto(valor: Value) -> serde_json::Map<String, Value> {
        valor.as_object().cloned().unwrap_or_default()
    }

    #[test]
    fn debe_validar_correo_y_hora() {
        assert!(es_correo_valido("logistica@empresa.test"));
        assert!(!es_correo_valido("sin-correo"));
        assert!(!es_correo_valido("a@b"));
        assert!(es_hora_valida("08:30"));
        assert!(es_hora_valida("23:59"));
        assert!(!es_hora_valida("24:00"));
        assert!(!es_hora_valida("8:30"));
    }

    #[test]
    fn debe_validar_cambios_parciales() {
        let cambio = validar_cambios(&objeto(json!({
            "nombre_operacion": " Operación Norte ",
            "telefono_contacto": " +505 8888 1111 ",
            "correo_contacto": "ops@empresa.test",
            "hora_corte": "17:00",
            "permitir_contraentrega": true,
            "notificar_incidencias": false
        })))
        .expect("cambios válidos");
        assert_eq!(cambio.nombre_operacion.as_deref(), Some("Operación Norte"));
        assert_eq!(cambio.telefono_contacto.as_deref(), Some("+505 8888 1111"));
        assert_eq!(cambio.hora_corte.as_deref(), Some("17:00"));
        assert_eq!(cambio.permitir_contraentrega, Some(true));
        assert_eq!(cambio.notificar_incidencias, Some(false));
    }

    #[test]
    fn debe_rechazar_campos_invalidos_y_vacios() {
        let error = validar_cambios(&objeto(json!({
            "nombre_operacion": "x",
            "correo_contacto": "invalido",
            "hora_corte": "25:99",
            "permitir_contraentrega": "si"
        })))
        .expect_err("cambios inválidos");
        assert_eq!(error.codigo, "VALIDACION");
        let error = validar_cambios(&objeto(json!({}))).expect_err("sin cambios");
        assert_eq!(error.codigo, "VALIDACION");
    }
}
