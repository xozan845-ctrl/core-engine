//! Idempotencia HTTP compartida en finance-service contra PostgreSQL real.
//!
//! Cubre la cabecera obligatoria en POST críticos, replay, clave reutilizada,
//! aislamiento por actor, errores no cacheados, solicitud en proceso, rutas
//! opcionales y limpieza de registros vencidos.

#[allow(dead_code)]
mod aislamiento {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test-support/aislamiento.rs"
    ));
}
use aislamiento::preparar_rls;

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use finance_service::auth::{CapacidadActiva, Capacidades};
use finance_service::comercio::Comercio;
use finance_service::config::Config;
use finance_service::contabilidad::Contabilidad;
use finance_service::db::Db;
use finance_service::facturacion::{Facturacion, SinOrdenes};
use finance_service::finanzas::alertas::Alertas;
use finance_service::finanzas::kpis::{Kpis, SinVendedores};
use finance_service::finanzas::proyecciones::Proyecciones;
use finance_service::http::build_router;
use finance_service::metrics::Metrics;
use finance_service::outbox::Outbox;
use finance_service::state::AppState;
use finance_service::tributacion::Tributacion;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

struct CapacidadesActivas;

#[async_trait]
impl Capacidades for CapacidadesActivas {
    async fn activas(
        &self,
        empresa_id: &str,
        requeridas: &[&str],
    ) -> Result<Vec<CapacidadActiva>, ()> {
        Ok(requeridas
            .iter()
            .map(|capacidad| CapacidadActiva {
                empresa_id: empresa_id.to_string(),
                capacidad_codigo: (*capacidad).to_string(),
                activo: true,
            })
            .collect())
    }
}

fn estado_finanzas(db: Arc<Db>) -> AppState {
    let config = Config::from_pairs([
        ("SERVICIO", "finance-service"),
        ("INTERNAL_API_KEY_FINANCE", "clave-interna"),
        ("OUTBOX_TABLA", "finance.outbox"),
    ])
    .expect("config");
    let metrics = Arc::new(Metrics::nueva("finance-service"));
    let outbox = Outbox::nueva(config.outbox_tabla.clone());
    let contabilidad = Arc::new(Contabilidad::nueva(Arc::clone(&db), outbox.clone()));
    let tributacion = Arc::new(Tributacion::nueva(
        Arc::clone(&db),
        outbox.clone(),
        Arc::clone(&contabilidad),
    ));
    let facturacion = Arc::new(Facturacion::nueva(
        Arc::clone(&db),
        outbox,
        Arc::clone(&contabilidad),
        Arc::new(SinOrdenes),
        false,
    ));
    let comercio = Arc::new(Comercio::nuevo(Arc::clone(&db)));
    let proyecciones = Arc::new(Proyecciones::nueva(Arc::clone(&db)));
    let kpis = Arc::new(Kpis::nueva(Arc::clone(&db), Arc::new(SinVendedores)));
    let alertas = Arc::new(Alertas::nueva(
        Arc::clone(&kpis),
        Arc::clone(&proyecciones),
        Arc::clone(&db),
    ));
    AppState::nueva(config, Metrics::nueva("finance-service"))
        .con_capacidades(Arc::new(CapacidadesActivas))
        .con_servicios(
            comercio,
            contabilidad,
            tributacion,
            facturacion,
            proyecciones,
            kpis,
            alertas,
            metrics,
        )
}

struct Respuesta {
    status: StatusCode,
    replay: Option<String>,
    body: Value,
}

