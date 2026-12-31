//! Router, middleware de borde (seguridad, CORS, diagnóstico y rate limit).

use crate::config::Config;
use crate::diagnostics;
use crate::errors::ApiError;
use crate::logs;
use crate::metrics::Metrics;
use crate::policy::etiqueta_ruta;
use crate::proxy::{encontrar_destino, ruta_valida};
use crate::rate_limit::{
    clasificar_cubo, es_media_publica, ip_de, respuesta_excedida, ResultadoLimite,
};
use crate::readiness;
use crate::state::AppState;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::json;
use std::time::{Duration, Instant};
use uuid::Uuid;

const OPENAPI: &str = include_str!("../../../../docs/api/core-engine.openapi.json");

const DOCS_HTML: &str = include_str!("assets/docs.html");
const DOCS_CSS: &str = include_str!("assets/docs.css");
const DOCS_JS: &str = include_str!("assets/docs.js");
const CSP_DOCS: &str = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; connect-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; object-src 'none'";

pub fn build_router(state: AppState) -> Router {
    let router = Router::new()
        .route("/health", get(health))
        .route("/version", get(version))
        .route("/metrics", get(metrics))
        .route("/ready", get(ready))
        .route("/docs", get(docs))
        .route("/docs/assets/docs.css", get(docs_css))
        .route("/docs/assets/docs.js", get(docs_js))
        .route("/docs-json", get(docs_json))
        .route("/docs-yaml", get(docs_yaml))
        .fallback(pasarela)
        .with_state(state.clone());
    router.layer(middleware::from_fn_with_state(state, borde))
}

async fn health(State(state): State<AppState>) -> Json<serde_json::Value> {
    let salud = state.metrics.salud();
    Json(json!({
        "api_gateway": "ok",
        "servicio": salud.servicio,
        "uptime_seg": salud.uptime_seg,
    }))
}

/// Versión desplegada (solo el tag de release, sin commit ni build). La usa el
/// chequeo de drift de producción; no expone configuración ni credenciales.
async fn version(State(state): State<AppState>) -> Json<serde_json::Value> {
    Json(json!({
        "servicio": &state.config.servicio,
        "version": &state.config.version,
    }))
}

async fn metrics(State(state): State<AppState>) -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.metrics.texto(),
    )
}

fn readiness_cacheado(state: &AppState) -> Option<readiness::EstadoReadiness> {
    let cache = state.ready_cache.lock().expect("ready cache");
    cache
        .as_ref()
        .filter(|(expira, _)| *expira > Instant::now())
        .map(|(_, estado)| estado.clone())
}

async fn ready(State(state): State<AppState>) -> Response {
    let estado = if let Some(cacheado) = readiness_cacheado(&state) {
        cacheado
    } else {
        let _vuelo = state.ready_lock.lock().await;
        if let Some(cacheado) = readiness_cacheado(&state) {
            cacheado
        } else {
            let inicio = Instant::now();
            let estado = readiness::evaluar(
                &state.config,
                &state.http,
                state.config.ready_probe_timeout_ms,
            )
            .await;
            let duracion_ms = inicio.elapsed().as_millis() as u64;
            logs::info(
                &state.config.servicio,
                crate::campos! {
                    "msg": "readiness evaluada",
                    "evento": "READINESS",
                    "status": estado.status.clone(),
                    "duracion_ms": duracion_ms,
                    "servicios": estado.servicios.len(),
                },
            );
            *state.ready_cache.lock().expect("ready cache") = Some((
                Instant::now() + Duration::from_millis(state.config.ready_cache_ms),
                estado.clone(),
            ));
            estado
        }
    };
    let codigo = StatusCode::from_u16(readiness::codigo_readiness(&estado))
        .unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
    (codigo, Json(estado)).into_response()
}

/// Página de documentación autocontenida: CSS, JS y el contrato OpenAPI viajan
/// incrustados en la misma respuesta protegida para que el navegador no
/// necesite peticiones adicionales sin `x-internal-key`. `/docs/assets/*` y
/// `/docs-json` siguen disponibles como endpoints protegidos para consumo
/// programático (ADR-0015).
fn construir_docs_html(nonce: &str) -> String {
    // `</script` dentro del JSON cerraría el bloque de datos; escapar `</`
    // como `<\/` conserva JSON válido y evita romper el HTML.
    let openapi = OPENAPI.replace("</", "<\\/");
    DOCS_HTML
        .replace("{{NONCE}}", nonce)
        .replace("{{DOCS_CSS}}", DOCS_CSS)
        .replace("{{DOCS_JS}}", DOCS_JS)
        .replace("{{OPENAPI}}", &openapi)
}

