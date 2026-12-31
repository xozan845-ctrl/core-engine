//! Router HTTP y middlewares transversales.

pub mod dead_letters;
pub mod envelope;
pub mod favoritos;
pub mod internal;
pub mod ofertas;
pub mod resenas;
pub mod tiendas;
pub mod validacion;

use crate::auth::{clave_interna_valida, UsuarioContexto};
use crate::config::Config;
use crate::errors::ApiError;
use crate::logs::{ejecutar_con_contexto, ContextoCorrelacion};
use crate::metrics::Metrics;
use crate::state::AppState;
use axum::extract::{FromRequest, MatchedPath, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use serde_json::Value;
use std::time::Instant;
use uuid::Uuid;

/// Documento OpenAPI público versionado (golden del contrato, R-C-7).
const OPENAPI_PUBLICO: &str =
    include_str!("../../../../docs/openapi/stores-service/public.openapi.json");

const DOCS_HTML: &str = r#"<!doctype html>
<html lang="es">
  <head>
    <meta charset="utf-8" />
    <title>Core Engine · stores-service</title>
    <link rel="stylesheet" href="https://unpkg.com/swagger-ui-dist@5/swagger-ui.css" />
  </head>
  <body>
    <div id="swagger-ui"></div>
    <script src="https://unpkg.com/swagger-ui-dist@5/swagger-ui-bundle.js"></script>
    <script>
      window.ui = SwaggerUIBundle({ url: '/docs-json', dom_id: '#swagger-ui' });
    </script>
  </body>
</html>
"#;

const ESQUEMA_VERSION_ESPERADA: &str = "20261231_01_api_key_scopes_auditoria.sql";

pub fn build_router(state: AppState) -> Router {
    let router = Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/metrics", get(metrics))
        .route("/docs", get(docs))
        .route("/docs-json", get(docs_json))
        // tiendas
        .route("/api/v2/vendedores/tienda", post(tiendas::crear))
        .route("/api/v2/vendedores/me/tienda", get(tiendas::mi_tienda))
        .route(
            "/api/v2/empresarios/me/tiendas",
            get(tiendas::tiendas_de_empresa),
        )
        .route("/api/v2/tiendas/{id}/tema.css", get(tiendas::tema_css))
        .route("/api/v2/tiendas/{id}/logo", patch(tiendas::actualizar_logo))
        .route(
            "/api/v2/tiendas/{id}/background",
            patch(tiendas::actualizar_background),
        )
        .route(
            "/api/v2/tiendas/{id}/personalizacion",
            patch(tiendas::actualizar_personalizacion),
        )
        .route(
            "/api/v2/tiendas/{id}/contenido",
            patch(tiendas::actualizar_contenido),
        )
        .route("/api/v2/tiendas/{id}/slug", patch(tiendas::actualizar_slug))
        .route(
            "/api/v2/tiendas/{id}",
            get(tiendas::tienda_publica).patch(tiendas::actualizar_datos),
        )
        // ofertas
        .route("/api/v2/vendedores/productos", post(ofertas::publicar))
        .route(
            "/api/v2/vendedores/productos/{id}",
            patch(ofertas::cambiar_precio),
        )
        .route("/api/v2/vendedores/me/ofertas", get(ofertas::mis_ofertas))
        // superficie interna
        .route("/internal/ofertas", get(internal::ofertas_por_ids))
        .route(
            "/internal/ofertas/producto/{producto_id}/activas",
            get(internal::ofertas_activas_producto),
        )
        .route(
            "/internal/ofertas/producto/{producto_id}/empresa/{empresa_id}/activa",
            get(internal::oferta_activa_de_empresa),
        )
        .route(
            "/internal/ofertas/empresa/{empresa_id}/item/{item_id}/asegurar",
            post(internal::asegurar_oferta_empresa),
        )
        .route("/internal/tiendas", get(internal::tiendas_por_ids))
        .route(
            "/internal/tiendas/empresa/{empresa_id}",
            get(internal::tiendas_de_empresa),
        )
        .route(
            "/internal/tiendas/vendedor/{vendedor_id}",
            get(internal::tienda_de_vendedor),
        )
        .route(
            "/internal/tiendas/{id}/asignar-vendedor",
            post(internal::asignar_vendedor),
        )
        .route(
            "/internal/tiendas/{id}/desasignar-vendedor",
            post(internal::desasignar_vendedor),
        )
        .route("/internal/tiendas/{id}", get(internal::tienda_por_id))
        .route(
            "/internal/stores/tenant/exportar",
            post(internal::exportar_tenant),
        )
        .route(
            "/internal/stores/tenant/purgar",
            post(internal::purgar_tenant),
        )
        .merge(resenas::rutas())
        .merge(favoritos::rutas())
        .merge(dead_letters::rutas())
        .fallback(no_encontrado)
        .with_state(state.clone());
    aplicar_capas(router, state)
}

/// Capas en el mismo orden que los interceptores globales de Nest:
/// correlación (más externa) → métricas → envelope → handler.
pub(crate) fn aplicar_capas(router: Router, state: AppState) -> Router {
    router
        .layer(middleware::from_fn(envelope::envelope))
        .layer(middleware::from_fn_with_state(state.clone(), metricas))
        .layer(axum::middleware::from_fn(api_scopes::exigir_scopes))
        .layer(middleware::from_fn_with_state(state, correlacion))
}

/// Equivalente a la cadena global `RolesGuard` → `CapabilityGuard`.
pub(crate) async fn autorizar(
    state: &AppState,
    headers: &HeaderMap,
    roles: &[&str],
    permisos: &[&str],
    capacidades_extra: &[&str],
) -> Result<UsuarioContexto, ApiError> {
    let usuario = UsuarioContexto::desde_headers_o_error(headers)?;
    crate::auth::autorizar(
        &usuario,
        roles,
        permisos,
        capacidades_extra,
        state.capacidades.as_ref(),
    )
    .await?;
    Ok(usuario)
}

async fn health(State(state): State<AppState>) -> Json<crate::metrics::MetricaSalud> {
    Json(state.metrics.salud())
}

async fn ready(State(state): State<AppState>) -> impl IntoResponse {
    let (db_lista, esquema_listo) = match state.db() {
        Ok(db) => (
            db.ping().await,
            db.esquema_migrado(ESQUEMA_VERSION_ESPERADA).await,
        ),
        Err(_) => (false, false),
    };
    let rabbit_listo = match state.rabbit.as_ref() {
        Some(rabbit) => rabbit.disponible().await,
        None => false,
    };
    let listo = db_lista && esquema_listo && rabbit_listo;
    let status = if listo {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(serde_json::json!({
            "listo": listo,
            "checks": {
                "db": db_lista,
                "rabbitmq": rabbit_listo,
                "esquema": esquema_listo
            },
            "esquema_version": ESQUEMA_VERSION_ESPERADA
        })),
    )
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

async fn docs() -> Html<&'static str> {
    Html(DOCS_HTML)
}

async fn docs_json() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        OPENAPI_PUBLICO,
    )
}

