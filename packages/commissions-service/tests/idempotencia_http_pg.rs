//! Idempotencia HTTP compartida en commissions-service contra PostgreSQL real.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use commissions_service::auth::CapacidadesNoDisponible;
use commissions_service::comisiones::ComisionesNoDisponible;
use commissions_service::config::Config;
use commissions_service::db::Db;
use commissions_service::http::build_router;
use commissions_service::liquidaciones::Liquidaciones;
use commissions_service::metrics::Metrics;
use commissions_service::reportes::ReportesNoDisponible;
use commissions_service::state::AppState;
use commissions_service::ventas::VentasNoDisponible;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::sync::Arc;
use tokio::sync::OnceCell;
use tower::ServiceExt;
use uuid::Uuid;

static MIGRACION: OnceCell<()> = OnceCell::const_new();

fn url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL").ok()
}

async fn preparar() -> Option<(Arc<Db>, PgPool)> {
    let url = url()?;
    let pool = PgPool::connect(&url).await.expect("postgres");
    MIGRACION
        .get_or_init(|| async {
            sqlx::raw_sql(include_str!("sql/commissions.sql"))
                .execute(&pool)
                .await
                .expect("migracion commissions");
        })
        .await;
    let db = Arc::new(Db::conectar(&url).await.expect("pool del servicio"));
    Some((db, pool))
}

fn estado(db: Arc<Db>) -> AppState {
    let config = Config::from_pairs([("SERVICIO", "commissions-service")]).expect("config");
    AppState::con_dependencias(
        config,
        Arc::new(Metrics::nueva("commissions-service")),
        Arc::new(ComisionesNoDisponible),
        Arc::new(Liquidaciones::nueva(Arc::clone(&db))),
        Arc::new(VentasNoDisponible),
        Arc::new(ReportesNoDisponible),
        Arc::new(CapacidadesNoDisponible),
    )
    .con_db(db)
}

struct Respuesta {
    status: StatusCode,
    replay: Option<String>,
    body: Value,
}

