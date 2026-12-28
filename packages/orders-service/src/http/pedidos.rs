//! Rutas públicas de pedidos y cotizaciones.

use super::validacion::{campo, objeto, validar, Regla, ReglaCampo};
use super::{created, ok, query, query_numero, Cuerpo};
use crate::auth::UsuarioContexto;
use crate::checkout::{ComandoCrear, LineaEntrada};
use crate::errors::ApiError;
use crate::state::AppState;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use uuid::Uuid;

const CREAR_ORDEN: &[ReglaCampo] = &[
    campo("cliente_parte_id", false, &[Regla::Uuid]),
    campo(
        "tipo_orden",
        true,
        &[Regla::En(&crate::order_state::TIPOS_ORDEN)],
    ),
    campo("items", false, &[Regla::Arreglo]),
    campo("usar_carrito", false, &[Regla::Booleano]),
    campo("metodo_pago", false, &[Regla::Texto]),
    campo("moneda_pago", false, &[Regla::Patron(r"^[A-Za-z]{3}$")]),
    campo(
        "lista_precio_codigo",
        false,
        &[Regla::Patron(r"^[a-z][a-z0-9_-]{1,39}$")],
    ),
    campo(
        "segmento_codigo",
        false,
        &[Regla::Patron(r"^[a-z][a-z0-9_-]{0,39}$")],
    ),
];

const RECHAZAR_COTIZACION: &[ReglaCampo] = &[campo(
    "motivo",
    false,
    &[Regla::Texto, Regla::LongitudMax(500)],
)];

#[derive(Debug, Deserialize)]
struct ItemVentaEmpresa {
    item_id: String,
    #[serde(default)]
    cantidad: i64,
}

#[derive(Debug, Deserialize)]
struct VentaEmpresaRequest {
    #[serde(default)]
    cliente_parte_id: Option<String>,
    #[serde(default)]
    metodo_pago: Option<String>,
    #[serde(default)]
    moneda_pago: Option<String>,
    #[serde(default)]
    descuento_porcentaje: Option<i64>,
    #[serde(default)]
    notas: Option<String>,
    #[serde(default)]
    fecha: Option<String>,
    #[serde(default)]
    items: Vec<ItemVentaEmpresa>,
}

pub fn rutas() -> Router<AppState> {
    Router::new()
        .route("/api/v2/orders", post(crear).get(mis_ordenes))
        .route("/api/v2/orders/cotizaciones", post(crear_cotizacion))
        .route("/api/v2/orders/vendedor", post(crear_venta_vendedor))
        .route("/api/v2/orders/admin/todas", get(todas))
        .route("/api/v2/orders/vendedor/mis-ventas", get(mis_ventas))
        .route("/api/v2/orders/tienda/{tienda_id}", get(por_tienda))
        .route("/api/v2/orders/empresa/resumen", get(resumen_por_negocio))
        .route(
            "/api/v2/orders/empresa",
            get(por_empresa).post(crear_venta_empresa),
        )
        .route("/api/v2/orders/{id}", get(detalle))
        .route("/api/v2/orders/{id}/timeline", get(timeline))
        .route(
            "/api/v2/orders/{id}/cotizacion/enviar",
            post(enviar_cotizacion),
        )
        .route(
            "/api/v2/orders/{id}/cotizacion/aceptar",
            post(aceptar_cotizacion),
        )
        .route(
            "/api/v2/orders/{id}/cotizacion/rechazar",
            post(rechazar_cotizacion),
        )
}

async fn crear(
    State(state): State<AppState>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(&headers, &["comprador"], &[])?;
    validar(CREAR_ORDEN, &cuerpo)?;
    let mut comando: ComandoCrear = serde_json::from_value(cuerpo.clone())
        .map_err(|_| ApiError::validacion(json!([{"campo": "items", "restricciones": []}])))?;
    if let Some(items) = comando.items.as_ref() {
        if !items_validas(items) {
            return Err(ApiError::validacion(
                json!([{"campo": "items", "restricciones": []}]),
            ));
        }
    }
    // `usar_carrito` puede venir ausente: se normaliza a false.
    comando.usar_carrito = cuerpo
        .get("usar_carrito")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    comando.descuento_porcentaje = None;
    let orden = state
        .checkout()?
        .ejecutar(&comando, &usuario.user_id)
        .await?;
    created(orden)
}