async fn no_encontrado() -> Response {
    crate::errors::ApiError::nueva(
        "NO_ENCONTRADO",
        "Ruta no encontrada.",
        StatusCode::NOT_FOUND,
    )
    .into_response()
}

/// Cuerpo JSON con el shape de error de Nest cuando el payload es inválido.
/// Un cuerpo vacío se trata como `null` para que la validación DTO reporte los
/// campos requeridos (igual que el body-parser de Express).
pub struct Cuerpo(pub Value);

impl<S> FromRequest<S> for Cuerpo
where
    S: Send + Sync,
{
    type Rejection = crate::errors::ApiError;

    async fn from_request(request: Request, _state: &S) -> Result<Self, Self::Rejection> {
        let bytes = axum::body::to_bytes(request.into_body(), 1024 * 1024)
            .await
            .map_err(|_| {
                crate::errors::ApiError::nueva(
                    "HTTP_413",
                    "El cuerpo de la peticion excede el limite permitido.",
                    StatusCode::PAYLOAD_TOO_LARGE,
                )
            })?;
        if bytes.is_empty() {
            return Ok(Cuerpo(Value::Null));
        }
        serde_json::from_slice(&bytes).map(Cuerpo).map_err(|_| {
            crate::errors::ApiError::nueva(
                "SOLICITUD_INVALIDA",
                "Peticion invalida.",
                StatusCode::BAD_REQUEST,
            )
        })
    }
}