fn csp_docs(nonce: &str) -> String {
    format!(
        "default-src 'none'; script-src 'self' 'nonce-{nonce}'; style-src 'self' 'nonce-{nonce}'; img-src 'self' data:; connect-src 'self'; font-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'; object-src 'none'"
    )
}

async fn docs() -> Response {
    let nonce = format!("n{}", Uuid::new_v4().simple());
    let html = construir_docs_html(&nonce);
    let mut response = Html(html).into_response();
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&csp_docs(&nonce)).expect("csp docs valida"),
    );
    response
}

async fn docs_css() -> Response {
    let mut response = Response::new(Body::from(DOCS_CSS));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/css; charset=utf-8"),
    );
    response
}

async fn docs_js() -> Response {
    let mut response = Response::new(Body::from(DOCS_JS));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/javascript; charset=utf-8"),
    );
    response
}

async fn docs_json() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        OPENAPI,
    )
}

/// YAML 1.2 es un superconjunto de JSON: se sirve el mismo contrato con el
/// `content-type` de YAML para conservar la ruta `/docs-yaml` (ADR-0005) sin
/// añadir un serializador al binario.
async fn docs_yaml() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/yaml; charset=utf-8")],
        OPENAPI,
    )
}

async fn pasarela(State(state): State<AppState>, request: Request) -> Response {
    let ruta = request.uri().path().to_string();
    if ruta.starts_with("/api/v2/") {
        return crate::proxy::reenviar(State(state), request).await;
    }
    ApiError::nueva(
        "NO_ENCONTRADO",
        format!("No existe ruta {} {}.", request.method(), ruta),
        StatusCode::NOT_FOUND,
    )
    .into_response()
}

/// Etiqueta estable de métrica/log para una petición. Nunca usa la URL cruda:
/// las rutas conocidas se derivan del patrón de política y, si no hay política
/// explícita, se distingue entre ruta sin destino y ruta denegada por defecto.
fn etiqueta_peticion(state: &AppState, ruta: &str, metodo: &str) -> String {
    match ruta {
        "/health"
        | "/version"
        | "/ready"
        | "/metrics"
        | "/docs"
        | "/docs/assets/docs.css"
        | "/docs/assets/docs.js"
        | "/docs-json"
        | "/docs-yaml" => ruta.to_string(),
        _ if !ruta.starts_with("/api/v2/") => "/no-encontrado".to_string(),
        _ => match etiqueta_ruta(ruta, metodo) {
            Some(etiqueta) => etiqueta,
            None if encontrar_destino(&state.destinos, ruta, metodo).is_some() => {
                "/no-autorizado".to_string()
            }
            None => "/no-encontrado".to_string(),
        },
    }
}

fn request_id_valido(valor: &str) -> bool {
    !valor.is_empty()
        && valor.len() <= 128
        && valor.bytes().all(|byte| (0x20..=0x7E).contains(&byte))
}

fn request_id_de(headers: &HeaderMap) -> String {
    headers
        .get("x-request-id")
        .and_then(|valor| valor.to_str().ok())
        .filter(|valor| request_id_valido(valor))
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::new_v4().to_string())
}

/// Cierre único de toda respuesta del gateway: x-request-id, métrica RED,
/// CORS, hardening y access log. También cubre OPTIONS, diagnósticos ocultos
/// y 429.
#[allow(clippy::too_many_arguments)]
fn finalizar_respuesta(
    state: &AppState,
    mut response: Response,
    metodo: &Method,
    ruta: &str,
    etiqueta: &str,
    origen: Option<&str>,
    request_id: &str,
    inicio: Instant,
) -> Response {
    let status = response.status().as_u16();
    let duracion_ms = inicio.elapsed().as_millis() as u64;
    state
        .metrics
        .registrar_peticion(metodo.as_str(), etiqueta, status, duracion_ms);
    if let Ok(valor) = HeaderValue::from_str(request_id) {
        response.headers_mut().insert("x-request-id", valor);
    }
    aplicar_cors(response.headers_mut(), &state.config, origen);
    // La CSP específica de /docs lleva un nonce por respuesta generado en el
    // handler; se conserva al aplicar la CSP global del resto de respuestas.
    let csp_docs_personalizada = (ruta == "/docs")
        .then(|| {
            response
                .headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .cloned()
        })
        .flatten();
    aplicar_seguridad(response.headers_mut());
    if matches!(ruta, "/docs/assets/docs.css" | "/docs/assets/docs.js") {
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CSP_DOCS),
        );
    } else if ruta == "/docs" {
        response.headers_mut().insert(
            header::CONTENT_SECURITY_POLICY,
            csp_docs_personalizada.unwrap_or_else(|| HeaderValue::from_static(CSP_DOCS)),
        );
    }
    logs::acceso(
        &state.config.servicio,
        metodo.as_str(),
        ruta,
        etiqueta,
        status,
        duracion_ms,
    );
    response
}

