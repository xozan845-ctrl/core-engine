//! Proxy HTTP hacia los microservicios y tabla de destinos (Tabla 21).

use crate::auth::aplicar_auth;
use crate::circuit_breaker::Permiso;
use crate::config::Config;
use crate::errors::ApiError;
use crate::logs;
use crate::policy::encontrar_politica;
use crate::rate_limit::{es_media_publica, ip_cliente, respuesta_excedida, Cubo, ResultadoLimite};
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use regex::Regex;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::Duration;
use uuid::Uuid;

/// Espera antes del único reintento permitido. El fallo típico
/// (`connection refused`/reset) no mejora con más espera y un backoff largo
/// solo alarga la respuesta al cliente.
const RETRY_BACKOFF: Duration = Duration::from_millis(25);

fn cuerpo_excede(longitud: usize, maximo: usize) -> bool {
    longitud > maximo
}

/// Rechaza rutas con intentos de normalización/escape antes de evaluar
/// política, autenticación o destino. No decodifica percent-encoding legítimo:
/// solo bloquea separadores codificados y segmentos `.`/`..` (incluidos
/// `%2e`/`%2e%2e` normalizados sin distinguir mayúsculas).
pub fn ruta_valida(ruta: &str) -> bool {
    if ruta.contains("//") || ruta.contains('\\') {
        return false;
    }
    let minuscula = ruta.to_ascii_lowercase();
    if minuscula.contains("%2f") || minuscula.contains("%5c") {
        return false;
    }
    let con_puntos = minuscula.replace("%2e", ".");
    !con_puntos
        .split('/')
        .any(|segmento| segmento == "." || segmento == "..")
}

/// Garantiza que un valor de identidad pueda viajar como cabecera HTTP ASCII.
/// Los valores ya válidos se conservan; los que contienen caracteres no ASCII
/// o de control se codifican en percent-encoding en vez de omitirse.
fn codificar_valor_cabecera(valor: &str) -> String {
    if valor.bytes().all(|byte| (0x20..=0x7E).contains(&byte)) {
        return valor.to_string();
    }
    let mut salida = String::new();
    for byte in valor.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            salida.push(byte as char);
        } else {
            let _ = write!(&mut salida, "%{byte:02X}");
        }
    }
    salida
}

