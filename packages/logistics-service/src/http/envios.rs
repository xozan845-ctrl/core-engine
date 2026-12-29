//! Rutas HTTP de logística: guías de despacho, asignación de flota y
//! transiciones del ciclo de vida de la orden.

use crate::auth::{UsuarioContexto, ROLES_ORDEN};
use crate::clients::OrdenExterna;
use crate::envios::{envio_json, validar_estado_envio, validar_estado_orden, FiltroEnvios};
use crate::errors::ApiError;
use crate::http::Cuerpo;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::Json;
use serde_json::{json, Value};
use std::collections::HashMap;

const CAP_FULFILLMENT: &[&str] = &["fulfillment_delivery"];
const CAP_RUTAS: &[&str] = &["logistica_rutas"];
const ROLES_FLOTA: [&str; 7] = [
    "super_admin",
    "empresario",
    "platform_admin",
    "logistica",
    "coordinador",
    "supervisor",
    "operativo",
];
const ROLES_ADMIN: [&str; 2] = ["super_admin", "platform_admin"];
const ROLES_EMPRESA: [&str; 1] = ["empresario"];

fn error_campo(campo: &str, restricciones: &[&str]) -> Value {
    json!({ "campo": campo, "restricciones": restricciones })
}

fn uuid_opcional(
    params: &HashMap<String, String>,
    campo: &str,
    errores: &mut Vec<Value>,
) -> Option<String> {
    let valor = params
        .get(campo)
        .map(|texto| texto.trim())
        .filter(|texto| !texto.is_empty())?;
    if uuid::Uuid::parse_str(valor).is_err() {
        errores.push(error_campo(campo, &["isUuid"]));
        return None;
    }
    Some(valor.to_string())
}

fn parsear_filtro(
    params: &HashMap<String, String>,
    incluir_empresa: bool,
) -> Result<FiltroEnvios, ApiError> {
    let mut errores = Vec::new();
    let estado = params
        .get("estado")
        .map(|texto| texto.trim())
        .filter(|texto| !texto.is_empty())
        .map(str::to_string);
    if estado.as_deref().is_some_and(|valor| {
        !["en_preparacion", "enviada", "entregada", "cancelada"].contains(&valor)
    }) {
        errores.push(error_campo("estado", &["isIn"]));
    }
    let empresa_id = if incluir_empresa {
        uuid_opcional(params, "empresa_id", &mut errores)
    } else {
        None
    };
    let negocio_id = uuid_opcional(params, "negocio_id", &mut errores);
    let cursor = uuid_opcional(params, "cursor", &mut errores);
    let limite = match params
        .get("limite")
        .map(|texto| texto.trim())
        .filter(|texto| !texto.is_empty())
    {
        None => 200_i64,
        Some(valor) => match valor.parse::<i64>() {
            Ok(numero) if (1..=200).contains(&numero) => numero,
            _ => {
                errores.push(error_campo("limite", &["isInt", "min", "max"]));
                200
            }
        },
    };
    if !errores.is_empty() {
        return Err(ApiError::validacion(Value::Array(errores)));
    }
    Ok(FiltroEnvios {
        estado,
        empresa_id,
        negocio_id,
        cursor,
        limite,
    })
}

fn validar_asignar(cuerpo: &Value) -> Result<String, ApiError> {
    match cuerpo.get("proveedor_tipo").and_then(Value::as_str) {
        Some(tipo @ ("plataforma" | "empresa")) => Ok(tipo.to_string()),
        _ => Err(ApiError::validacion(Value::Array(vec![error_campo(
            "proveedor_tipo",
            &["isIn"],
        )]))),
    }
}

fn validar_avanzar_estado(cuerpo: &Value) -> Result<(String, Option<String>), ApiError> {
    let mut errores = Vec::new();
    let estado = cuerpo.get("estado").and_then(Value::as_str);
    if estado.is_none() {
        errores.push(error_campo("estado", &["isIn"]));
    }
    let motivo = cuerpo.get("motivo");
    if motivo.is_some_and(|valor| !valor.is_null() && !valor.is_string()) {
        errores.push(error_campo("motivo", &["isString"]));
    }
    if !errores.is_empty() {
        return Err(ApiError::validacion(Value::Array(errores)));
    }
    let estado = estado.expect("estado validado").to_string();
    if ![
        "en_preparacion",
        "enviada",
        "entregada",
        "cancelada",
        "devuelta",
    ]
    .contains(&estado.as_str())
    {
        return Err(ApiError::validacion(Value::Array(vec![error_campo(
            "estado",
            &["isIn"],
        )])));
    }
    let motivo = motivo
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|valor| !valor.is_empty());
    Ok((estado, motivo))
}

