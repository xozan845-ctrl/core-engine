//! Pruebas HTTP de autorización, validación y envelope (sin infraestructura).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use orders_service::config::Config;
use orders_service::http::{build_router, estado_de_prueba};
use orders_service::metrics::Metrics;
use orders_service::state::AppState;
use serde_json::Value;
use tower::ServiceExt;
use uuid::Uuid;

fn clave() -> String {
    format!("test-{}", Uuid::new_v4())
}

fn config() -> Config {
    Config::from_pairs([
        ("SERVICIO", "orders-service"),
        ("INTERNAL_API_KEY_ORDERS", "clave-interna"),
    ])
    .expect("config")
}

fn app() -> axum::Router {
    build_router(estado_de_prueba(config()))
}

async fn cuerpo(response: axum::response::Response) -> String {
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    String::from_utf8(bytes.to_vec()).expect("utf8")
}

fn comprador() -> [(&'static str, &'static str); 3] {
    [
        ("x-user-id", "33333333-3333-3333-3333-333333333333"),
        ("x-user-rol", "comprador"),
        ("x-user-email", "comprador@test.dev"),
    ]
}

fn vendedor() -> [(&'static str, &'static str); 4] {
    [
        ("x-user-id", "22222222-2222-2222-2222-222222222222"),
        ("x-user-rol", "vendedor"),
        ("x-user-email", "vendedor@test.dev"),
        ("x-tenant", "11111111-1111-1111-1111-111111111111"),
    ]
}

#[tokio::test]
async fn debe_denegar_una_ruta_admin_a_un_comprador() {
    __core_engine_en_contexto(async {
        let mut request = Request::get("/api/v2/orders/admin/todas");
        for (clave, valor) in comprador() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "ACCESO_DENEGADO");
    })
    .await
}

#[tokio::test]
async fn debe_denegar_las_rutas_de_vendedor_a_un_comprador() {
    __core_engine_en_contexto(async {
        for ruta in ["/api/v2/orders/cotizaciones", "/api/v2/orders/vendedor"] {
            let mut request = Request::post(ruta)
                .header("content-type", "application/json")
                .header("idempotency-key", clave());
            for (clave, valor) in comprador() {
                request = request.header(clave, valor);
            }
            let response = app()
                .oneshot(request.body(Body::from("{}")).expect("request"))
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::FORBIDDEN, "{ruta}");
        }
    })
    .await
}

#[tokio::test]
async fn debe_exigir_idempotency_key_en_post_critico() {
    __core_engine_en_contexto(async {
        let mut request =
            Request::post("/api/v2/orders").header("content-type", "application/json");
        for (clave, valor) in comprador() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(request.body(Body::from("{}")).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "IDEMPOTENCIA_REQUERIDA");
    })
    .await
}