/// Middleware de borde: CORS, seguridad, diagnóstico, rate limit, correlación y
/// métricas. No modifica el cuerpo de las respuestas proxificadas.
async fn borde(State(state): State<AppState>, mut request: Request, next: Next) -> Response {
    let metodo = request.method().clone();
    let ruta = request.uri().path().to_string();
    let origen = request
        .headers()
        .get(header::ORIGIN)
        .and_then(|valor| valor.to_str().ok())
        .map(str::to_string);
    let inicio = Instant::now();
    let request_id = request_id_de(request.headers());
    if let Ok(valor) = HeaderValue::from_str(&request_id) {
        request.headers_mut().insert("x-request-id", valor);
    }
    let ruta_permitida = ruta_valida(&ruta);
    let etiqueta = if ruta_permitida {
        etiqueta_peticion(&state, &ruta, metodo.as_str())
    } else {
        "/no-encontrado".to_string()
    };
    let contexto = logs::ContextoCorrelacion {
        request_id: request_id.clone(),
        servicio: state.config.servicio.clone(),
        ..Default::default()
    };
    logs::ejecutar_con_contexto(contexto, async move {
        if !ruta_permitida {
            let response = ApiError::nueva(
                "RUTA_INVALIDA",
                "La ruta contiene una secuencia no permitida.",
                StatusCode::BAD_REQUEST,
            )
            .into_response();
            return finalizar_respuesta(
                &state,
                response,
                &metodo,
                &ruta,
                &etiqueta,
                origen.as_deref(),
                &request_id,
                inicio,
            );
        }

        if metodo == Method::OPTIONS {
            let mut response = Response::new(Body::empty());
            *response.status_mut() = StatusCode::NO_CONTENT;
            return finalizar_respuesta(
                &state,
                response,
                &metodo,
                &ruta,
                &etiqueta,
                origen.as_deref(),
                &request_id,
                inicio,
            );
        }

        if !diagnostics::autorizado(request.headers(), &ruta, &state.config) {
            let response = ApiError::nueva(
                "NO_ENCONTRADO",
                format!("No existe ruta {} {}.", metodo, ruta),
                StatusCode::NOT_FOUND,
            )
            .into_response();
            return finalizar_respuesta(
                &state,
                response,
                &metodo,
                &ruta,
                &etiqueta,
                origen.as_deref(),
                &request_id,
                inicio,
            );
        }

        let mut cabeceras_rate_limit = None;
        if !es_media_publica(metodo.as_str(), &ruta) {
            let ip = ip_de(request.headers(), state.config.confiar_en_forwarded);
            let cubo = clasificar_cubo(metodo.as_str(), &ruta);
            let limite = cubo.limite(&state.config);
            let ventana_seg = state.config.rate_limit_window_sec;
            match state
                .rate
                .consumir_compartido(
                    state.shared.as_ref(),
                    &ip,
                    cubo.nombre(),
                    limite,
                    Duration::from_secs(ventana_seg),
                )
                .await
            {
                ResultadoLimite::Permitido { restantes } => {
                    cabeceras_rate_limit = Some((limite, restantes));
                }
                ResultadoLimite::Excedido {
                    reintento_seg,
                    limite,
                } => {
                    state.metrics.incrementar_contador_etiquetado(
                        "core_engine_gateway_rate_limit_rejected_total",
                        &[("cubo", cubo.nombre())],
                    );
                    let response = respuesta_excedida(limite, ventana_seg, reintento_seg);
                    return finalizar_respuesta(
                        &state,
                        response,
                        &metodo,
                        &ruta,
                        &etiqueta,
                        origen.as_deref(),
                        &request_id,
                        inicio,
                    );
                }
            }
        }

        let mut response = next.run(request).await;
        // Un 429 del cubo post-auth ya trae las cabeceras del cubo que lo
        // agoto; el resto de respuestas hereda las del rate limit de borde.
        if let Some((limite, restantes)) = cabeceras_rate_limit {
            if response.status() != StatusCode::TOO_MANY_REQUESTS {
                if let Ok(valor) = HeaderValue::from_str(&limite.to_string()) {
                    response.headers_mut().insert("x-ratelimit-limit", valor);
                }
                if let Ok(valor) = HeaderValue::from_str(&restantes.to_string()) {
                    response
                        .headers_mut()
                        .insert("x-ratelimit-remaining", valor);
                }
            }
        }
        finalizar_respuesta(
            &state,
            response,
            &metodo,
            &ruta,
            &etiqueta,
            origen.as_deref(),
            &request_id,
            inicio,
        )
    })
    .await
}