async fn crear_cotizacion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(&headers, &["empresario", "vendedor"], &["ordenes.leer"])?;
    let mut comando = comando_cotizacion(cuerpo)?;
    super::exigir_capacidades(&state, &usuario, &["cotizaciones"]).await?;
    restringir_a_actor(&mut comando, &usuario)?;
    let orden = state
        .checkout()?
        .ejecutar(&comando, &usuario.user_id)
        .await?;
    created(orden)
}

async fn crear_venta_vendedor(
    State(state): State<AppState>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(&headers, &["empresario", "vendedor"], &["ordenes.leer"])?;
    let mut comando = comando_venta_vendedor(cuerpo)?;
    restringir_a_actor(&mut comando, &usuario)?;
    let orden = state
        .checkout()?
        .ejecutar(&comando, &usuario.user_id)
        .await?;
    created(orden)
}

/// Venta directa de empresa: recibe productos del catálogo y resuelve la
/// oferta activa de la empresa para cada uno (ADR-53, R-PS-04).
async fn crear_venta_empresa(
    State(state): State<AppState>,
    headers: HeaderMap,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(&headers, &["empresario"], &["ordenes.leer"])?;
    let dto: VentaEmpresaRequest = serde_json::from_value(cuerpo)
        .map_err(|_| ApiError::validacion(json!([{"campo": "items", "restricciones": []}])))?;
    if dto.items.is_empty() || dto.items.len() > 100 {
        return Err(ApiError::validacion(json!([
            {"campo": "items", "restricciones": ["arrayMinSize:1", "arrayMaxSize:100"]}
        ])));
    }
    if let Some(descuento) = dto.descuento_porcentaje {
        if !(0..=100).contains(&descuento) {
            return Err(ApiError::validacion(json!([
                {"campo": "descuento_porcentaje", "restricciones": ["min:0", "max:100"]}
            ])));
        }
    }
    if let Some(moneda) = dto.moneda_pago.as_deref() {
        let valida = moneda.len() == 3
            && moneda
                .chars()
                .all(|caracter| caracter.is_ascii_alphabetic());
        if !valida {
            return Err(ApiError::validacion(json!([
                {"campo": "moneda_pago", "restricciones": ["matches"]}
            ])));
        }
    }
    if let Some(parte) = dto.cliente_parte_id.as_deref() {
        if Uuid::parse_str(parte.trim()).is_err() {
            return Err(ApiError::validacion(json!([
                {"campo": "cliente_parte_id", "restricciones": ["isUuid"]}
            ])));
        }
    }
    let notas = dto
        .notas
        .as_deref()
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .map(str::to_string);
    if let Some(notas) = notas.as_deref() {
        if notas.chars().count() > 1000 {
            return Err(ApiError::validacion(json!([
                {"campo": "notas", "restricciones": ["maxLength:1000"]}
            ])));
        }
    }
    let fecha_venta = match dto
        .fecha
        .as_deref()
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
    {
        Some(valor) => {
            let fecha = chrono::NaiveDate::parse_from_str(valor, "%Y-%m-%d").map_err(|_| {
                ApiError::validacion(json!([
                    {"campo": "fecha", "restricciones": ["isDate"]}
                ]))
            })?;
            Some(fecha.format("%Y-%m-%d").to_string())
        }
        None => None,
    };

    let empresa = usuario.tenant()?.to_string();
    let checkout = state.checkout()?;
    let mut lineas = Vec::with_capacity(dto.items.len());
    for item in &dto.items {
        let item_id = item.item_id.trim();
        if item_id.is_empty() || item.cantidad < 1 {
            return Err(ApiError::validacion(json!([
                {"campo": "items", "restricciones": ["item_id requerido", "cantidad >= 1"]}
            ])));
        }
        let oferta = match checkout
            .clientes
            .oferta_activa_de_empresa(&empresa, item_id)
            .await
        {
            Some(oferta) => oferta,
            None => checkout
                .clientes
                .asegurar_oferta_empresa(&empresa, item_id)
                .await
                .ok_or_else(|| ApiError::no_encontrado("Oferta activa", item_id))?,
        };
        lineas.push(LineaEntrada {
            oferta_id: oferta.id,
            cantidad: item.cantidad,
            fulfillment: None,
            fulfillment_config: None,
            ubicacion_id: None,
            impuesto_codigo: None,
        });
    }

    let mut comando = ComandoCrear {
        cliente_parte_id: dto.cliente_parte_id,
        tipo_orden: "compra".to_string(),
        items: Some(lineas),
        metodo_pago: dto.metodo_pago,
        moneda_pago: dto.moneda_pago,
        descuento_porcentaje: dto.descuento_porcentaje,
        notas,
        fecha_venta,
        ..Default::default()
    };
    comando.empresa_esperada = Some(empresa);
    comando.comprador_id = comando.cliente_parte_id.clone();
    let orden = checkout.ejecutar(&comando, &usuario.user_id).await?;
    created(orden)
}