/// ID de correlación, logs de petición y contexto para RLS.
async fn correlacion(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if !crate::auth::firma_identidad_valida_request(
        request.headers(),
        state.config.identity_signing_key.as_deref(),
        state.config.identidad_firma_obligatoria,
        request.method().as_str(),
        request
            .uri()
            .path_and_query()
            .map(|valor| valor.as_str())
            .unwrap_or("/"),
    ) {
        return crate::errors::ApiError::no_autorizado("Firma de identidad invalida o expirada.")
            .into_response();
    }

    let request_id = request
        .headers()
        .get("x-request-id")
        .and_then(|valor| valor.to_str().ok())
        .map(|valor| valor.trim().to_string())
        .filter(|valor| !valor.is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let usuario = UsuarioContexto::desde_headers(request.headers());
    // Las rutas internas no llevan JWT de usuario, pero deben poder consultar
    // datos cross-tenant bajo RLS: se expresa como claim confiable, igual que
    // `TrazabilidadInterceptor`.
    let interna = clave_interna_valida(request.headers(), state.config.internal_api_key.as_deref());
    let usuario_id = usuario
        .as_ref()
        .map(|u| u.user_id.clone())
        .or_else(|| Some("00000000-0000-0000-0000-000000000000".to_string()));
    let rol = usuario
        .as_ref()
        .map(|u| u.rol.clone())
        .or_else(|| Some(if interna { "super_admin" } else { "anon" }.to_string()));
    let metodo = request.method().as_str().to_string();
    let ruta = request
        .uri()
        .path_and_query()
        .map(|valor| valor.as_str().to_string())
        .unwrap_or_else(|| request.uri().path().to_string());
    let contexto = ContextoCorrelacion {
        request_id: request_id.clone(),
        servicio: state.config.servicio.clone(),
        usuario_id: usuario_id.clone(),
        rol,
        tenant_id: usuario.as_ref().and_then(|u| u.tenant_id.clone()),
        negocio_id: usuario.as_ref().and_then(|u| u.negocio_id.clone()),
    };

    let mut response = ejecutar_con_contexto(contexto, async move {
        crate::logs::info(
            "http",
            crate::campos! {
                "msg": "peticion",
                "metodo": metodo,
                "ruta": ruta,
                "usuario": usuario_id,
            },
        );
        next.run(request).await
    })
    .await;
    if let Ok(valor) = HeaderValue::from_str(&request_id) {
        response.headers_mut().insert("x-request-id", valor);
    }
    response
}

/// Latencia, totales y errores por ruta (mismos nombres que `MetricsService`).
async fn metricas(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let metodo = request.method().as_str().to_string();
    let plantilla = request
        .extensions()
        .get::<MatchedPath>()
        .map(|ruta| ruta.as_str().to_string());
    let inicio = Instant::now();
    let response = next.run(request).await;
    let ruta = plantilla.unwrap_or_else(|| "/_unmatched".to_string());
    state.metrics.registrar_peticion(
        &metodo,
        &ruta,
        response.status().as_u16(),
        inicio.elapsed().as_millis() as u64,
    );
    response
}

/// Construye el estado de pruebas sin depender de infraestructura.
pub fn estado_de_prueba(config: Config) -> AppState {
    AppState::nueva(config.clone(), Metrics::nueva(config.servicio.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn config() -> Config {
        Config::from_pairs([("SERVICIO", "stores-service")]).expect("config")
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

    #[tokio::test]
    async fn debe_responder_ready_sin_base_de_datos() {
        let app = build_router(estado_de_prueba(config()));
        let response = app
            .oneshot(
                HttpRequest::get("/ready")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let valor: serde_json::Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["listo"], false);
    }

    #[tokio::test]
    async fn debe_responder_salud_sin_envelope() {
        let app = build_router(estado_de_prueba(config()));
        let response = app
            .oneshot(
                HttpRequest::get("/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let texto = cuerpo(response).await;
        let valor: serde_json::Value = serde_json::from_str(&texto).expect("json");
        assert_eq!(valor["servicio"], "stores-service");
        assert!(valor["uptime_seg"].is_number());
        assert!(valor.get("data").is_none());
    }

    #[tokio::test]
    async fn debe_exponer_metricas_en_texto_prometheus() {
        let state = estado_de_prueba(config());
        let app = build_router(state.clone());
        let _ = app
            .clone()
            .oneshot(
                HttpRequest::get("/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("health");
        let response = app
            .oneshot(
                HttpRequest::get("/metrics")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("metrics");
        assert_eq!(response.status(), StatusCode::OK);
        let texto = cuerpo(response).await;
        assert!(texto.contains("core_engine_http_requests_total"));
        assert!(texto.contains("ruta=\"/health\""));
    }

    #[tokio::test]
    async fn debe_responder_404_estructurado_en_rutas_desconocidas() {
        let app = build_router(estado_de_prueba(config()));
        let response = app
            .oneshot(
                HttpRequest::get("/api/v2/desconocido")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let valor: serde_json::Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "NO_ENCONTRADO");
    }

    #[tokio::test]
    async fn debe_envolver_las_rutas_publicas_y_propagar_request_id() {
        let state = estado_de_prueba(config());
        let app = aplicar_capas(
            Router::new()
                .route(
                    "/api/v2/prueba",
                    get(|| async { Json(serde_json::json!({ "ok": true })) }),
                )
                .with_state(state.clone()),
            state,
        );
        let response = app
            .oneshot(
                HttpRequest::get("/api/v2/prueba")
                    .header("x-request-id", "req-42")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.headers()["x-request-id"], "req-42");
        let valor: serde_json::Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["data"]["ok"], true);
        assert_eq!(valor["meta"]["path"], "/api/v2/prueba");
        assert_eq!(valor["meta"]["statusCode"], 200);
    }

    #[tokio::test]
    async fn debe_servir_el_openapi_versionado() {
        let app = build_router(estado_de_prueba(config()));
        let response = app
            .oneshot(
                HttpRequest::get("/docs-json")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let valor: serde_json::Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["x-servicio"], "stores-service");
    }
}