fn aplicar_seguridad(headers: &mut HeaderMap) {
    let valores = [
        ("x-content-type-options", "nosniff"),
        ("x-frame-options", "DENY"),
        ("referrer-policy", "no-referrer"),
        (
            "content-security-policy",
            "default-src 'none'; frame-ancestors 'none'",
        ),
        (
            "strict-transport-security",
            "max-age=31536000; includeSubDomains",
        ),
        (
            "permissions-policy",
            "camera=(), microphone=(), geolocation=(), browsing-topics=()",
        ),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-embedder-policy", "require-corp"),
        ("cross-origin-resource-policy", "same-site"),
        ("x-permitted-cross-domain-policies", "none"),
    ];
    for (clave, valor) in valores {
        headers.insert(
            axum::http::header::HeaderName::from_static(clave),
            HeaderValue::from_static(valor),
        );
    }
}

fn aplicar_cors(headers: &mut HeaderMap, config: &Config, origen: Option<&str>) {
    let Some(origen) = origen else {
        return;
    };
    if !config
        .cors_origins
        .iter()
        .any(|permitido| permitido == origen)
    {
        return;
    }
    if let Ok(valor) = HeaderValue::from_str(origen) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, valor);
    }
    headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("GET, POST, PATCH, PUT, DELETE, OPTIONS"),
    );
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static("Content-Type, Authorization, x-request-id, Idempotency-Key"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("x-request-id, Idempotency-Replayed"),
    );
}