fn es_hexadecimal(valor: &str) -> bool {
    !valor.is_empty() && valor.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Valida el formato W3C `version-trace_id-parent_id-flags` (versión 00).
fn traceparent_valido(valor: &str) -> bool {
    let partes: Vec<&str> = valor.split('-').collect();
    if partes.len() != 4 {
        return false;
    }
    partes[0].len() == 2
        && es_hexadecimal(partes[0])
        && partes[0].eq_ignore_ascii_case("00")
        && partes[1].len() == 32
        && es_hexadecimal(partes[1])
        && !partes[1].bytes().all(|byte| byte == b'0')
        && partes[2].len() == 16
        && es_hexadecimal(partes[2])
        && !partes[2].bytes().all(|byte| byte == b'0')
        && partes[3].len() == 2
        && es_hexadecimal(partes[3])
}

/// Propaga un `traceparent` válido o genera uno W3C nuevo.
pub fn traceparent_de(headers: &HeaderMap) -> String {
    if let Some(valor) = headers
        .get("traceparent")
        .and_then(|valor| valor.to_str().ok())
        .map(str::trim)
    {
        if traceparent_valido(valor) {
            return valor.to_ascii_lowercase();
        }
    }
    let traza = Uuid::new_v4().simple().to_string();
    let padre = Uuid::new_v4().simple().to_string();
    format!("00-{traza}-{}-01", &padre[..16])
}

fn tracestate_valido(valor: &str) -> bool {
    if valor.is_empty() || valor.len() > 512 {
        return false;
    }
    if !valor.bytes().all(|byte| (0x20..=0x7E).contains(&byte)) {
        return false;
    }
    valor.split(',').all(|entrada| {
        let entrada = entrada.trim();
        match entrada.split_once('=') {
            Some((clave, valor)) => !clave.trim().is_empty() && !valor.trim().is_empty(),
            None => false,
        }
    })
}

/// Propaga `tracestate` solo si es un valor ASCII imprimible y bien formado.
pub fn tracestate_de(headers: &HeaderMap) -> Option<String> {
    let valor = headers.get("tracestate")?.to_str().ok()?.trim();
    tracestate_valido(valor).then(|| valor.to_string())
}

fn metodo_idempotente(metodo: &Method) -> bool {
    matches!(
        metodo.as_str(),
        "GET" | "HEAD" | "OPTIONS" | "PUT" | "DELETE"
    )
}

fn error_reintentable(error: &reqwest::Error) -> bool {
    // Un timeout no se reintenta: el upstream pudo haber procesado la
    // petición y el gateway no debe amplificar la carga. Los errores de
    // conexión/request sí implican que no hubo respuesta.
    !error.is_timeout() && (error.is_connect() || error.is_request())
}

async fn enviar_intento(
    state: &AppState,
    metodo: &Method,
    url: &str,
    headers: &HeaderMap,
    cuerpo: &[u8],
    timeout: Duration,
) -> Result<reqwest::Response, reqwest::Error> {
    let peticion = state
        .http
        .request(
            reqwest::Method::from_bytes(metodo.as_str().as_bytes()).unwrap_or(reqwest::Method::GET),
            url,
        )
        .headers(headers.clone())
        .timeout(timeout);
    let peticion = if cuerpo.is_empty() {
        peticion
    } else {
        peticion.body(cuerpo.to_vec())
    };
    peticion.send().await
}

pub struct Destino {
    pub nombre: &'static str,
    pub url: String,
    pub patrones: Vec<(Regex, Vec<&'static str>)>,
}

fn patron(patron: &str, metodos: &[&'static str]) -> (Regex, Vec<&'static str>) {
    (
        Regex::new(patron).expect("regex de destino"),
        metodos.to_vec(),
    )
}

pub fn destinos(config: &Config) -> Vec<Destino> {
    vec![
        Destino {
            nombre: "orders",
            url: config.orders_url.clone(),
            patrones: vec![patron(
                r"^/api/v2/empresas/[^/]+/configuracion-pagos$",
                &["*"],
            )],
        },
        Destino {
            nombre: "identity",
            url: config.identity_url.clone(),
            patrones: vec![
                patron(r"^/api/v2/auth/", &["*"]),
                patron(r"^/api/v2/usuarios(/|$)", &["*"]),
                patron(r"^/api/v2/empresas(/|$)", &["*"]),
                patron(r"^/api/v2/logistics/companies$", &["POST"]),
                patron(r"^/api/v2/incorporaciones(/|$)", &["*"]),
                patron(r"^/api/v2/packs(/|$)", &["GET", "POST", "PUT"]),
                patron(r"^/api/v2/configuracion(/|$)", &["*"]),
                patron(r"^/api/v2/onboarding(/|$)", &["*"]),
                patron(r"^/api/v2/plataforma(/|$)", &["*"]),
                patron(r"^/api/v2/admin/plataforma(/|$)", &["*"]),
                patron(r"^/api/v2/api-keys(/|$)", &["*"]),
                patron(r"^/api/v2/exportaciones(/|$)", &["*"]),
                patron(r"^/api/v2/negocios(/|$)", &["*"]),
                patron(r"^/api/v2/regiones-tributarias$", &["GET"]),
                patron(r"^/api/v2/admin/auditoria(/|$)", &["*"]),
            ],
        },
        Destino {
            nombre: "storage",
            url: config.storage_url.clone(),
            patrones: vec![
                patron(r"^/api/v2/storage(/|$)", &["*"]),
                patron(r"^/api/v2/admin/storage(/|$)", &["*"]),
            ],
        },
        Destino {
            nombre: "inventory",
            url: config.inventory_url.clone(),
            patrones: vec![
                patron(r"^/api/v2/admin/inventario(/|$)", &["*"]),
                patron(r"^/api/v2/admin/ubicaciones(/|$)", &["*"]),
                patron(r"^/api/v2/catalog/inventario(/|$)", &["*"]),
                patron(r"^/api/v2/catalog/configuracion-inventario$", &["*"]),
            ],
        },
        Destino {
            nombre: "pricing",
            url: config.pricing_url.clone(),
            patrones: vec![
                patron(r"^/api/v2/catalog/listas-precio(/|$)", &["*"]),
                patron(
                    r"^/api/v2/catalog/items/[^/]+/(precio|escalas|tarifas|cotizacion)(/|$)",
                    &["*"],
                ),
                patron(r"^/api/v2/catalog/promociones(/|$)", &["*"]),
                patron(r"^/api/v2/catalog/cupones(/|$)", &["*"]),
            ],
        },
        Destino {
            nombre: "item",
            url: config.item_url.clone(),
            patrones: vec![patron(r"^/api/v2/catalog/", &["*"])],
        },
        Destino {
            nombre: "stores",
            url: config.stores_url.clone(),
            patrones: vec![
                patron(
                    r"^/api/v2/vendedores/(productos|tienda|me/(ofertas|tienda))",
                    &["*"],
                ),
                patron(r"^/api/v2/empresarios/me/tiendas$", &["GET"]),
                patron(r"^/api/v2/tiendas/", &["*"]),
                patron(r"^/api/v2/tienda(/|$)", &["*"]),
                patron(r"^/api/v2/comprador(/|$)", &["*"]),
                patron(r"^/api/v2/admin/resenas(/|$)", &["*"]),
            ],
        },
        Destino {
            nombre: "logistics",
            url: config.logistics_url.clone(),
            patrones: vec![
                patron(r"^/api/v2/orders/[^/]+/estado", &["PATCH", "POST"]),
                patron(r"^/api/v2/admin/envios", &["*"]),
                patron(r"^/api/v2/empresarios/me/envios", &["*"]),
                patron(r"^/api/v2/logistica/reportes", &["GET"]),
                patron(r"^/api/v2/logistica/configuracion", &["GET", "PATCH"]),
                patron(
                    r"^/api/v2/logistica/zonas",
                    &["GET", "POST", "PATCH", "DELETE"],
                ),
                patron(r"^/api/v2/envios/[^/]+/estado$", &["PATCH"]),
                patron(r"^/api/v2/envios/[^/]+/prueba-entrega$", &["POST"]),
            ],
        },
        Destino {
            nombre: "orders",
            url: config.orders_url.clone(),
            patrones: vec![
                patron(r"^/api/v2/orders(/|$)", &["*"]),
                patron(r"^/api/v2/carrito(/|$)", &["*"]),
                patron(r"^/api/v2/pagos/webhook$", &["POST"]),
                patron(r"^/api/v2/pagos/(tilopay|pagadito)/webhook$", &["POST"]),
                patron(r"^/api/v2/contratos(/|$)", &["*"]),
                patron(r"^/api/v2/suscripciones(/|$)", &["*"]),
                patron(r"^/api/v2/mesas(/|$)", &["*"]),
                patron(r"^/api/v2/comandas(/|$)", &["*"]),
                patron(r"^/api/v2/fidelizacion(/|$)", &["*"]),
                patron(r"^/api/v2/pedidos(/|$)", &["*"]),
                patron(r"^/api/v2/entregas-digitales(/|$)", &["*"]),
                patron(
                    r"^/api/v2/admin/(pagos|metodos-pago|tipos-orden|fulfillments|devoluciones|proveedores-pago)(/|$)",
                    &["*"],
                ),
            ],
        },
        Destino {
            nombre: "commissions",
            url: config.commissions_url.clone(),
            patrones: vec![
                patron(r"^/api/v2/vendedores/me/(ventas|liquidaciones)", &["*"]),
                patron(r"^/api/v2/vendedores/me/dispersion$", &["GET"]),
                patron(r"^/api/v2/empresarios/me/(liquidaciones|ventas)", &["*"]),
                patron(r"^/api/v2/empresarios/me/dispersion$", &["GET"]),
                patron(r"^/api/v2/admin/reportes", &["*"]),
                patron(r"^/api/v2/admin/liquidaciones", &["*"]),
                patron(r"^/api/v2/admin/dispersion", &["*"]),
                patron(r"^/api/v2/empresarios/me/reportes/negocios$", &["*"]),
            ],
        },
        Destino {
            nombre: "finance",
            url: config.finance_url.clone(),
            patrones: vec![
                patron(r"^/api/v2/finanzas(/|$)", &["*"]),
                patron(r"^/api/v2/comercio(/|$)", &["*"]),
                patron(r"^/api/v2/vendedores/me/fiscal", &["*"]),
                patron(r"^/api/v2/admin/tipos-cambio(/|$)", &["*"]),
            ],
        },
        Destino {
            nombre: "field",
            url: config.field_url.clone(),
            patrones: vec![patron(r"^/api/v2/field/", &["*"])],
        },
        Destino {
            nombre: "intelligence",
            url: config.intelligence_url.clone(),
            patrones: vec![patron(r"^/api/v2/inteligencia(/|$)", &["*"])],
        },
        Destino {
            nombre: "notifications",
            url: config.notifications_url.clone(),
            patrones: vec![patron(r"^/api/v2/(admin/)?notifications(/|$)", &["*"])],
        },
        Destino {
            nombre: "analytics",
            url: config.analytics_url.clone(),
            patrones: vec![patron(r"^/api/v2/analytics(/|$)", &["*"])],
        },
    ]
}

pub fn encontrar_destino<'a>(
    destinos: &'a [Destino],
    ruta: &str,
    metodo: &str,
) -> Option<&'a Destino> {
    destinos.iter().find(|destino| {
        destino.patrones.iter().any(|(patron, metodos)| {
            patron.is_match(ruta)
                && (metodos
                    .iter()
                    .any(|m| *m == "*" || m.eq_ignore_ascii_case(metodo)))
        })
    })
}

/// Construye el `HeaderMap` limpio que viaja al microservicio. No copia
/// cabeceras del cliente salvo la clave de idempotencia y `Range` en media.
fn construir_cabeceras(
    request_id: &str,
    es_media: bool,
    auth: &HashMap<String, String>,
    rango: Option<&str>,
    idempotency_key: Option<&str>,
    user_agent: Option<&str>,
    ip_cliente: Option<&str>,
) -> Result<HeaderMap, ApiError> {
    let mut headers = HeaderMap::new();
    if let Ok(valor) = HeaderValue::from_str(request_id) {
        headers.insert("x-request-id", valor);
    }
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(if es_media {
            "application/octet-stream"
        } else {
            "application/json"
        }),
    );
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static(if es_media {
            "image/*,video/*,*/*"
        } else {
            "application/json"
        }),
    );
    for (clave, valor) in auth {
        let nombre = HeaderName::from_bytes(clave.as_bytes()).map_err(|_| ApiError::interno())?;
        let valor_codificado = codificar_valor_cabecera(valor);
        let valor = HeaderValue::from_str(&valor_codificado).map_err(|_| ApiError::interno())?;
        headers.insert(nombre, valor);
    }
    if es_media {
        if let Some(rango) = rango {
            if let Ok(valor) = HeaderValue::from_str(rango) {
                headers.insert(header::RANGE, valor);
            }
        }
    }
    if let Some(clave) = idempotency_key {
        if let Ok(valor) = HeaderValue::from_str(clave) {
            headers.insert("idempotency-key", valor);
        }
    }
    if let Some(agent) = user_agent {
        if let Ok(valor) = HeaderValue::from_str(agent) {
            headers.insert(header::USER_AGENT, valor);
        }
    }
    if let Some(ip) = ip_cliente {
        if let Ok(valor) = HeaderValue::from_str(ip) {
            headers.insert("x-client-ip", valor);
        }
    }
    Ok(headers)
}