#[allow(clippy::type_complexity)]
fn validar_pod(
    cuerpo: &Value,
) -> Result<(String, Option<String>, Option<String>, Option<String>), ApiError> {
    let mut errores = Vec::new();
    let receptor = cuerpo
        .get("receptor")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|valor| (1..=120).contains(&valor.len()))
        .map(str::to_string);
    if receptor.is_none() {
        errores.push(error_campo("receptor", &["isString", "length"]));
    }
    let mut uuid = |campo: &str| {
        let valor = cuerpo
            .get(campo)
            .and_then(Value::as_str)
            .filter(|valor| !valor.is_empty());
        if let Some(valor) = valor {
            if uuid::Uuid::parse_str(valor).is_err() {
                errores.push(error_campo(campo, &["isUuid"]));
                return None;
            }
        }
        valor.map(str::to_string)
    };
    let foto = uuid("foto_objeto_id");
    let firma = uuid("firma_objeto_id");
    if foto.is_none() && firma.is_none() {
        errores.push(error_campo("evidencia", &["required"]));
    }
    let notas = cuerpo
        .get("notas")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|valor| !valor.is_empty());
    if !errores.is_empty() {
        return Err(ApiError::validacion(Value::Array(errores)));
    }
    Ok((receptor.expect("receptor validado"), foto, firma, notas))
}

fn validar_avanzar_envio(cuerpo: &Value) -> Result<(String, Option<String>), ApiError> {
    let mut errores = Vec::new();
    let estado = cuerpo.get("estado").and_then(Value::as_str);
    if !matches!(estado, Some("enviada" | "entregada" | "cancelada")) {
        errores.push(error_campo("estado", &["isIn"]));
    }
    let motivo = cuerpo.get("motivo");
    if motivo.is_some_and(|valor| !valor.is_null() && !valor.is_string()) {
        errores.push(error_campo("motivo", &["isString"]));
    }
    if !errores.is_empty() {
        return Err(ApiError::validacion(Value::Array(errores)));
    }
    let estado = estado.expect("estado validado").to_string();
    validar_estado_envio(&estado)?;
    let motivo = motivo
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|valor| !valor.is_empty());
    Ok((estado, motivo))
}

fn validar_orden_del_vendedor(orden: &OrdenExterna, usuario_id: &str) -> Result<(), ApiError> {
    if orden
        .items
        .iter()
        .any(|item| item.vendedor_id.as_deref() == Some(usuario_id))
    {
        Ok(())
    } else {
        Err(ApiError::acceso_denegado(
            "La orden no pertenece a tus ventas.",
        ))
    }
}

/// `PATCH /api/v2/orders/{id}/estado` (Tabla 21: JWT admin/logística).
pub async fn avanzar_estado_orden(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    usuario.exigir_roles(&ROLES_ORDEN, &["logistica.ordenes.actualizar"])?;
    let (estado, motivo) = validar_avanzar_estado(&cuerpo)?;
    // Chequeo del controlador original: el pipe ya validó el enum, así que en
    // HTTP es inalcanzable; se conserva por paridad estructural.
    validar_estado_orden(&estado)?;

    if usuario.rol == "vendedor" {
        let orden = state
            .envios
            .consultar_orden(&id)
            .await?
            .ok_or_else(|| ApiError::no_encontrado("Orden", &id))?;
        validar_orden_del_vendedor(&orden, &usuario.user_id)?;
    }

    if usuario.rol == "empresario" || usuario.rol_empresa_id.is_some() {
        let tenant = usuario.tenant()?.to_string();
        let orden = state
            .envios
            .avanzar_estado_orden(
                &id,
                &estado,
                motivo.as_deref(),
                Some(&tenant),
                Some(&usuario.user_id),
            )
            .await?;
        return Ok(Json(serde_json::to_value(orden).unwrap_or(Value::Null)));
    }

    let orden = state
        .envios
        .avanzar_estado_orden(
            &id,
            &estado,
            motivo.as_deref(),
            None,
            Some(&usuario.user_id),
        )
        .await?;
    Ok(Json(serde_json::to_value(orden).unwrap_or(Value::Null)))
}