#[tokio::test]
async fn debe_validar_la_cotizacion_antes_de_dependencias() {
    __core_engine_en_contexto(async {

        let mut request =
            Request::post("/api/v2/orders/cotizaciones")
            .header("content-type", "application/json")
            .header("idempotency-key", clave());
        for (clave, valor) in vendedor() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(
                request
                    .body(Body::from(
                        r#"{"items":[{"oferta_id":"44444444-4444-4444-4444-444444444444","cantidad":1}]}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "VALIDACION");
        assert_eq!(valor["detalles"][0]["campo"], "cliente_parte_id");

        })
        .await
}

#[tokio::test]
async fn debe_validar_la_venta_de_vendedor_antes_de_dependencias() {
    __core_engine_en_contexto(async {

        let mut request =
            Request::post("/api/v2/orders/vendedor")
            .header("content-type", "application/json")
            .header("idempotency-key", clave());
        for (clave, valor) in vendedor() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(
                request
                    .body(Body::from(
                        r#"{"items":[{"oferta_id":"44444444-4444-4444-4444-444444444444","cantidad":0}]}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "VALIDACION");

        })
        .await
}

#[tokio::test]
async fn debe_validar_el_cuerpo_antes_de_tocar_dependencias() {
    __core_engine_en_contexto(async {
        let mut request = Request::post("/api/v2/orders")
            .header("content-type", "application/json")
            .header("idempotency-key", clave());
        for (clave, valor) in comprador() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(
                request
                    .body(Body::from(r#"{"tipo_orden":"otro"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "VALIDACION");
        assert!(valor.get("meta").is_none());
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_el_carrito_sin_contexto() {
    __core_engine_en_contexto(async {
        let response = app()
            .oneshot(
                Request::get("/api/v2/carrito")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    })
    .await
}

#[tokio::test]
async fn debe_exigir_la_clave_interna_en_las_rutas_internas() {
    __core_engine_en_contexto(async {
        let response = app()
            .oneshot(
                Request::get("/internal/orders")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "ACCESO_DENEGADO");
    })
    .await
}

#[tokio::test]
async fn debe_validar_la_clave_interna_y_el_estado_requerido() {
    __core_engine_en_contexto(async {
        let response = app()
            .oneshot(
                Request::post("/internal/orders/123e4567-e89b-12d3-a456-426614174000/transicion")
                    .header("x-internal-key", "clave-interna")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "NO_ENCONTRADO");
    })
    .await
}

#[tokio::test]
async fn debe_envolver_las_respuestas_publicas() {
    __core_engine_en_contexto(async {
        let state = AppState::nueva(config(), Metrics::nueva("orders-service"));
        let router = orders_service::http::aplicar_capas(
            axum::Router::new()
                .route(
                    "/api/v2/prueba",
                    axum::routing::get(|| async { axum::Json(serde_json::json!({"ok": true})) }),
                )
                .with_state(state.clone()),
            state,
        );
        let response = router
            .oneshot(
                Request::get("/api/v2/prueba")
                    .header("x-request-id", "req-42")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.headers()["x-request-id"], "req-42");
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["data"]["ok"], true);
        assert_eq!(valor["meta"]["path"], "/api/v2/prueba");
        assert_eq!(valor["meta"]["statusCode"], 200);
    })
    .await
}

fn empresario() -> [(&'static str, &'static str); 4] {
    [
        ("x-user-id", "11111111-1111-1111-1111-111111111111"),
        ("x-user-rol", "empresario"),
        ("x-user-email", "empresa@test.dev"),
        ("x-tenant", "11111111-1111-1111-1111-111111111111"),
    ]
}

#[tokio::test]
async fn debe_denegar_la_venta_de_empresa_a_un_vendedor() {
    __core_engine_en_contexto(async {
        let mut request = Request::post("/api/v2/orders/empresa")
            .header("content-type", "application/json")
            .header("idempotency-key", clave());
        for (clave, valor) in vendedor() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(request.body(Body::from("{}")).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    })
    .await
}

#[tokio::test]
async fn debe_validar_la_venta_de_empresa_antes_de_dependencias() {
    __core_engine_en_contexto(async {
        let mut request = Request::post("/api/v2/orders/empresa")
            .header("content-type", "application/json")
            .header("idempotency-key", clave());
        for (clave, valor) in empresario() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(
                request
                    .body(Body::from(r#"{"items":[]}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "VALIDACION");
        assert_eq!(valor["detalles"][0]["campo"], "items");
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_descuento_invalido_en_venta_de_empresa() {
    __core_engine_en_contexto(async {

        let mut request =
            Request::post("/api/v2/orders/empresa")
            .header("content-type", "application/json")
            .header("idempotency-key", clave());
        for (clave, valor) in empresario() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(
                request
                    .body(Body::from(
                        r#"{"descuento_porcentaje":150,"items":[{"item_id":"44444444-4444-4444-4444-444444444444","cantidad":1}]}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["detalles"][0]["campo"], "descuento_porcentaje");

        })
        .await
}

#[tokio::test]
async fn debe_validar_notas_y_fecha_en_venta_de_empresa() {
    __core_engine_en_contexto(async {

        let mut request =
            Request::post("/api/v2/orders/empresa")
            .header("content-type", "application/json")
            .header("idempotency-key", clave());
        for (clave, valor) in empresario() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(
                request
                    .body(Body::from(
                        r#"{"fecha":"2026-13-40","items":[{"item_id":"44444444-4444-4444-4444-444444444444","cantidad":1}]}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["detalles"][0]["campo"], "fecha");

        let notas = "x".repeat(1001);
        let mut request =
            Request::post("/api/v2/orders/empresa")
            .header("content-type", "application/json")
            .header("idempotency-key", clave());
        for (clave, valor) in empresario() {
            request = request.header(clave, valor);
        }
        let response = app()
            .oneshot(
                request
                    .body(Body::from(
                        serde_json::json!({
                            "notas": notas,
                            "items": [{"item_id": "44444444-4444-4444-4444-444444444444", "cantidad": 1}]
                        })
                        .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let valor: Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["detalles"][0]["campo"], "notas");

        })
        .await
}

fn __core_engine_contexto_pruebas() -> orders_service::logs::ContextoCorrelacion {
    orders_service::logs::ContextoCorrelacion {
        request_id: "pruebas".to_string(),
        servicio: "pruebas".to_string(),
        usuario_id: Some("00000000-0000-0000-0000-000000000000".to_string()),
        rol: Some("super_admin".to_string()),
        tenant_id: None,
        negocio_id: None,
    }
}

async fn __core_engine_en_contexto<F, T>(futuro: F) -> T
where
    F: std::future::Future<Output = T>,
{
    orders_service::logs::ejecutar_con_contexto(__core_engine_contexto_pruebas(), futuro).await
}
