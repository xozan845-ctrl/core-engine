//! Router HTTP, envelope, correlación y métricas.

pub mod envelope;
pub mod storage;

use crate::auth::UsuarioContexto;
use crate::campos;
use crate::config::Config;
use crate::logs::{ejecutar_con_contexto, ContextoCorrelacion};
use crate::metrics::Metrics;
use crate::state::AppState;
use axum::extract::{FromRequest, MatchedPath, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde_json::Value;
use std::time::Instant;
use uuid::Uuid;

const OPENAPI_PUBLICO: &str =
    include_str!("../../../../docs/openapi/storage-service/public.openapi.json");

const DOCS_HTML: &str = r#"<!doctype html>
<html lang="es">
  <head>
    <meta charset="utf-8" />
    <title>Core Engine · storage-service</title>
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
        .route(
            "/api/v2/storage/bucket",
            get(storage::estado_bucket).post(storage::configurar_bucket),
        )
        .route("/api/v2/storage/subidas", post(storage::solicitar_subida))
        .route(
            "/api/v2/storage/objetos/{id}/confirmar",
            post(storage::confirmar),
        )
        .route("/api/v2/storage/objetos", get(storage::listar_objetos))
        .route("/api/v2/storage/objetos/{id}", get(storage::detalle_objeto))
        .route(
            "/api/v2/storage/objetos/{id}/descarga",
            get(storage::descarga_objeto),
        )
        .route(
            "/api/v2/storage/objetos/{id}",
            delete(storage::eliminar_objeto),
        )
        .route(
            "/api/v2/storage/public/objetos/{id}",
            get(storage::publico).head(storage::publico_head),
        )
        .route("/api/v2/admin/storage/tenants", get(storage::admin_listar))
        .route(
            "/api/v2/admin/storage/tenants/{tenant_id}",
            get(storage::admin_estado).patch(storage::admin_actualizar),
        )
        .route(
            "/api/v2/admin/storage/tenants/{tenant_id}/recalcular",
            post(storage::admin_recalcular),
        )
        .route(
            "/internal/storage/tenants/{tenant_id}",
            get(storage::interno_estado),
        )
        .route(
            "/internal/storage/tenants/{tenant_id}/recalcular",
            post(storage::interno_recalcular),
        )
        .route(
            "/internal/storage/objetos/{id}",
            get(storage::interno_objeto),
        )
        .route(
            "/internal/storage/tenant/purgar",
            post(storage::interno_purgar_tenant),
        )
        .route(
            "/internal/storage/tenant/exportar",
            post(storage::interno_exportar_tenant),
        )
        .route("/internal/storage/objetos", post(storage::interno_subir))
        .route(
            "/internal/storage/objetos/{id}/contenido",
            get(storage::interno_contenido),
        )
        .fallback(no_encontrado)
        .with_state(state.clone());
    aplicar_capas(router, state)
}

pub(crate) fn aplicar_capas(router: Router, state: AppState) -> Router {
    router
        .layer(middleware::from_fn(envelope::envelope))
        .layer(middleware::from_fn_with_state(state.clone(), metricas))
        .layer(axum::middleware::from_fn(api_scopes::exigir_scopes))
        .layer(middleware::from_fn_with_state(state, correlacion))
}

async fn health(State(state): State<AppState>) -> Json<crate::metrics::MetricaSalud> {
    Json(state.metrics.salud())
}

async fn ready(State(state): State<AppState>) -> impl IntoResponse {
    let (db_lista, esquema_listo) = match state.buckets() {
        Ok(buckets) => (
            buckets.db().ping().await,
            buckets.db().esquema_migrado(ESQUEMA_VERSION_ESPERADA).await,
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

pub struct Cuerpo(pub Value);

impl<S> FromRequest<S> for Cuerpo
where
    S: Send + Sync,
{
    type Rejection = crate::errors::ApiError;

    async fn from_request(request: Request, _state: &S) -> Result<Self, Self::Rejection> {
        let bytes = axum::body::to_bytes(request.into_body(), 100 * 1024)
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
    let ruta_actual = request.uri().path();
    let interna = ruta_actual.starts_with("/internal/")
        && state
            .config
            .internal_api_key
            .as_deref()
            .is_some_and(|esperada| {
                !esperada.is_empty()
                    && request
                        .headers()
                        .get("x-internal-key")
                        .and_then(|valor| valor.to_str().ok())
                        .is_some_and(|clave| clave == esperada)
            });
    let usuario_id = usuario
        .as_ref()
        .map(|u| u.user_id.clone())
        .or_else(|| Some("00000000-0000-0000-0000-000000000000".to_string()));
    let rol_ctx = usuario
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
        rol: rol_ctx.clone(),
        tenant_id: usuario.as_ref().and_then(|u| u.tenant_id.clone()),
        negocio_id: None,
    };
    let mut response = ejecutar_con_contexto(contexto, async move {
        crate::logs::info(
            "http",
            campos! {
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

pub fn estado_de_prueba(config: Config) -> AppState {
    AppState::nueva(config.clone(), Metrics::nueva(config.servicio.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn config() -> Config {
        Config::from_pairs([("SERVICIO", "storage-service")]).expect("config")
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
        assert!(texto.contains("storage-service"));
        assert!(!texto.contains("\"data\""));
    }

    #[tokio::test]
    async fn debe_responder_metrics_y_docs() {
        let app = build_router(estado_de_prueba(config()));
        let metrics = app
            .clone()
            .oneshot(
                HttpRequest::get("/metrics")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(metrics.status(), StatusCode::OK);
        assert!(cuerpo(metrics)
            .await
            .contains("core_engine_http_requests_total"));

        let docs = app
            .oneshot(
                HttpRequest::get("/docs")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(docs.status(), StatusCode::OK);
        assert!(cuerpo(docs).await.contains("swagger-ui"));
    }

    #[tokio::test]
    async fn debe_fallar_cerrado_sin_servicios_de_almacenamiento() {
        let app = build_router(estado_de_prueba(config()));
        let response = app
            .oneshot(
                HttpRequest::get("/api/v2/storage/bucket")
                    .header("x-user-id", "u-1")
                    .header("x-user-rol", "empresario")
                    .header("x-tenant", "11111111-1111-4111-8111-111111111111")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    }
}