/// `GET /api/v2/admin/envios`: guías de despacho (JWT admin).
pub async fn listar_admin(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    usuario.exigir_roles(&ROLES_ADMIN, &[])?;
    state.exigir_capacidades(&usuario, CAP_FULFILLMENT).await?;
    let filtro = parsear_filtro(&params, true)?;
    let filas = state.envios.listar(&filtro).await?;
    Ok(Json(serde_json::to_value(filas).unwrap_or(Value::Null)))
}

/// `GET /api/v2/empresarios/me/envios`: envíos de la empresa activa.
pub async fn listar_empresa(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    usuario.exigir_roles(&ROLES_EMPRESA, &["logistica.envios.leer"])?;
    state.exigir_capacidades(&usuario, CAP_FULFILLMENT).await?;
    let tenant = usuario.tenant()?.to_string();
    let filtro = parsear_filtro(&params, true)?;
    let filas = state.envios.de_empresa(&tenant, &filtro).await?;
    Ok(Json(serde_json::to_value(filas).unwrap_or(Value::Null)))
}

/// `GET /api/v2/logistica/reportes`: resumen agregado de envíos.
pub async fn reportes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    let es_admin = ROLES_ADMIN.contains(&usuario.rol.as_str());
    if !es_admin {
        usuario.exigir_roles(&ROLES_EMPRESA, &["logistica.envios.leer"])?;
        state.exigir_capacidades(&usuario, CAP_FULFILLMENT).await?;
    }
    let empresa = if es_admin {
        match params
            .get("empresa_id")
            .map(|texto| texto.trim())
            .filter(|texto| !texto.is_empty())
        {
            None => None,
            Some(valor) => {
                if uuid::Uuid::parse_str(valor).is_err() {
                    return Err(ApiError::validacion(Value::Array(vec![error_campo(
                        "empresa_id",
                        &["isUuid"],
                    )])));
                }
                Some(valor.to_string())
            }
        }
    } else {
        Some(usuario.tenant()?.to_string())
    };
    let resumen = state.envios.resumen(empresa.as_deref()).await?;
    Ok(Json(serde_json::to_value(resumen).unwrap_or(Value::Null)))
}

/// `POST /api/v2/empresarios/me/envios/{id}/asignacion`: elige la flota de un
/// envío híbrido.
pub async fn asignar(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    usuario.exigir_roles(&ROLES_EMPRESA, &["logistica.envios.asignar"])?;
    state.exigir_capacidades(&usuario, CAP_FULFILLMENT).await?;
    let tenant = usuario.tenant()?.to_string();
    let tipo = validar_asignar(&cuerpo)?;
    let envio = state
        .envios
        .asignar_proveedor(&id, &tenant, &tipo, Some(&usuario.user_id))
        .await?;
    Ok(Json(envio_json(&envio)))
}

/// `POST /api/v2/envios/{id}/prueba-entrega`: registra receptor y evidencia.
pub async fn registrar_pod(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    usuario.exigir_roles(&ROLES_FLOTA, &["logistica.envios.actualizar"])?;
    state.exigir_capacidades(&usuario, CAP_FULFILLMENT).await?;
    let tenant = usuario.tenant()?.to_string();
    let (receptor, foto, firma, notas) = validar_pod(&cuerpo)?;
    let envio = state
        .envios
        .registrar_pod(
            &id,
            &tenant,
            &receptor,
            foto.as_deref(),
            firma.as_deref(),
            notas.as_deref(),
        )
        .await?;
    Ok(Json(envio_json(&envio)))
}