pub fn estado_de_prueba(config: Config) -> AppState {
    AppState::nueva(config.clone(), Metrics::nueva(config.servicio.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use http_body_util::BodyExt;
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
    use tower::ServiceExt;

    fn config() -> Config {
        Config::from_pairs([("SERVICIO", "api-gateway"), ("INTERNAL_API_KEY", "k")])
            .expect("config")
    }

    fn token_de(usuario: &str) -> String {
        let payload = serde_json::json!({
            "sub": usuario,
            "email": "u@test.dev",
            "rol": "comprador",
            "tipo": "access",
            "exp": chrono::Utc::now().timestamp() + 3600,
        });
        let clave = EncodingKey::from_secret(b"dev_secret").expect("secret key");
        encode(&Header::new(Algorithm::HS256), &payload, &clave).expect("token")
    }

    async fn cuerpo(response: Response) -> String {
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("cuerpo")
            .to_bytes();
        String::from_utf8(bytes.to_vec()).expect("utf8")
    }

    #[test]
    fn debe_anunciar_la_idempotencia_en_cors() {
        let config = Config::from_pairs([("CORS_ORIGINS", "https://a.test")]).expect("config");
        let mut headers = HeaderMap::new();
        aplicar_cors(&mut headers, &config, Some("https://a.test"));
        let permitidas = headers
            .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
            .and_then(|valor| valor.to_str().ok())
            .unwrap_or("");
        assert!(permitidas.contains("Idempotency-Key"));
        let expuestas = headers
            .get(header::ACCESS_CONTROL_EXPOSE_HEADERS)
            .and_then(|valor| valor.to_str().ok())
            .unwrap_or("");
        assert!(expuestas.contains("Idempotency-Replayed"));
    }

    #[tokio::test]
    async fn debe_responder_health_y_metrics() {
        let app = build_router(estado_de_prueba(config()));
        let health = app
            .clone()
            .oneshot(
                HttpRequest::get("/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(health.status(), StatusCode::OK);
        assert!(cuerpo(health).await.contains("api_gateway"));

        let metrics = app
            .oneshot(
                HttpRequest::get("/metrics")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(metrics.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn debe_exponer_la_version_sin_clave() {
        let app = build_router(estado_de_prueba(config()));
        let response = app
            .oneshot(
                HttpRequest::get("/version")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let datos: serde_json::Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(datos["servicio"], "api-gateway");
        assert_eq!(datos["version"], env!("CARGO_PKG_VERSION"));
    }

    #[tokio::test]
    async fn debe_cerrar_docs_sin_clave_y_abrirlo_con_clave() {
        let app = build_router(estado_de_prueba(config()));
        let oculto = app
            .clone()
            .oneshot(
                HttpRequest::get("/docs")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(oculto.status(), StatusCode::NOT_FOUND);

        let abierto = app
            .oneshot(
                HttpRequest::get("/docs")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(abierto.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn debe_servir_docs_embebidos_con_csp_propia_sin_relajar_csp_global() {
        let app = build_router(estado_de_prueba(config()));

        let oculto = app
            .clone()
            .oneshot(
                HttpRequest::get("/docs/assets/docs.js")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(oculto.status(), StatusCode::NOT_FOUND);

        let docs = app
            .clone()
            .oneshot(
                HttpRequest::get("/docs")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(docs.status(), StatusCode::OK);
        let csp_docs = docs
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .and_then(|valor| valor.to_str().ok())
            .expect("csp docs")
            .to_string();
        assert!(csp_docs.contains("script-src 'self'"), "{csp_docs}");
        assert!(csp_docs.contains("style-src 'self'"), "{csp_docs}");
        assert!(csp_docs.contains("connect-src 'self'"), "{csp_docs}");
        let html = cuerpo(docs).await;
        assert!(html.contains("<style nonce="), "{html}");
        assert!(html.contains("id=\"openapi-embebido\""), "{html}");
        assert!(html.contains("/docs-json"), "{html}");
        assert!(html.contains("/docs-yaml"), "{html}");
        assert!(!html.contains("unpkg.com"), "{html}");
        let nonce = csp_docs
            .split("'nonce-")
            .nth(1)
            .and_then(|resto| resto.split('\'').next())
            .expect("nonce en csp")
            .to_string();
        assert!(html.contains(&format!("nonce=\"{nonce}\"")), "{html}");
        assert!(!html.contains("<link rel=\"stylesheet\""), "{html}");
        assert!(!html.contains("<script src="), "{html}");

        let css = app
            .clone()
            .oneshot(
                HttpRequest::get("/docs/assets/docs.css")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(css.status(), StatusCode::OK);
        assert!(css
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|valor| valor.to_str().ok())
            .unwrap_or("")
            .starts_with("text/css"));
        assert_eq!(
            css.headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|valor| valor.to_str().ok()),
            Some(CSP_DOCS)
        );
        let css_texto = cuerpo(css).await;
        assert!(css_texto.contains(".operacion"), "{css_texto}");

        let js = app
            .clone()
            .oneshot(
                HttpRequest::get("/docs/assets/docs.js")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(js.status(), StatusCode::OK);
        assert!(js
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|valor| valor.to_str().ok())
            .unwrap_or("")
            .contains("javascript"));
        assert_eq!(
            js.headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|valor| valor.to_str().ok()),
            Some(CSP_DOCS)
        );
        let js_texto = cuerpo(js).await;
        assert!(js_texto.contains("/docs-json"), "{js_texto}");
        assert!(js_texto.contains("openapi-embebido"), "{js_texto}");
        assert!(!js_texto.contains("eval("), "{js_texto}");

        let health = app
            .oneshot(
                HttpRequest::get("/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(health.status(), StatusCode::OK);
        assert_eq!(
            health
                .headers()
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|valor| valor.to_str().ok()),
            Some("default-src 'none'; frame-ancestors 'none'")
        );
    }

    #[tokio::test]
    async fn debe_limitar_ready_sin_clave_y_servir_con_clave() {
        let app = build_router(estado_de_prueba(config()));
        let oculto = app
            .clone()
            .oneshot(
                HttpRequest::get("/ready")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(oculto.status(), StatusCode::NOT_FOUND);

        let con_clave = app
            .oneshot(
                HttpRequest::get("/ready")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert!(matches!(
            con_clave.status(),
            StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE
        ));
    }

    #[test]
    fn debe_etiquetar_rutas_sin_destino_o_denegadas_sin_usar_url_cruda() {
        let state = estado_de_prueba(config());
        assert_eq!(
            etiqueta_peticion(&state, "/api/v2/ruta-inexistente/123", "GET"),
            "/no-encontrado"
        );
        assert_eq!(
            etiqueta_peticion(&state, "/api/v2/configuracion/otra-cosa", "GET"),
            "/no-autorizado"
        );
        assert_eq!(
            etiqueta_peticion(&state, "/api/v2/orders/123/estado", "PATCH"),
            "/api/v2/orders/:id/estado"
        );
        assert_eq!(etiqueta_peticion(&state, "/salud", "GET"), "/no-encontrado");
    }

    #[tokio::test]
    async fn debe_agrupar_variantes_de_orders_estado_en_una_sola_serie_metrica() {
        let app = build_router(estado_de_prueba(config()));
        let uuid = "123e4567-e89b-12d3-a456-426614174000";
        for ruta in [
            "/api/v2/orders/123/estado".to_string(),
            "/api/v2/orders/abc/estado".to_string(),
            format!("/api/v2/orders/{uuid}/estado"),
        ] {
            let response = app
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .method("PATCH")
                        .uri(&ruta)
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        }
        let metrics = app
            .oneshot(
                HttpRequest::get("/metrics")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let texto = cuerpo(metrics).await;
        let lineas: Vec<_> = texto
            .lines()
            .filter(|linea| linea.starts_with("core_engine_http_requests_total{"))
            .collect();
        assert_eq!(lineas.len(), 1, "{texto}");
        assert!(
            lineas[0].contains("ruta=\"/api/v2/orders/:id/estado\""),
            "{texto}"
        );
        assert!(lineas[0].ends_with(" 3"), "{texto}");
        assert!(!texto.contains("orders/123"), "{texto}");
        assert!(!texto.contains("orders/abc"), "{texto}");
        assert!(!texto.contains(uuid), "{texto}");
    }

    #[tokio::test]
    async fn debe_mantener_estable_metrics_con_diez_mil_rutas_aleatorias() {
        let app = build_router(estado_de_prueba(config()));
        let baseline = app
            .clone()
            .oneshot(
                HttpRequest::get("/metrics")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(baseline.status(), StatusCode::OK);
        for indice in 0..10_000u64 {
            let ruta = format!(
                "/api/v2/rutas-aleatorias/{indice}/{:x}",
                indice.wrapping_mul(2_654_435_761)
            );
            let response = app
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .method("OPTIONS")
                        .uri(&ruta)
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }
        let metrics = app
            .clone()
            .oneshot(
                HttpRequest::get("/metrics")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let texto = cuerpo(metrics).await;
        let lineas: Vec<_> = texto
            .lines()
            .filter(|linea| linea.starts_with("core_engine_http_requests_total{"))
            .collect();
        assert_eq!(lineas.len(), 2, "{texto}");
        assert!(texto.contains("ruta=\"/no-encontrado\""), "{texto}");
        assert!(texto.contains("ruta=\"/metrics\""), "{texto}");
        assert!(!texto.contains("rutas-aleatorias"), "{texto}");

        for indice in 10_000..10_100u64 {
            let ruta = format!(
                "/api/v2/rutas-aleatorias/{indice}/{:x}",
                indice.wrapping_mul(2_654_435_761)
            );
            let response = app
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .method("OPTIONS")
                        .uri(&ruta)
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::NO_CONTENT);
        }
        let metrics = app
            .oneshot(
                HttpRequest::get("/metrics")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let texto = cuerpo(metrics).await;
        let lineas_tras = texto
            .lines()
            .filter(|linea| linea.starts_with("core_engine_http_requests_total{"))
            .count();
        assert_eq!(lineas_tras, lineas.len(), "{texto}");
    }

    #[tokio::test]
    async fn debe_finalizar_429_404_y_options_con_request_id_y_metrica() {
        let mut config = config();
        config.cors_origins = vec!["https://a.test".into()];
        config.identity_url = "http://127.0.0.1:9".into();
        config.proxy_timeout_ms = 200;
        config.proxy_reintentos = 0;
        let app = build_router(estado_de_prueba(config));

        let options = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("OPTIONS")
                    .uri("/api/v2/auth/login")
                    .header("origin", "https://a.test")
                    .header("x-request-id", "req-options")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(options.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            options
                .headers()
                .get("x-request-id")
                .and_then(|valor| valor.to_str().ok()),
            Some("req-options")
        );
        assert_eq!(
            options
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|valor| valor.to_str().ok()),
            Some("https://a.test")
        );
        assert_eq!(
            options
                .headers()
                .get("content-security-policy")
                .and_then(|valor| valor.to_str().ok()),
            Some("default-src 'none'; frame-ancestors 'none'")
        );

        let oculto = app
            .clone()
            .oneshot(
                HttpRequest::get("/docs")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(oculto.status(), StatusCode::NOT_FOUND);
        let request_id_404 = oculto
            .headers()
            .get("x-request-id")
            .and_then(|valor| valor.to_str().ok())
            .expect("request id generado")
            .to_string();
        assert_eq!(request_id_404.len(), 36);
        assert!(cuerpo(oculto).await.contains("NO_ENCONTRADO"));

        let mut ultima = None;
        for intento in 0..11 {
            let response = app
                .clone()
                .oneshot(
                    HttpRequest::builder()
                        .method("POST")
                        .uri("/api/v2/auth/login")
                        .header("content-type", "application/json")
                        .header("x-request-id", format!("req-{intento}"))
                        .body(Body::empty())
                        .expect("request"),
                )
                .await
                .expect("response");
            if intento == 10 {
                ultima = Some(response);
            }
        }
        let ultima = ultima.expect("respuesta 429");
        assert_eq!(ultima.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            ultima
                .headers()
                .get("x-request-id")
                .and_then(|valor| valor.to_str().ok()),
            Some("req-10")
        );
        assert!(ultima.headers().contains_key(header::RETRY_AFTER));
        assert_eq!(
            ultima
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|valor| valor.to_str().ok()),
            Some("0")
        );
        assert!(cuerpo(ultima).await.contains("DEMASIADAS_PETICIONES"));

        let metrics = app
            .oneshot(
                HttpRequest::get("/metrics")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(metrics.status(), StatusCode::OK);
        let texto = cuerpo(metrics).await;
        assert!(texto.contains("estado=\"204\""), "{texto}");
        assert!(texto.contains("ruta=\"/api/v2/auth/login\""), "{texto}");
        assert!(texto.contains("estado=\"404\""), "{texto}");
        assert!(texto.contains("ruta=\"/docs\""), "{texto}");
        assert!(texto.contains("estado=\"429\""), "{texto}");
        assert!(
            texto.contains("core_engine_gateway_rate_limit_rejected_total{cubo=\"login\"} 1"),
            "{texto}"
        );
    }

    #[tokio::test]
    async fn debe_rechazar_el_cubo_de_registro_segun_configuracion() {
        let mut config = config();
        config.identity_url = "http://127.0.0.1:9".into();
        config.proxy_timeout_ms = 200;
        config.proxy_reintentos = 0;
        config.rate_limit_registro = 1;
        config.rate_limit_window_sec = 45;
        let app = build_router(estado_de_prueba(config));

        let primera = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v2/auth/registro")
                    .header("x-request-id", "req-reg-1")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(primera.status(), StatusCode::BAD_GATEWAY);

        let segunda = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v2/auth/registro")
                    .header("x-request-id", "req-reg-2")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(segunda.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            segunda
                .headers()
                .get("x-request-id")
                .and_then(|valor| valor.to_str().ok()),
            Some("req-reg-2")
        );
        assert!(segunda.headers().contains_key(header::RETRY_AFTER));
        assert_eq!(
            segunda
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|valor| valor.to_str().ok()),
            Some("0")
        );
        let cuerpo_429 = cuerpo(segunda).await;
        assert!(cuerpo_429.contains("DEMASIADAS_PETICIONES"), "{cuerpo_429}");
        assert!(cuerpo_429.contains("\"ventana_seg\":45"), "{cuerpo_429}");

        let metrics = app
            .oneshot(
                HttpRequest::get("/metrics")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let texto = cuerpo(metrics).await;
        assert!(
            texto.contains("core_engine_gateway_rate_limit_rejected_total{cubo=\"registro\"} 1"),
            "{texto}"
        );
        assert!(texto.contains("estado=\"429\""), "{texto}");
        assert!(texto.contains("ruta=\"/api/v2/auth/registro\""), "{texto}");
    }

    #[tokio::test]
    async fn debe_rechazar_cuerpos_sobre_el_limite_por_longitud_y_por_tamano_real() {
        let mut config = config();
        config.identity_url = "http://127.0.0.1:9".into();
        config.proxy_timeout_ms = 200;
        config.proxy_reintentos = 0;
        config.max_body_bytes = 16;
        let app = build_router(estado_de_prueba(config));

        let declarada = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v2/auth/login")
                    .header("content-length", "17")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(declarada.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(cuerpo(declarada).await.contains("HTTP_413"));

        let real = app
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v2/auth/login")
                    .body(Body::from(vec![b'a'; 17]))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(real.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(cuerpo(real).await.contains("HTTP_413"));
    }

    #[tokio::test]
    async fn debe_rechazar_rutas_con_secuencias_de_escape_sin_romper_percent_encoding() {
        let mut config = config();
        config.stores_url = "http://127.0.0.1:9".into();
        config.proxy_timeout_ms = 100;
        config.proxy_reintentos = 0;
        let app = build_router(estado_de_prueba(config));

        for ruta in [
            "/api/v2/orders/../admin",
            "/api/v2/orders/./admin",
            "/api/v2/orders/.",
            "/api/v2/orders/%2e%2e/admin",
            "/api/v2/orders/%2e/admin",
            "/api/v2/orders/%2E/admin",
            "/api/v2/empresas/t/./estado",
            "/api/v2/empresas/t/%2e/estado",
            "/api/v2/orders%2fadmin",
            "/api/v2/orders%2Fadmin",
            "/api/v2/orders%5cadmin",
            "/api/v2/orders%5Cadmin",
            "/api/v2//orders",
        ] {
            let response = app
                .clone()
                .oneshot(HttpRequest::get(ruta).body(Body::empty()).expect("request"))
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{ruta}");
            assert!(
                response.headers().contains_key("x-request-id"),
                "falta request-id en {ruta}"
            );
            let texto = cuerpo(response).await;
            assert!(texto.contains("RUTA_INVALIDA"), "{ruta}: {texto}");
        }

        for ruta in [
            "/api/v2/tiendas/mi%20tienda",
            "/api/v2/tiendas/caf%C3%A9",
            "/api/v2/tiendas/archivo%2Ehtml",
        ] {
            let response = app
                .clone()
                .oneshot(HttpRequest::get(ruta).body(Body::empty()).expect("request"))
                .await
                .expect("response");
            assert_eq!(
                response.status(),
                StatusCode::BAD_GATEWAY,
                "{ruta} debe llegar al proxy"
            );
        }
    }

    #[test]
    fn debe_validar_el_request_id_entrante_como_ascii_imprimible() {
        assert!(request_id_valido(&"a".repeat(128)));
        assert!(!request_id_valido(&"a".repeat(129)));
        assert!(!request_id_valido(""));
        assert!(!request_id_valido("req-ñ"));
        assert!(!request_id_valido("req\nlinea"));
        assert!(request_id_valido("req-123_abc"));
    }

    #[tokio::test]
    async fn debe_generar_request_id_si_el_entrante_es_invalido_o_largo() {
        let app = build_router(estado_de_prueba(config()));
        let largo = "a".repeat(129);
        let response = app
            .clone()
            .oneshot(
                HttpRequest::get("/health")
                    .header("x-request-id", &largo)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let generado = response
            .headers()
            .get("x-request-id")
            .and_then(|valor| valor.to_str().ok())
            .expect("request id")
            .to_string();
        assert_ne!(generado, largo);
        assert!(uuid::Uuid::parse_str(&generado).is_ok());

        let valido = "a".repeat(128);
        let response = app
            .oneshot(
                HttpRequest::get("/health")
                    .header("x-request-id", &valido)
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(
            response
                .headers()
                .get("x-request-id")
                .and_then(|valor| valor.to_str().ok()),
            Some(valido.as_str())
        );
    }

    #[tokio::test]
    async fn debe_responder_408_si_el_cuerpo_excede_el_timeout_y_400_si_falla_la_lectura() {
        let mut config = config();
        config.identity_url = "http://127.0.0.1:9".into();
        config.proxy_timeout_ms = 100;
        config.proxy_reintentos = 0;
        config.body_timeout_ms = 30;
        let app = build_router(estado_de_prueba(config));

        let lento = futures_util::stream::once(async {
            tokio::time::sleep(Duration::from_millis(150)).await;
            Ok::<Vec<u8>, std::io::Error>(b"{}".to_vec())
        });
        let response = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v2/auth/login")
                    .header("x-request-id", "req-body-timeout")
                    .body(Body::from_stream(lento))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert_eq!(
            response
                .headers()
                .get("x-request-id")
                .and_then(|valor| valor.to_str().ok()),
            Some("req-body-timeout")
        );
        assert!(cuerpo(response).await.contains("SOLICITUD_TIMEOUT"));

        let roto = futures_util::stream::once(async {
            Err::<Vec<u8>, std::io::Error>(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "corte",
            ))
        });
        let response = app
            .oneshot(
                HttpRequest::builder()
                    .method("POST")
                    .uri("/api/v2/auth/login")
                    .body(Body::from_stream(roto))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert!(cuerpo(response).await.contains("SOLICITUD_INVALIDA"));
    }

    #[tokio::test]
    async fn debe_limitar_por_usuario_despues_de_autenticar_sin_consumir_en_401() {
        let mut config = config();
        config.orders_url = "http://127.0.0.1:9".into();
        config.proxy_timeout_ms = 200;
        config.proxy_reintentos = 0;
        config.rate_limit_usuario = 1;
        config.rate_limit_global = 100;
        let app = build_router(estado_de_prueba(config));

        let sin_token = app
            .clone()
            .oneshot(
                HttpRequest::get("/api/v2/orders")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(sin_token.status(), StatusCode::UNAUTHORIZED);

        let token_a = token_de("usuario-a");
        let primera_a = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("GET")
                    .uri("/api/v2/orders")
                    .header("authorization", format!("Bearer {token_a}"))
                    .header("x-request-id", "req-a-1")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(primera_a.status(), StatusCode::BAD_GATEWAY);

        let segunda_a = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("GET")
                    .uri("/api/v2/orders")
                    .header("authorization", format!("Bearer {token_a}"))
                    .header("x-request-id", "req-a-2")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(segunda_a.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(
            segunda_a
                .headers()
                .get("x-request-id")
                .and_then(|valor| valor.to_str().ok()),
            Some("req-a-2")
        );
        assert!(segunda_a.headers().contains_key(header::RETRY_AFTER));
        assert_eq!(
            segunda_a
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|valor| valor.to_str().ok()),
            Some("0")
        );
        assert!(cuerpo(segunda_a).await.contains("DEMASIADAS_PETICIONES"));

        let token_b = token_de("usuario-b");
        let primera_b = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .method("GET")
                    .uri("/api/v2/orders")
                    .header("authorization", format!("Bearer {token_b}"))
                    .header("x-request-id", "req-b-1")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(primera_b.status(), StatusCode::BAD_GATEWAY);

        let metrics = app
            .oneshot(
                HttpRequest::get("/metrics")
                    .header("x-internal-key", "k")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let texto = cuerpo(metrics).await;
        assert!(
            texto.contains("core_engine_gateway_rate_limit_rejected_total{cubo=\"usuario\"} 1"),
            "{texto}"
        );
    }
}