#[allow(clippy::too_many_arguments)]
async fn enviar(
    router: &Router,
    metodo: &str,
    ruta: &str,
    actor: &str,
    rol: &str,
    tenant: Option<&str>,
    clave: Option<&str>,
    body: Option<Value>,
) -> Respuesta {
    let mut constructor = Request::builder()
        .method(metodo)
        .uri(ruta)
        .header("x-user-id", actor)
        .header("x-user-rol", rol);
    if let Some(tenant) = tenant {
        constructor = constructor.header("x-tenant", tenant);
    }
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
async fn debe_aplicar_idempotencia_http_en_finance() {
    let Some(url) = std::env::var("TEST_DATABASE_URL").ok() else {
        return;
    };
    let (owner_url, rls_url) =
        preparar_rls(&url, "idem_test_finance", "idem_test_finance_pw").await;
    let owner = sqlx::PgPool::connect(&owner_url).await.expect("owner db");
    let db = Arc::new(Db::conectar(&rls_url).await.expect("db rls"));
    let router = build_router(estado_finanzas(Arc::clone(&db)));

    let actor_a = Uuid::new_v4().to_string();
    let actor_b = Uuid::new_v4().to_string();
    let actor_c = Uuid::new_v4().to_string();
    let numero = (Uuid::new_v4().as_u128() % 9_000_000_000) + 1_000_000_000;
    let codigo = format!("9.9.{numero}");
    let cuerpo = json!({
        "codigo": codigo,
        "nombre": "Cuenta idempotente",
        "tipo": "ACTIVO",
        "naturaleza": "DEUDORA"
    });

    // POST crítico sin Idempotency-Key: rechazo antes de ejecutar el handler.
    let sin_clave = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_a,
        "super_admin",
        None,
        None,
        Some(cuerpo.clone()),
    )
    .await;
    assert_eq!(sin_clave.status, StatusCode::BAD_REQUEST);
    assert_eq!(sin_clave.body["codigo"], "IDEMPOTENCIA_REQUERIDA");
    let cuentas: i64 =
        sqlx::query_scalar("SELECT COUNT(*)::bigint FROM finance.plan_cuentas WHERE codigo = $1")
            .bind(&codigo)
            .fetch_one(&owner)
            .await
            .expect("contar cuentas");
    assert_eq!(cuentas, 0);

    // Clave inválida (fuera de 8..255).
    let clave_corta = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_a,
        "super_admin",
        None,
        Some("corta"),
        Some(cuerpo.clone()),
    )
    .await;
    assert_eq!(clave_corta.status, StatusCode::BAD_REQUEST);
    assert_eq!(clave_corta.body["codigo"], "IDEMPOTENCIA_INVALIDA");

    let clave = "cuenta-idempotente-1";
    let primera = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_a,
        "super_admin",
        None,
        Some(clave),
        Some(cuerpo.clone()),
    )
    .await;
    assert!(primera.status.is_success(), "primera: {:?}", primera.body);
    assert!(primera.replay.is_none());
    assert_eq!(primera.body["data"]["codigo"], codigo);

    let segunda = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_a,
        "super_admin",
        None,
        Some(clave),
        Some(cuerpo.clone()),
    )
    .await;
    assert_eq!(segunda.status, primera.status);
    assert_eq!(segunda.replay.as_deref(), Some("true"));
    assert_eq!(segunda.body["data"]["codigo"], codigo);
    let cuentas: i64 =
        sqlx::query_scalar("SELECT COUNT(*)::bigint FROM finance.plan_cuentas WHERE codigo = $1")
            .bind(&codigo)
            .fetch_one(&owner)
            .await
            .expect("contar cuentas tras replay");
    assert_eq!(cuentas, 1);

    // Misma clave con otro cuerpo -> 422.
    let otro_cuerpo = json!({
        "codigo": codigo,
        "nombre": "Otro nombre",
        "tipo": "ACTIVO",
        "naturaleza": "DEUDORA"
    });
    let reutilizada = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_a,
        "super_admin",
        None,
        Some(clave),
        Some(otro_cuerpo),
    )
    .await;
    assert_eq!(reutilizada.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reutilizada.body["codigo"], "IDEMPOTENCIA_CLAVE_REUTILIZADA");

    // Un error de validación no se cachea: la clave puede reutilizarse.
    let clave_error = "cuenta-error-idem-1";
    let invalida = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_a,
        "super_admin",
        None,
        Some(clave_error),
        Some(json!({
            "codigo": format!("9.8.{numero}"),
            "nombre": "Cuenta inválida",
            "tipo": "MALO",
            "naturaleza": "DEUDORA"
        })),
    )
    .await;
    assert_eq!(invalida.status, StatusCode::BAD_REQUEST);
    let corregida = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_a,
        "super_admin",
        None,
        Some(clave_error),
        Some(json!({
            "codigo": format!("9.8.{numero}"),
            "nombre": "Cuenta corregida",
            "tipo": "ACTIVO",
            "naturaleza": "DEUDORA"
        })),
    )
    .await;
    assert!(
        corregida.status.is_success(),
        "corregida: {:?}",
        corregida.body
    );
    assert!(corregida.replay.is_none());

    // Aislamiento por actor: la misma clave de otro actor no colisiona y cada
    // uno ejecuta su propia intención.
    let clave_actor = "cuenta-actores-1";
    let actor_b_resp = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_b,
        "super_admin",
        None,
        Some(clave_actor),
        Some(json!({
            "codigo": format!("9.7.{numero}"),
            "nombre": "Cuenta actor B",
            "tipo": "ACTIVO",
            "naturaleza": "DEUDORA"
        })),
    )
    .await;
    assert!(
        actor_b_resp.status.is_success(),
        "actor B: {:?}",
        actor_b_resp.body
    );
    let actor_a_resp = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_a,
        "super_admin",
        None,
        Some(clave_actor),
        Some(json!({
            "codigo": format!("9.6.{numero}"),
            "nombre": "Cuenta actor A",
            "tipo": "ACTIVO",
            "naturaleza": "DEUDORA"
        })),
    )
    .await;
    assert!(
        actor_a_resp.status.is_success(),
        "actor A: {:?}",
        actor_a_resp.body
    );
    assert!(actor_a_resp.replay.is_none());
    let filas_actor: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM finance.idempotencia_http WHERE clave = $1",
    )
    .bind(clave_actor)
    .fetch_one(&owner)
    .await
    .expect("filas actor");
    assert_eq!(filas_actor, 2);

    // Solicitud concurrente/en proceso -> 409 sin ejecutar el handler.
    sqlx::query(
        "INSERT INTO finance.idempotencia_http
           (actor_id, clave, metodo, ruta, request_hash, estado)
         VALUES ($1, 'cuenta-en-proceso-1', 'POST', '/api/v2/finanzas/cuentas', 'hash', 'en_proceso')",
    )
    .bind(&actor_c)
    .execute(&owner)
    .await
    .expect("fila en_proceso");
    let en_proceso = enviar(
        &router,
        "POST",
        "/api/v2/finanzas/cuentas",
        &actor_c,
        "super_admin",
        None,
        Some("cuenta-en-proceso-1"),
        Some(json!({
            "codigo": format!("9.5.{numero}"),
            "nombre": "En proceso",
            "tipo": "ACTIVO",
            "naturaleza": "DEUDORA"
        })),
    )
    .await;
    assert_eq!(en_proceso.status, StatusCode::CONFLICT);
    assert_eq!(en_proceso.body["codigo"], "IDEMPOTENCIA_EN_PROCESO");

    // Mutación no crítica: opcional sin clave y replay si se envía.
    let tenant = Uuid::new_v4().to_string();
    let proveedor = json!({"name": "Proveedor idempotente"});
    let opcional_sin_clave = enviar(
        &router,
        "POST",
        "/api/v2/comercio/proveedores",
        &actor_a,
        "empresario",
        Some(&tenant),
        None,
        Some(proveedor.clone()),
    )
    .await;
    assert!(
        opcional_sin_clave.status.is_success(),
        "opcional sin clave: {:?}",
        opcional_sin_clave.body
    );
    let opcional_clave = "proveedor-idempotente-1";
    let primera_opcional = enviar(
        &router,
        "POST",
        "/api/v2/comercio/proveedores",
        &actor_a,
        "empresario",
        Some(&tenant),
        Some(opcional_clave),
        Some(proveedor.clone()),
    )
    .await;
    assert!(
        primera_opcional.status.is_success(),
        "opcional primera: {:?}",
        primera_opcional.body
    );
    let segunda_opcional = enviar(
        &router,
        "POST",
        "/api/v2/comercio/proveedores",
        &actor_a,
        "empresario",
        Some(&tenant),
        Some(opcional_clave),
        Some(proveedor),
    )
    .await;
    assert!(segunda_opcional.status.is_success());
    assert_eq!(segunda_opcional.replay.as_deref(), Some("true"));
    let proveedores: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM finance.workspace_registros
          WHERE recurso = 'proveedores' AND tenant_id = $1::uuid",
    )
    .bind(&tenant)
    .fetch_one(&owner)
    .await
    .expect("proveedores");
    assert_eq!(proveedores, 2);

    // Limpieza de respuestas vencidas (> 7 días).
    sqlx::query(
        "INSERT INTO finance.idempotencia_http
           (actor_id, clave, metodo, ruta, request_hash, estado, status, content_type,
            respuesta, creado_en, completado_en)
         VALUES ($1, 'cuenta-vencida-1', 'POST', '/api/v2/finanzas/cuentas', 'hash',
                 'completada', 200, 'application/json', '{}'::bytea,
                 NOW() - INTERVAL '8 days', NOW() - INTERVAL '8 days')",
    )
    .bind(&actor_a)
    .execute(&owner)
    .await
    .expect("fila vencida");
    let limpiadas = idempotencia_http::Idempotencia::nueva(Arc::clone(&db), "finance-service")
        .limpiar()
        .await
        .expect("limpiar");
    assert!(limpiadas >= 1);
    let vencida: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM finance.idempotencia_http WHERE clave = 'cuenta-vencida-1'",
    )
    .fetch_one(&owner)
    .await
    .expect("vencida");
    assert_eq!(vencida, 0);
}