/// `PATCH /api/v2/envios/{id}/estado`: avanza un envío de la flota activa.
pub async fn avanzar_envio(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Json<Value>, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(&headers)?;
    usuario.exigir_roles(&ROLES_FLOTA, &["logistica.envios.actualizar"])?;
    state.exigir_capacidades(&usuario, CAP_RUTAS).await?;
    let tenant = usuario.tenant()?.to_string();
    let (estado, motivo) = validar_avanzar_envio(&cuerpo)?;
    let envio = state
        .envios
        .avanzar_estado_envio(
            &id,
            &tenant,
            &estado,
            motivo.as_deref(),
            Some(&usuario.user_id),
        )
        .await?;
    Ok(Json(envio_json(&envio)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_validar_el_estado_objetivo_de_la_orden() {
        let (estado, motivo) =
            validar_avanzar_estado(&json!({"estado": "enviada", "motivo": "despacho"}))
                .expect("valido");
        assert_eq!(estado, "enviada");
        assert_eq!(motivo.as_deref(), Some("despacho"));

        let error = validar_avanzar_estado(&json!({"estado": "creada"})).expect_err("invalido");
        assert_eq!(error.codigo, "VALIDACION");
        assert_eq!(error.cuerpo()["detalles"][0]["restricciones"][0], "isIn");
    }

    #[test]
    fn debe_validar_motivo_y_estado_del_envio() {
        let error = validar_avanzar_envio(&json!({"estado": "entregada", "motivo": 3}))
            .expect_err("motivo");
        assert_eq!(error.cuerpo()["detalles"][0]["campo"], "motivo");
        assert!(validar_avanzar_envio(&json!({"estado": "entregada"})).is_ok());
    }

    #[test]
    fn debe_parsear_filtros_y_rechazar_valores_invalidos() {
        let mut params = HashMap::new();
        params.insert("estado".into(), "enviada".into());
        params.insert("limite".into(), "25".into());
        params.insert(
            "empresa_id".into(),
            "00000000-0000-4000-8000-000000000001".into(),
        );
        let filtro = parsear_filtro(&params, true).expect("filtro valido");
        assert_eq!(filtro.estado.as_deref(), Some("enviada"));
        assert_eq!(filtro.limite, 25);
        assert!(filtro.empresa_id.is_some());

        let mut invalidos = HashMap::new();
        invalidos.insert("estado".into(), "entregada_mal".into());
        invalidos.insert("limite".into(), "0".into());
        invalidos.insert("negocio_id".into(), "no-uuid".into());
        let error = parsear_filtro(&invalidos, true).expect_err("invalido");
        assert_eq!(error.codigo, "VALIDACION");
        assert_eq!(error.cuerpo()["detalles"].as_array().map(Vec::len), Some(3));
    }

    #[test]
    fn debe_validar_el_proveedor_asignado() {
        assert_eq!(
            validar_asignar(&json!({"proveedor_tipo": "empresa"})).expect("valido"),
            "empresa"
        );
        assert_eq!(
            validar_asignar(&json!({"proveedor_tipo": "otra"}))
                .expect_err("invalido")
                .codigo,
            "VALIDACION"
        );
    }

    #[test]
    fn debe_exponer_los_roles_de_cada_ruta() {
        assert!(ROLES_FLOTA.contains(&"operativo"));
        assert_eq!(ROLES_ADMIN, ["super_admin", "platform_admin"]);
        assert_eq!(ROLES_EMPRESA, ["empresario"]);
        assert!(ROLES_ORDEN.contains(&"vendedor"));
        assert!(crate::auth::ROLES_LOGISTICA.contains(&"supervisor"));
    }

    #[test]
    fn debe_exigir_que_la_orden_sea_del_vendedor() {
        use crate::clients::{OrdenExterna, OrdenItemExterna};

        let mut orden = OrdenExterna {
            id: "o-1".into(),
            comprador_id: "c-1".into(),
            parte_id: None,
            items: vec![OrdenItemExterna {
                empresa_id: "e-1".into(),
                negocio_id: None,
                sku: "SKU-1".into(),
                cantidad: 1,
                producto_nombre: "Producto".into(),
                precio_unitario_cents: 100,
                fulfillment: None,
                vendedor_id: Some("v-1".into()),
            }],
            total: "1.00".into(),
            total_cents: 100,
            estado: "pagada".into(),
        };
        assert!(validar_orden_del_vendedor(&orden, "v-1").is_ok());
        assert_eq!(
            validar_orden_del_vendedor(&orden, "v-2")
                .expect_err("orden ajena")
                .codigo,
            "ACCESO_DENEGADO"
        );
        orden.items[0].vendedor_id = None;
        assert!(validar_orden_del_vendedor(&orden, "v-1").is_err());
    }
}