/// El tipo lo decide la ruta, no el cliente; `cliente_parte_id` identifica al
/// comprador de la cotización.
fn comando_cotizacion(mut cuerpo: Value) -> Result<ComandoCrear, ApiError> {
    if let Some(objeto) = cuerpo.as_object_mut() {
        objeto.insert("tipo_orden".into(), json!("cotizacion"));
    }
    if cuerpo
        .get("cliente_parte_id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .is_empty()
    {
        return Err(ApiError::validacion(json!([
            {"campo": "cliente_parte_id", "restricciones": ["isUuid"]}
        ])));
    }
    parsear_comando(cuerpo)
}

/// La venta de vendedor siempre es una compra; el cliente no puede convertirla
/// en cotización por esta ruta.
fn comando_venta_vendedor(mut cuerpo: Value) -> Result<ComandoCrear, ApiError> {
    if let Some(objeto) = cuerpo.as_object_mut() {
        objeto.insert("tipo_orden".into(), json!("compra"));
    }
    parsear_comando(cuerpo)
}

fn parsear_comando(cuerpo: Value) -> Result<ComandoCrear, ApiError> {
    validar(CREAR_ORDEN, &cuerpo)?;
    let mut comando: ComandoCrear = serde_json::from_value(cuerpo)
        .map_err(|_| ApiError::validacion(json!([{"campo": "items", "restricciones": []}])))?;
    if let Some(items) = comando.items.as_ref() {
        if !items_validas(items) {
            return Err(ApiError::validacion(json!([
                {"campo": "items", "restricciones": []}
            ])));
        }
    }
    comando.usar_carrito = false;
    comando.descuento_porcentaje = None;
    Ok(comando)
}

fn restringir_a_actor(
    comando: &mut ComandoCrear,
    usuario: &UsuarioContexto,
) -> Result<(), ApiError> {
    comando.empresa_esperada = Some(usuario.tenant()?.to_string());
    if usuario.rol == "vendedor" {
        comando.vendedor_esperado = Some(usuario.user_id.clone());
    }
    comando.tienda_esperada = usuario.tienda_id.clone();
    comando.comprador_id = comando.cliente_parte_id.clone();
    Ok(())
}

async fn enviar_cotizacion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(
        &headers,
        &["super_admin", "platform_admin", "empresario", "vendedor"],
        &["ordenes.leer"],
    )?;
    super::exigir_capacidades(&state, &usuario, &["cotizaciones"]).await?;
    let cotizacion = cotizacion_de(&state, &id).await?;
    let empresa = cotizacion.items.first().map(|i| i.empresa_id.as_str());
    let es_empresario = usuario.rol == "empresario"
        && empresa.is_some_and(|e| usuario.tenant_id.as_deref() == Some(e));
    if !usuario.es_admin_global()
        && cotizacion.vendedor_id.as_deref() != Some(usuario.user_id.as_str())
        && !es_empresario
    {
        return Err(ApiError::acceso_denegado(
            "Solo el vendedor o su empresa pueden enviar la cotizacion.",
        ));
    }
    if cotizacion.estado != "creada" {
        return Err(ApiError::dominio(
            "COTIZACION_ESTADO_INVALIDO",
            "Solo una cotizacion en borrador puede enviarse.",
        ));
    }
    let vista = state
        .checkout()?
        .transicionar(
            &id,
            "enviada",
            Some("cotizacion_enviada"),
            Some(&usuario.user_id),
            None,
        )
        .await?;
    ok(vista)
}