pub async fn reenviar(State(state): State<AppState>, request: Request) -> Response {
    let metodo = request.method().clone();
    let ruta = request.uri().path().to_string();
    if !ruta_valida(&ruta) {
        logs::warn(
            &state.config.servicio,
            crate::campos! {
                "msg": "ruta invalida rechazada",
                "evento": "RUTA_INVALIDA",
                "metodo": metodo.as_str(),
            },
        );
        return ApiError::nueva(
            "RUTA_INVALIDA",
            "La ruta contiene una secuencia no permitida.",
            StatusCode::BAD_REQUEST,
        )
        .into_response();
    }
    let request_id = request
        .headers()
        .get("x-request-id")
        .and_then(|valor| valor.to_str().ok())
        .map(str::to_string)
        .unwrap_or_else(|| format!("gw-{}", Uuid::new_v4()));
    let traceparent = traceparent_de(request.headers());
    let tracestate = tracestate_de(request.headers());
    let rango = request
        .headers()
        .get(header::RANGE)
        .and_then(|valor| valor.to_str().ok())
        .map(str::to_string);
    let idempotency_key = request
        .headers()
        .get("idempotency-key")
        .and_then(|valor| valor.to_str().ok())
        .map(str::to_string);
    let user_agent = request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|valor| valor.to_str().ok())
        .map(str::to_string);
    let ruta_query = request
        .uri()
        .path_and_query()
        .map(|valor| valor.as_str().to_string())
        .unwrap_or_else(|| ruta.clone());
    let politica = encontrar_politica(&ruta, metodo.as_str());
    let auth = match aplicar_auth(
        request.headers(),
        metodo.as_str(),
        &ruta,
        politica,
        &state.config.jwt_claves,
    ) {
        Ok(auth) => {
            logs::registrar_identidad(
                auth.get("x-user-id").map(String::as_str),
                auth.get("x-user-rol").map(String::as_str),
                auth.get(crate::auth::TENANT_HEADER).map(String::as_str),
            );
            auth
        }
        Err(error) => {
            logs::warn(
                &state.config.servicio,
                crate::campos! {
                    "msg": "autenticacion rechazada",
                    "evento": "AUTENTICACION_RECHAZADA",
                    "codigo": error.codigo.clone(),
                },
            );
            return error.into_response();
        }
    };
    let Some(destino) = encontrar_destino(&state.destinos, &ruta, metodo.as_str()) else {
        logs::warn(
            &state.config.servicio,
            crate::campos! {
                "msg": "ruta sin destino",
                "evento": "DESTINO_NO_ENCONTRADO",
            },
        );
        return ApiError::nueva(
            "NO_ENCONTRADO",
            format!("No existe ruta {} {}.", metodo, ruta),
            StatusCode::NOT_FOUND,
        )
        .into_response();
    };
    logs::registrar_destino(destino.nombre);
    let es_media = es_media_publica(metodo.as_str(), &ruta);
    if !es_media {
        if let Some(usuario_id) = auth.get("x-user-id").map(String::as_str) {
            let cubo = Cubo::Usuario;
            let limite = cubo.limite(&state.config);
            let ventana_seg = state.config.rate_limit_window_sec;
            match state
                .rate
                .consumir_compartido(
                    state.shared.as_ref(),
                    usuario_id,
                    cubo.nombre(),
                    limite,
                    Duration::from_secs(ventana_seg),
                )
                .await
            {
                ResultadoLimite::Permitido { .. } => {}
                ResultadoLimite::Excedido {
                    reintento_seg,
                    limite,
                } => {
                    state.metrics.incrementar_contador_etiquetado(
                        "core_engine_gateway_rate_limit_rejected_total",
                        &[("cubo", cubo.nombre())],
                    );
                    logs::warn(
                        &state.config.servicio,
                        crate::campos! {
                            "msg": "limite por usuario excedido",
                            "evento": "RATE_LIMIT_EXCEDIDO",
                            "cubo": cubo.nombre(),
                            "destino": destino.nombre,
                            "reintente_en_seg": reintento_seg,
                        },
                    );
                    return respuesta_excedida(limite, ventana_seg, reintento_seg);
                }
            }
        }
    }
    let ip_cliente = ip_cliente(request.headers(), state.config.confiar_en_forwarded);
    let cuerpo = if matches!(metodo, Method::GET | Method::HEAD | Method::OPTIONS) {
        Vec::new()
    } else {
        if let Some(longitud) = request
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|valor| valor.to_str().ok())
            .and_then(|valor| valor.parse::<usize>().ok())
        {
            if cuerpo_excede(longitud, state.config.max_body_bytes) {
                return ApiError::nueva(
                    "HTTP_413",
                    "El cuerpo de la peticion excede el limite permitido.",
                    StatusCode::PAYLOAD_TOO_LARGE,
                )
                .into_response();
            }
        }
        let cuerpo_limitado = Limited::new(request.into_body(), state.config.max_body_bytes);
        let lectura = tokio::time::timeout(
            Duration::from_millis(state.config.body_timeout_ms),
            cuerpo_limitado.collect(),
        )
        .await;
        match lectura {
            Err(_) => {
                return ApiError::nueva(
                    "SOLICITUD_TIMEOUT",
                    "El cuerpo de la peticion tardo demasiado en recibirse.",
                    StatusCode::REQUEST_TIMEOUT,
                )
                .into_response()
            }
            Ok(Err(error)) => {
                if error.downcast_ref::<LengthLimitError>().is_some() {
                    return ApiError::nueva(
                        "HTTP_413",
                        "El cuerpo de la peticion excede el limite permitido.",
                        StatusCode::PAYLOAD_TOO_LARGE,
                    )
                    .into_response();
                }
                return ApiError::nueva(
                    "SOLICITUD_INVALIDA",
                    "No se pudo leer el cuerpo de la peticion.",
                    StatusCode::BAD_REQUEST,
                )
                .into_response();
            }
            Ok(Ok(bytes)) => bytes.to_bytes().to_vec(),
        }
    };

    let mut headers = match construir_cabeceras(
        &request_id,
        es_media,
        &auth,
        rango.as_deref(),
        idempotency_key.as_deref(),
        user_agent.as_deref(),
        ip_cliente.as_deref(),
    ) {
        Ok(headers) => headers,
        Err(error) => return error.into_response(),
    };
    if !auth.is_empty() {
        if let Some(clave) = state.config.clave_firma_identidad(destino.nombre) {
            let timestamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duracion| duracion.as_secs() as i64)
                .unwrap_or(0);
            if let Err(error) = crate::auth::firmar_identidad(
                &mut headers,
                clave,
                metodo.as_str(),
                &ruta_query,
                timestamp,
            ) {
                return error.into_response();
            }
        }
    }
    if let Ok(valor) = HeaderValue::from_str(&traceparent) {
        headers.insert("traceparent", valor);
    }
    if let Some(tracestate) = tracestate.as_deref() {
        if let Ok(valor) = HeaderValue::from_str(tracestate) {
            headers.insert("tracestate", valor);
        }
    }

    let url = format!("{}{}", destino.url, ruta_query);
    let timeout_ms = state.config.timeout_para(destino.nombre);
    let timeout = Duration::from_millis(timeout_ms);
    if let Permiso::Rechazado { reintento_en_seg } = state
        .circuito
        .permitir_con(state.shared.as_ref(), destino.nombre)
        .await
    {
        logs::warn(
            &state.config.servicio,
            crate::campos! {
                "msg": "circuito abierto; peticion rechazada",
                "evento": "CIRCUITO_ABIERTO",
                "destino": destino.nombre,
                "reintente_en_seg": reintento_en_seg,
            },
        );
        let mut response = ApiError::nueva(
            "CIRCUITO_ABIERTO",
            "El servicio de destino esta temporalmente fuera de servicio; intente de nuevo en unos segundos.",
            StatusCode::SERVICE_UNAVAILABLE,
        )
        .con_detalles(serde_json::json!({
            "servicio": destino.nombre,
            "reintente_en_seg": reintento_en_seg,
        }))
        .into_response();
        response.headers_mut().insert(
            header::RETRY_AFTER,
            HeaderValue::from_str(&reintento_en_seg.to_string())
                .unwrap_or_else(|_| HeaderValue::from_static("1")),
        );
        return response;
    }

    let reintentos = if metodo_idempotente(&metodo) {
        state.config.proxy_reintentos
    } else {
        0
    };
    let mut intento = 0;
    let resultado = loop {
        match enviar_intento(&state, &metodo, &url, &headers, &cuerpo, timeout).await {
            Ok(respuesta) => break Ok(respuesta),
            Err(error) if intento < reintentos && error_reintentable(&error) => {
                intento += 1;
                state
                    .metrics
                    .incrementar_contador("core_engine_gateway_upstream_retries_total");
                logs::warn(
                    &state.config.servicio,
                    crate::campos! {
                        "msg": "reintento de peticion idempotente",
                        "evento": "REINTENTO",
                        "destino": destino.nombre,
                        "intento": intento,
                        "max_reintentos": reintentos,
                    },
                );
                tokio::time::sleep(RETRY_BACKOFF).await;
            }
            Err(error) => break Err(error),
        }
    };
    match resultado {
        Ok(respuesta) => {
            state
                .circuito
                .registrar_exito_con(state.shared.as_ref(), destino.nombre)
                .await;
            let estado = respuesta.status();
            let cabeceras = respuesta.headers().clone();
            let cuerpo = respuesta.bytes_stream();
            let mut salida = Response::new(Body::from_stream(cuerpo));
            *salida.status_mut() = estado;
            let no_reenviables = [
                "connection",
                "keep-alive",
                "transfer-encoding",
                "upgrade",
                "proxy-authenticate",
                "proxy-authorization",
                "te",
                "trailer",
            ];
            for (clave, valor) in cabeceras.iter() {
                if no_reenviables.contains(&clave.as_str()) {
                    continue;
                }
                salida.headers_mut().insert(clave.clone(), valor.clone());
            }
            salida
        }
        Err(error) if error.is_timeout() => {
            state
                .circuito
                .registrar_fallo_con(state.shared.as_ref(), destino.nombre)
                .await;
            logs::error(
                &state.config.servicio,
                crate::campos! {
                    "msg": "timeout del servicio destino",
                    "evento": "DESTINO_TIMEOUT",
                    "destino": destino.nombre,
                    "timeout_ms": timeout_ms,
                },
            );
            ApiError::nueva(
                "DESTINO_TIMEOUT",
                format!("El servicio de destino no respondio en {timeout_ms} ms."),
                StatusCode::GATEWAY_TIMEOUT,
            )
            .con_detalles(serde_json::json!({
                "servicio": destino.nombre,
                "timeout_ms": timeout_ms,
            }))
            .into_response()
        }
        Err(_) => {
            state
                .circuito
                .registrar_fallo_con(state.shared.as_ref(), destino.nombre)
                .await;
            logs::error(
                &state.config.servicio,
                crate::campos! {
                    "msg": "servicio destino no disponible",
                    "evento": "DESTINO_NO_DISPONIBLE",
                    "destino": destino.nombre,
                    "motivo": "transporte",
                },
            );
            ApiError::nueva(
                "DESTINO_NO_DISPONIBLE",
                "El servicio de destino no esta disponible.",
                StatusCode::BAD_GATEWAY,
            )
            .con_detalles(serde_json::json!({ "servicio": destino.nombre }))
            .into_response()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config::from_pairs(Vec::<(&str, &str)>::new()).expect("config")
    }

    #[test]
    fn debe_reenviar_la_clave_de_idempotencia_sin_copiar_otras_cabeceras() {
        let mut auth = HashMap::new();
        auth.insert("x-user-id".to_string(), "u-1".to_string());
        let headers = construir_cabeceras(
            "req-1",
            false,
            &auth,
            None,
            Some("clave-idempotente-1"),
            Some("agente-test"),
            Some("1.2.3.4"),
        )
        .expect("cabeceras");
        assert_eq!(
            headers
                .get(header::USER_AGENT)
                .and_then(|valor| valor.to_str().ok()),
            Some("agente-test")
        );
        assert_eq!(
            headers
                .get("idempotency-key")
                .and_then(|valor| valor.to_str().ok()),
            Some("clave-idempotente-1")
        );
        assert_eq!(
            headers
                .get("x-user-id")
                .and_then(|valor| valor.to_str().ok()),
            Some("u-1")
        );
        assert_eq!(
            headers
                .get("x-client-ip")
                .and_then(|valor| valor.to_str().ok()),
            Some("1.2.3.4")
        );
        assert!(headers.get("x-tenant").is_none());
    }

    #[test]
    fn debe_codificar_claims_no_ascii_en_cabeceras_de_identidad() {
        let mut auth = HashMap::new();
        auth.insert("x-user-id".to_string(), "u-1".to_string());
        auth.insert("x-user-nombre".to_string(), "José Pérez".to_string());
        auth.insert("x-user-rol".to_string(), "admin\nsuper".to_string());
        let headers =
            construir_cabeceras("req-1", false, &auth, None, None, None, None).expect("cabeceras");
        assert_eq!(
            headers
                .get("x-user-nombre")
                .and_then(|valor| valor.to_str().ok()),
            Some("Jos%C3%A9%20P%C3%A9rez")
        );
        assert_eq!(
            headers
                .get("x-user-rol")
                .and_then(|valor| valor.to_str().ok()),
            Some("admin%0Asuper")
        );
        assert_eq!(
            headers
                .get("x-user-id")
                .and_then(|valor| valor.to_str().ok()),
            Some("u-1")
        );
    }

    #[tokio::test]
    async fn debe_rechazar_ruta_invalida_antes_de_politica_y_destino() {
        use axum::body::Body;
        use axum::extract::State;
        use axum::http::Request as HttpRequest;
        use http_body_util::BodyExt;

        let state = crate::http::estado_de_prueba(config());
        let peticion = HttpRequest::builder()
            .method("POST")
            .uri("/api/v2/orders/%2fadmin")
            .body(Body::empty())
            .expect("request");
        let respuesta = reenviar(State(state), peticion).await;
        assert_eq!(respuesta.status(), StatusCode::BAD_REQUEST);
        let bytes = respuesta
            .into_body()
            .collect()
            .await
            .expect("cuerpo")
            .to_bytes();
        let cuerpo = String::from_utf8_lossy(&bytes);
        assert!(cuerpo.contains("RUTA_INVALIDA"), "{cuerpo}");
    }

    #[test]
    fn debe_devolver_error_controlado_si_una_cabecera_de_identidad_es_invalida() {
        let mut auth = HashMap::new();
        auth.insert("x-user-mal nombre".to_string(), "valor".to_string());
        let error = construir_cabeceras("req-1", false, &auth, None, None, None, None)
            .expect_err("cabecera invalida");
        assert_eq!(error.codigo, "ERROR_INTERNO");
        assert_eq!(error.status, StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn debe_propagar_o_generar_traceparent_y_tracestate_validos() {
        let mut headers = HeaderMap::new();
        let generado = traceparent_de(&headers);
        assert!(traceparent_valido(&generado), "{generado}");
        assert!(generado.starts_with("00-"), "{generado}");
        assert!(generado.ends_with("-01"), "{generado}");
        assert!(tracestate_de(&headers).is_none());

        let valido = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let tracestate = "rojo=00f067aa0ba902b7,congo=t61rcWkgMzE";
        headers.insert("traceparent", valido.parse().expect("traceparent"));
        headers.insert("tracestate", tracestate.parse().expect("tracestate"));
        assert_eq!(traceparent_de(&headers), valido);
        assert_eq!(tracestate_de(&headers).as_deref(), Some(tracestate));

        for invalido in [
            "invalido",
            "00-00000000000000000000000000000000-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-0000000000000000-01",
            "ff-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-1",
        ] {
            assert!(!traceparent_valido(invalido), "{invalido}");
            let mut cabeceras = HeaderMap::new();
            cabeceras.insert("traceparent", invalido.parse().expect("header"));
            let nuevo = traceparent_de(&cabeceras);
            assert!(traceparent_valido(&nuevo), "{nuevo}");
            assert_ne!(nuevo, invalido);
        }

        let estado_largo = format!("a={}", "x".repeat(600));
        for invalido in ["sin-igual", "clave=", "=valor", estado_largo.as_str()] {
            assert!(!tracestate_valido(invalido), "{invalido}");
            let mut cabeceras = HeaderMap::new();
            cabeceras.insert("tracestate", invalido.parse().expect("header"));
            assert!(tracestate_de(&cabeceras).is_none(), "{invalido}");
        }
    }

    #[test]
    fn debe_validar_rutas_sin_romper_percent_encoding_legitimo() {
        for valida in [
            "/api/v2/orders/123/estado",
            "/api/v2/tiendas/mi%20tienda",
            "/api/v2/tiendas/caf%C3%A9",
            "/api/v2/orders/a%2Db",
            "/api/v2/tiendas/archivo%2Ehtml",
        ] {
            assert!(ruta_valida(valida), "{valida}");
        }
        for invalida in [
            "/api/v2/orders/../admin",
            "/api/v2/orders/./admin",
            "/api/v2/orders/.",
            "/api/v2/orders/%2e%2e/admin",
            "/api/v2/orders/%2E%2E/admin",
            "/api/v2/orders/%2e/admin",
            "/api/v2/orders/%2E/admin",
            "/orders/%2e/admin/todas",
            "/api/v2/empresas/t/./estado",
            "/api/v2/empresas/t/%2e/estado",
            "/api/v2/orders%2fadmin",
            "/api/v2/orders%2Fadmin",
            "/api/v2/orders%5cadmin",
            "/api/v2/orders%5Cadmin",
            "/api/v2//orders",
            "//api/v2/orders",
            "/api/v2/orders\\admin",
        ] {
            assert!(!ruta_valida(invalida), "{invalida}");
        }
    }

    #[test]
    fn debe_rechazar_cuerpos_sobre_el_limite() {
        assert!(!cuerpo_excede(0, 10));
        assert!(!cuerpo_excede(10, 10));
        assert!(cuerpo_excede(11, 10));
    }

    #[test]
    fn todas_las_operaciones_publicas_del_contrato_tienen_destino() {
        let spec: serde_json::Value =
            serde_json::from_str(include_str!("../../../docs/api/core-engine.openapi.json"))
                .expect("openapi publico");
        let destinos = destinos(&config());
        let mut faltantes = Vec::new();
        for (ruta, operaciones) in spec["paths"].as_object().expect("paths") {
            for metodo in operaciones.as_object().expect("metodos").keys() {
                if encontrar_destino(&destinos, ruta, metodo).is_none() {
                    faltantes.push(format!("{} {}", metodo.to_uppercase(), ruta));
                }
            }
        }
        assert!(
            faltantes.is_empty(),
            "operaciones publicas sin destino en el gateway:\n{}",
            faltantes.join("\n")
        );
    }

    #[test]
    fn debe_enrutar_por_servicio_y_metodo() {
        let destinos = destinos(&config());
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/orders", "POST").map(|d| d.nombre),
            Some("orders")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/orders/1/estado", "PATCH").map(|d| d.nombre),
            Some("logistics")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/pagos/webhook", "POST").map(|d| d.nombre),
            Some("orders")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/finanzas/resumen", "GET").map(|d| d.nombre),
            Some("finance")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/admin/dispersion/payouts", "GET")
                .map(|d| d.nombre),
            Some("commissions")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/vendedores/me/dispersion", "GET")
                .map(|d| d.nombre),
            Some("commissions")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/admin/inventario", "GET").map(|d| d.nombre),
            Some("inventory")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/catalog/inventario/movimientos", "GET")
                .map(|d| d.nombre),
            Some("inventory")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/catalog/items", "GET").map(|d| d.nombre),
            Some("item")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/analytics/empresa", "GET").map(|d| d.nombre),
            Some("analytics")
        );
        assert_eq!(
            encontrar_destino(&destinos, "/api/v2/analytics/reportes", "POST").map(|d| d.nombre),
            Some("analytics")
        );
        assert!(encontrar_destino(&destinos, "/api/v2/scheduling/citas", "GET").is_none());
        assert!(encontrar_destino(&destinos, "/api/v2/no-existe", "GET").is_none());
    }

    #[test]
    fn debe_reintentar_solo_los_metodos_idempotentes() {
        assert!(metodo_idempotente(&Method::GET));
        assert!(metodo_idempotente(&Method::HEAD));
        assert!(metodo_idempotente(&Method::OPTIONS));
        assert!(metodo_idempotente(&Method::PUT));
        assert!(metodo_idempotente(&Method::DELETE));
        assert!(!metodo_idempotente(&Method::POST));
        assert!(!metodo_idempotente(&Method::PATCH));
    }

    #[test]
    fn debe_elegir_el_timeout_configurado_para_cada_destino() {
        let config = Config::from_pairs([
            ("PROXY_UPSTREAM_TIMEOUT_MS", "3000"),
            ("PROXY_UPSTREAM_TIMEOUTS_MS", r#"{"identity":750}"#),
        ])
        .expect("config");
        assert_eq!(config.timeout_para("identity"), 750);
        assert_eq!(config.timeout_para("orders"), 3_000);
    }

    #[test]
    fn los_destinos_configurados_coinciden_con_los_nombres_conocidos() {
        let destinos = destinos(&config());
        let mut reales: Vec<_> = destinos.iter().map(|destino| destino.nombre).collect();
        reales.sort_unstable();
        reales.dedup();
        let mut conocidos = crate::config::DESTINOS_CONOCIDOS.to_vec();
        conocidos.sort_unstable();
        assert_eq!(reales, conocidos);
    }

    #[tokio::test]
    async fn debe_responder_404_cuando_no_hay_destino_para_una_ruta_publica() {
        use axum::body::Body;
        use axum::extract::State;
        use axum::http::Request as HttpRequest;
        use http_body_util::BodyExt;
        use std::sync::Arc;

        let mut state = crate::http::estado_de_prueba(config());
        state.destinos = Arc::new(Vec::new());
        let peticion = HttpRequest::builder()
            .method("GET")
            .uri("/api/v2/configuracion/sitio")
            .body(Body::empty())
            .expect("request");
        let respuesta = reenviar(State(state), peticion).await;
        assert_eq!(respuesta.status(), StatusCode::NOT_FOUND);
        let bytes = respuesta
            .into_body()
            .collect()
            .await
            .expect("cuerpo")
            .to_bytes();
        let cuerpo = String::from_utf8_lossy(&bytes);
        assert!(cuerpo.contains("NO_ENCONTRADO"), "{cuerpo}");
    }
}