async fn enviar(
    router: &Router,
    metodo: &str,
    ruta: &str,
    actor: &str,
    clave: Option<&str>,
    body: Option<Value>,
) -> Respuesta {
    let mut constructor = Request::builder()
        .method(metodo)
        .uri(ruta)
        .header("x-user-id", actor)
        .header("x-user-rol", "platform_admin");
    if let Some(clave) = clave {
        constructor = constructor.header("idempotency-key", clave);
    }
    if body.is_some() {
        constructor = constructor.header("content-type", "application/json");
    }
    let cuerpo = body
        .map(|valor| Body::from(valor.to_string()))
        .unwrap_or_else(Body::empty);
    let response: Response = router
        .clone()
        .oneshot(constructor.body(cuerpo).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let replay = response
        .headers()
        .get("idempotency-replayed")
        .and_then(|valor| valor.to_str().ok())
        .map(str::to_string);
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    Respuesta {
        status,
        replay,
        body,
    }
}

#[tokio::test]
async fn debe_aplicar_idempotencia_http_en_commissions() {
    let Some((db, pool)) = preparar().await else {
        return;
    };
    sqlx::query("DELETE FROM commissions.idempotencia_http")
        .execute(&pool)
        .await
        .expect("limpiar idempotencia previa");
    let router = build_router(estado(Arc::clone(&db)));

    let order_id = Uuid::new_v4();
    let vendedor_id = Uuid::new_v4();
    let empresa_id = Uuid::new_v4();
    let tienda_id = Uuid::new_v4();
    let linea = format!("idem-{}", Uuid::new_v4());
    sqlx::query(
        "INSERT INTO commissions.comisiones
           (id, order_id, linea_clave, empresa_id, negocio_id, tienda_id, vendedor_id,
            venta_cents, comision_cents, monto_vendedor_cents, monto_empresario_cents,
            participacion_empresa_cents, cantidad, estado, creado_en)
         VALUES (gen_random_uuid(), $1, $2, $3, NULL, $4, $5,
                 115000, 12000, 10500, 1500, 0, 1, 'acreditada', '1990-01-10')",
    )
    .bind(order_id)
    .bind(&linea)
    .bind(empresa_id)
    .bind(tienda_id)
    .bind(vendedor_id)
    .execute(&pool)
    .await
    .expect("comision 1990");

    let actor_a = Uuid::new_v4().to_string();
    let actor_b = Uuid::new_v4().to_string();
    let actor_c = Uuid::new_v4().to_string();
    let ruta_corte = "/api/v2/admin/liquidaciones/corte?inicio=1990-01-01&fin=1990-01-31";

    let sin_clave = enviar(&router, "POST", ruta_corte, &actor_a, None, None).await;
    assert_eq!(sin_clave.status, StatusCode::BAD_REQUEST);
    assert_eq!(sin_clave.body["codigo"], "IDEMPOTENCIA_REQUERIDA");

    let clave = "corte-idempotente-1";
    let primera = enviar(&router, "POST", ruta_corte, &actor_a, Some(clave), None).await;
    assert_eq!(primera.status, StatusCode::CREATED, "{:?}", primera.body);
    assert!(primera.replay.is_none());
    let liquidacion_id = primera.body["data"][0]["id"]
        .as_str()
        .expect("liquidacion creada")
        .to_string();
    let filas: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM commissions.liquidaciones WHERE vendedor_id = $1",
    )
    .bind(vendedor_id)
    .fetch_one(&pool)
    .await
    .expect("liquidaciones");
    assert_eq!(filas, 1);

    let segunda = enviar(&router, "POST", ruta_corte, &actor_a, Some(clave), None).await;
    assert_eq!(segunda.status, StatusCode::CREATED);
    assert_eq!(segunda.replay.as_deref(), Some("true"));
    assert_eq!(segunda.body["data"][0]["id"], liquidacion_id);
    let filas: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM commissions.liquidaciones WHERE vendedor_id = $1",
    )
    .bind(vendedor_id)
    .fetch_one(&pool)
    .await
    .expect("liquidaciones tras replay");
    assert_eq!(filas, 1);

    // Misma clave con otra query (otra ruta lógica) -> 422.
    let reutilizada = enviar(
        &router,
        "POST",
        "/api/v2/admin/liquidaciones/corte?inicio=1990-02-01&fin=1990-02-28",
        &actor_a,
        Some(clave),
        None,
    )
    .await;
    assert_eq!(reutilizada.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reutilizada.body["codigo"], "IDEMPOTENCIA_CLAVE_REUTILIZADA");

    // Error no cacheado: 404 con la clave no impide corregir y reintentar.
    let clave_error = "pagar-error-idem-1";
    let inexistente = Uuid::new_v4();
    let error = enviar(
        &router,
        "POST",
        &format!("/api/v2/admin/liquidaciones/{inexistente}/pagar"),
        &actor_a,
        Some(clave_error),
        None,
    )
    .await;
    assert_eq!(error.status, StatusCode::NOT_FOUND);
    let pagada = enviar(
        &router,
        "POST",
        &format!("/api/v2/admin/liquidaciones/{liquidacion_id}/pagar"),
        &actor_a,
        Some(clave_error),
        None,
    )
    .await;
    assert_eq!(pagada.status, StatusCode::CREATED, "{:?}", pagada.body);
    assert_eq!(pagada.body["data"]["estado"], "pagada");
    assert!(pagada.replay.is_none());

    // Aislamiento por actor: misma clave de otro actor no colisiona.
    let ruta_actor = "/api/v2/admin/liquidaciones/corte?inicio=1990-03-01&fin=1990-03-31";
    let clave_actor = "corte-actores-1";
    let actor_b_resp = enviar(
        &router,
        "POST",
        ruta_actor,
        &actor_b,
        Some(clave_actor),
        None,
    )
    .await;
    assert_eq!(actor_b_resp.status, StatusCode::CREATED);
    let actor_a_resp = enviar(
        &router,
        "POST",
        ruta_actor,
        &actor_a,
        Some(clave_actor),
        None,
    )
    .await;
    assert_eq!(actor_a_resp.status, StatusCode::CREATED);
    assert!(actor_a_resp.replay.is_none());
    let filas_actor: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM commissions.idempotencia_http WHERE clave = $1",
    )
    .bind(clave_actor)
    .fetch_one(&pool)
    .await
    .expect("filas actor");
    assert_eq!(filas_actor, 2);

    // En proceso -> 409 sin ejecutar handler.
    sqlx::query(
        "INSERT INTO commissions.idempotencia_http
           (actor_id, clave, metodo, ruta, request_hash, estado)
         VALUES ($1, 'corte-en-proceso-1', 'POST',
                 '/api/v2/admin/liquidaciones/corte?inicio=1990-04-01&fin=1990-04-30',
                 'hash', 'en_proceso')",
    )
    .bind(&actor_c)
    .execute(&pool)
    .await
    .expect("en proceso");
    let en_proceso = enviar(
        &router,
        "POST",
        "/api/v2/admin/liquidaciones/corte?inicio=1990-04-01&fin=1990-04-30",
        &actor_c,
        Some("corte-en-proceso-1"),
        None,
    )
    .await;
    assert_eq!(en_proceso.status, StatusCode::CONFLICT);
    assert_eq!(en_proceso.body["codigo"], "IDEMPOTENCIA_EN_PROCESO");

    // Limpieza de respuestas vencidas.
    sqlx::query(
        "INSERT INTO commissions.idempotencia_http
           (actor_id, clave, metodo, ruta, request_hash, estado, status, content_type,
            respuesta, creado_en, completado_en)
         VALUES ($1, 'corte-vencido-1', 'POST', '/api/v2/admin/liquidaciones/corte',
                 'hash', 'completada', 201, 'application/json', $2::bytea,
                 NOW() - INTERVAL '8 days', NOW() - INTERVAL '8 days')",
    )
    .bind(&actor_a)
    .bind(json!([{"ok": true}]).to_string())
    .execute(&pool)
    .await
    .expect("vencida");
    let limpiadas = idempotencia_http::Idempotencia::nueva(Arc::clone(&db), "commissions-service")
        .limpiar()
        .await
        .expect("limpiar");
    assert!(limpiadas >= 1);
    let vencida: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM commissions.idempotencia_http WHERE clave = 'corte-vencido-1'",
    )
    .fetch_one(&pool)
    .await
    .expect("vencida");
    assert_eq!(vencida, 0);
}