async fn aceptar_cotizacion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(&headers, &["comprador"], &[])?;
    let cotizacion = cotizacion_de(&state, &id).await?;
    if cotizacion.comprador_id != usuario.user_id {
        return Err(ApiError::acceso_denegado(
            "Solo el comprador de la cotizacion puede aceptarla.",
        ));
    }
    if cotizacion.estado != "enviada" {
        return Err(ApiError::dominio(
            "COTIZACION_ESTADO_INVALIDO",
            "Solo una cotizacion enviada puede aceptarse.",
        ));
    }
    let items: Vec<LineaEntrada> = cotizacion
        .items
        .iter()
        .map(|item| LineaEntrada {
            oferta_id: item.oferta_id.clone(),
            cantidad: item.cantidad,
            fulfillment: None,
            fulfillment_config: None,
            ubicacion_id: None,
            impuesto_codigo: None,
        })
        .collect();
    let comando = ComandoCrear {
        tipo_orden: "compra".to_string(),
        items: Some(items),
        ..Default::default()
    };
    let orden = state
        .checkout()?
        .ejecutar(&comando, &usuario.user_id)
        .await?;
    let aceptada = state
        .checkout()?
        .transicionar(
            &id,
            "aceptada",
            Some("cotizacion_aceptada"),
            Some(&usuario.user_id),
            None,
        )
        .await?;
    created(json!({ "cotizacion": aceptada, "orden": orden }))
}

async fn rechazar_cotizacion(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Cuerpo(cuerpo): Cuerpo,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(&headers, &["comprador"], &[])?;
    validar(RECHAZAR_COTIZACION, &cuerpo)?;
    let cotizacion = cotizacion_de(&state, &id).await?;
    if cotizacion.comprador_id != usuario.user_id {
        return Err(ApiError::acceso_denegado(
            "Solo el comprador de la cotizacion puede rechazarla.",
        ));
    }
    if cotizacion.estado != "enviada" {
        return Err(ApiError::dominio(
            "COTIZACION_ESTADO_INVALIDO",
            "Solo una cotizacion enviada puede rechazarse.",
        ));
    }
    let motivo = objeto(&cuerpo)
        .get("motivo")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .unwrap_or("cotizacion_rechazada")
        .to_string();
    let vista = state
        .checkout()?
        .transicionar(
            &id,
            "rechazada",
            Some(&motivo),
            Some(&usuario.user_id),
            None,
        )
        .await?;
    ok(vista)
}

async fn todas(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    super::autorizar(&headers, &["super_admin", "platform_admin"], &[])?;
    let ordenes = state
        .vistas()?
        .listar_todo(
            state.db()?,
            query(&params, "estado"),
            query_numero(&params, "limite"),
        )
        .await?;
    ok(ordenes)
}

async fn mis_ventas(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(&headers, &["vendedor"], &["ordenes.leer"])?;
    let ordenes = state
        .vistas()?
        .listar_de_vendedor(state.db()?, &usuario.user_id, query(&params, "estado"))
        .await?;
    let pedidos = state.pedidos()?;
    let recortadas = ordenes
        .into_iter()
        .map(|orden| pedidos.para_vendedor(orden, &usuario.user_id))
        .collect::<Result<Vec<_>, _>>()?;
    ok(recortadas)
}

async fn por_tienda(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(tienda_id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(
        &headers,
        &["super_admin", "empresario", "vendedor", "platform_admin"],
        &["ordenes.leer"],
    )?;
    if let Some(tienda_asignada) = usuario.tienda_id.as_deref() {
        if tienda_asignada != tienda_id {
            return Err(ApiError::acceso_denegado(
                "No tienes acceso a las ventas de esta tienda.",
            ));
        }
    }
    let personal_empresa = usuario.es_empresario_o_rol_configurable();
    let empresa_id = if personal_empresa {
        Some(usuario.tenant().map_err(|_| {
            ApiError::dominio("TENANT_REQUERIDO", "Se requiere una empresa activa.")
        })?)
    } else {
        None
    };
    let vendedor_id = if usuario.tienda_id.is_none()
        && (usuario.rol == "vendedor" || usuario.rol_empresa_id.is_some())
    {
        Some(usuario.user_id.as_str())
    } else {
        None
    };
    let ordenes = state
        .vistas()?
        .listar_de_tienda(
            state.db()?,
            &tienda_id,
            query(&params, "estado"),
            vendedor_id,
            empresa_id,
            usuario.negocio_id.as_deref(),
        )
        .await?;
    ok(proyectar(&state, ordenes, &usuario, empresa_id)?)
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
    let negocio = usuario
        .negocio_id
        .clone()
        .or_else(|| query(&params, "negocioId").map(ToString::to_string));
    let desde = fecha_resumen(query(&params, "desde"))?;
    let hasta = fecha_resumen(query(&params, "hasta"))?;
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

async fn por_empresa(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(
        &headers,
        &["super_admin", "empresario", "platform_admin"],
        &["ordenes.leer"],
    )?;
    let mut objetivo = query(&params, "empresaId").map(ToString::to_string);
    if usuario.es_empresario_o_rol_configurable() {
        objetivo = Some(
            usuario
                .tenant()
                .map_err(|_| {
                    ApiError::dominio("TENANT_REQUERIDO", "Se requiere una empresa activa.")
                })?
                .to_string(),
        );
    }
    let Some(objetivo) = objetivo else {
        return Err(ApiError::dominio(
            "EMPRESA_REQUERIDA",
            "Indique la empresa a consultar.",
        ));
    };
    let negocio_id = usuario
        .negocio_id
        .clone()
        .or_else(|| query(&params, "negocioId").map(ToString::to_string));
    let ordenes = state
        .vistas()?
        .listar_de_empresa(
            state.db()?,
            &objetivo,
            query(&params, "estado"),
            query(&params, "tiendaId"),
            negocio_id.as_deref(),
            query_numero(&params, "limite"),
        )
        .await?;
    ok(proyectar(&state, ordenes, &usuario, Some(&objetivo))?)
}

async fn mis_ordenes(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(params): Query<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(&headers, &["comprador"], &[])?;
    let ordenes = state
        .vistas()?
        .listar_de_cliente(state.db()?, &usuario.user_id, query(&params, "estado"))
        .await?;
    ok(ordenes)
}

async fn detalle(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(
        &headers,
        &[
            "super_admin",
            "empresario",
            "comprador",
            "vendedor",
            "platform_admin",
        ],
        &["ordenes.leer"],
    )?;
    let orden = state
        .vistas()?
        .encontrar(state.db()?, &id)
        .await?
        .ok_or_else(|| ApiError::no_encontrado("Orden", &id))?;
    ok(state.pedidos()?.detalle_para(orden, &usuario)?)
}

async fn timeline(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let usuario = super::autorizar(
        &headers,
        &[
            "super_admin",
            "empresario",
            "comprador",
            "vendedor",
            "platform_admin",
        ],
        &["ordenes.leer"],
    )?;
    let orden = state
        .vistas()?
        .encontrar(state.db()?, &id)
        .await?
        .ok_or_else(|| ApiError::no_encontrado("Orden", &id))?;
    let visible = state.pedidos()?.detalle_para(orden, &usuario)?;
    let eventos = state
        .vistas()?
        .obtener_timeline(state.db()?, &visible.id)
        .await?;
    ok(state.pedidos()?.timeline_visible(eventos, &visible.items))
}

fn proyectar(
    state: &AppState,
    ordenes: Vec<crate::views::OrderView>,
    usuario: &UsuarioContexto,
    empresa_id: Option<&str>,
) -> Result<Vec<crate::views::OrderView>, ApiError> {
    if usuario.es_empresario_o_rol_configurable() {
        if let Some(empresa) = empresa_id {
            let pedidos = state.pedidos()?;
            return ordenes
                .into_iter()
                .map(|orden| pedidos.para_empresa(orden, empresa, usuario.negocio_id.as_deref()))
                .collect();
        }
    }
    if (usuario.rol == "vendedor" || usuario.rol_empresa_id.is_some())
        && !usuario.user_id.is_empty()
    {
        let pedidos = state.pedidos()?;
        return ordenes
            .into_iter()
            .map(|orden| pedidos.para_vendedor(orden, &usuario.user_id))
            .collect();
    }
    Ok(ordenes)
}

async fn cotizacion_de(state: &AppState, id: &str) -> Result<crate::views::OrderView, ApiError> {
    let cotizacion = state
        .vistas()?
        .encontrar(state.db()?, id)
        .await?
        .ok_or_else(|| ApiError::no_encontrado("Cotizacion", id))?;
    if cotizacion.tipo_orden != "cotizacion" {
        return Err(ApiError::no_encontrado("Cotizacion", id));
    }
    Ok(cotizacion)
}

fn items_validas(items: &[LineaEntrada]) -> bool {
    items.iter().all(|item| {
        !item.oferta_id.trim().is_empty()
            && (1..=99).contains(&item.cantidad)
            && item
                .fulfillment
                .as_deref()
                .map(|valor| crate::order_state::FULFILLMENTS.contains(&valor))
                .unwrap_or(true)
            && item
                .fulfillment_config
                .as_ref()
                .map(|config| config.is_null() || config.is_object())
                .unwrap_or(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PARTE: &str = "11111111-1111-4111-8111-111111111111";
    const OFERTA: &str = "22222222-2222-4222-8222-222222222222";

    fn linea() -> Value {
        json!([{"oferta_id": OFERTA, "cantidad": 1, "fulfillment": "none"}])
    }

    #[test]
    fn la_cotizacion_fuerza_el_tipo_y_exige_la_parte() {
        let comando = comando_cotizacion(json!({
            "cliente_parte_id": PARTE,
            "tipo_orden": "compra",
            "items": linea(),
        }))
        .expect("cotizacion");
        assert_eq!(comando.tipo_orden, "cotizacion");
        assert_eq!(comando.cliente_parte_id.as_deref(), Some(PARTE));
        assert!(!comando.usar_carrito);

        let error = comando_cotizacion(json!({"items": linea()})).expect_err("sin parte");
        assert_eq!(error.codigo, "VALIDACION");
    }

    #[test]
    fn la_venta_de_vendedor_siempre_es_compra() {
        let comando = comando_venta_vendedor(json!({
            "tipo_orden": "cotizacion",
            "items": linea(),
        }))
        .expect("venta");
        assert_eq!(comando.tipo_orden, "compra");
        assert!(!comando.usar_carrito);
    }

    #[test]
    fn restringe_la_venta_al_tenant_y_al_vendedor() {
        let mut comando = comando_venta_vendedor(json!({
            "cliente_parte_id": PARTE,
            "items": linea(),
        }))
        .expect("venta");
        let vendedor = UsuarioContexto {
            user_id: "v-1".to_string(),
            rol: "vendedor".to_string(),
            tenant_id: Some("e-1".to_string()),
            ..Default::default()
        };
        restringir_a_actor(&mut comando, &vendedor).expect("restriccion");
        assert_eq!(comando.empresa_esperada.as_deref(), Some("e-1"));
        assert_eq!(comando.vendedor_esperado.as_deref(), Some("v-1"));
        assert_eq!(comando.comprador_id.as_deref(), Some(PARTE));

        let empresario = UsuarioContexto {
            user_id: "e-1-user".to_string(),
            rol: "empresario".to_string(),
            tenant_id: Some("e-1".to_string()),
            ..Default::default()
        };
        let mut comando = comando_venta_vendedor(json!({"items": linea()})).expect("venta");
        restringir_a_actor(&mut comando, &empresario).expect("restriccion");
        assert_eq!(comando.empresa_esperada.as_deref(), Some("e-1"));
        assert!(comando.vendedor_esperado.is_none());

        let cajero = UsuarioContexto {
            user_id: "c-1".to_string(),
            rol: "operativo".to_string(),
            tenant_id: Some("e-1".to_string()),
            tienda_id: Some("t-1".to_string()),
            permisos: vec!["ordenes.leer".to_string()],
            ..Default::default()
        };
        let mut comando = comando_venta_vendedor(json!({"items": linea()})).expect("venta");
        restringir_a_actor(&mut comando, &cajero).expect("restriccion");
        assert_eq!(comando.empresa_esperada.as_deref(), Some("e-1"));
        assert_eq!(comando.tienda_esperada.as_deref(), Some("t-1"));
    }
}
