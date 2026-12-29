//! Integración PostgreSQL + HTTP del parking durable de mensajes muertos (R-AR-4).

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use orders_service::config::Config;
use orders_service::db::Db;
use orders_service::dead_letters::DeadLetters;
use orders_service::http::{build_router, estado_de_prueba};
use orders_service::metrics::Metrics;
use orders_service::rabbit::{MensajeMuerto, Rabbit};
use serde_json::json;
use std::sync::Arc;
use tower::ServiceExt;
use uuid::Uuid;

static DB_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const DDL: &str = r#"
CREATE TABLE IF NOT EXISTS orders.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_audit_dead_letters_pendientes
  ON orders.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
"#;

fn config() -> Config {
    Config::from_pairs([
        ("SERVICIO", "orders-service"),
        ("INTERNAL_API_KEY_ORDERS", "clave-interna"),
    ])
    .expect("config")
}

async fn enviar_interno(app: &axum::Router, method: &str, uri: &str) -> (StatusCode, String) {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("x-internal-key", "clave-interna")
        .body(Body::empty())
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("body")
        .to_bytes();
    (status, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn debe_proteger_el_endpoint_interno_y_validar_filtros() {
    let app = build_router(estado_de_prueba(config()));
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/internal/orders/dead-letters")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN);

    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/internal/orders/dead-letters?estado=invalido")
                .header("x-internal-key", "clave-interna")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let response = app
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/internal/orders/dead-letters/no-es-uuid")
                .header("x-internal-key", "clave-interna")
                .body(Body::empty())
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn debe_aparcar_inspeccionar_y_reprocesar_de_forma_idempotente() {
    let Some(url) = std::env::var("TEST_DATABASE_URL").ok() else {
        return;
    };
    let _guard = DB_LOCK.lock().await;
    let pool = sqlx::PgPool::connect(&url).await.expect("postgres");
    let _ = sqlx::query("CREATE SCHEMA IF NOT EXISTS orders")
        .execute(&pool)
        .await;
    let mut tx = pool.begin().await.expect("tx ddl");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('dead_letters_pg_orders'))")
        .execute(&mut *tx)
        .await
        .expect("lock ddl");
    sqlx::raw_sql(DDL).execute(&mut *tx).await.expect("ddl");
    sqlx::query("DELETE FROM orders.dead_letters")
        .execute(&mut *tx)
        .await
        .expect("limpieza");
    tx.commit().await.expect("commit ddl");

    let db = Arc::new(Db::conectar(&url).await.expect("db"));
    let metrics = Arc::new(Metrics::nueva("orders-service"));
    let dead_letters = Arc::new(DeadLetters::nueva(Arc::clone(&db), Arc::clone(&metrics)));
    let payload = br#"{"event_id":"11111111-1111-1111-1111-111111111111","tipo":"stock.reservado","data":{}}"#
        .to_vec();
    let id = dead_letters
        .guardar(MensajeMuerto {
            cola: "incluir_orders.resultados".to_string(),
            routing_key: "stock.reservado".to_string(),
            payload: payload.clone(),
            headers: json!({
                "x-request-id": "req-dlq",
                "x-intentos": 3,
                "x-muerto": true,
            }),
            error: "fallo persistente".to_string(),
            intentos: 3,
        })
        .await
        .expect("guardar");
    let id_uuid = Uuid::parse_str(&id).expect("uuid");

    let texto = metrics.texto();
    assert!(texto.contains("core_engine_dlq_dead_total 1"));
    assert!(texto.contains("core_engine_dlq_pending_messages 1"));

    let pendientes = dead_letters
        .listar(Some("pendiente"), 10)
        .await
        .expect("listar");
    assert_eq!(pendientes.len(), 1);
    assert_eq!(pendientes[0]["id"], id);
    assert_eq!(
        pendientes[0]["payload"]["event_id"],
        "11111111-1111-1111-1111-111111111111"
    );
    assert_eq!(pendientes[0]["error"], "fallo persistente");
    assert_eq!(pendientes[0]["intentos"], 3);
    assert_eq!(pendientes[0]["estado"], "pendiente");
    assert_eq!(pendientes[0]["headers"]["x-request-id"], "req-dlq");

    let detalle = dead_letters
        .obtener(id_uuid)
        .await
        .expect("obtener")
        .expect("existe");
    assert_eq!(detalle["routing_key"], "stock.reservado");
    assert!(dead_letters
        .obtener(Uuid::new_v4())
        .await
        .expect("obtener inexistente")
        .is_none());

    let invalido = dead_letters
        .guardar(MensajeMuerto {
            cola: "incluir_orders.resultados".to_string(),
            routing_key: "stock.reservado".to_string(),
            payload: b"payload-no-json".to_vec(),
            headers: json!({}),
            error: "JSON invalido".to_string(),
            intentos: 3,
        })
        .await
        .expect("guardar invalido");
    let invalido_json = dead_letters
        .obtener(Uuid::parse_str(&invalido).expect("uuid"))
        .await
        .expect("obtener")
        .expect("existe");
    assert_eq!(invalido_json["payload"], "payload-no-json");

    let rabbit = Rabbit::nueva("amqp://127.0.0.1:1/desconocido");
    let error = dead_letters
        .reproducir(id_uuid, "prueba", |routing_key, payload, headers| {
            let rabbit = &rabbit;
            async move { rabbit.republicar(&routing_key, &payload, &headers).await }
        })
        .await
        .expect_err("sin broker no se puede republicar");
    assert!(error.contains("republicar"));
    let sigue_pendiente = dead_letters
        .obtener(id_uuid)
        .await
        .expect("obtener")
        .expect("existe");
    assert_eq!(sigue_pendiente["estado"], "pendiente");

    let resultado = dead_letters
        .reproducir(
            id_uuid,
            "operador",
            |_routing_key, _payload, _headers| async { true },
        )
        .await
        .expect("replay")
        .expect("existe");
    assert!(resultado.reproducido);
    assert_eq!(resultado.mensaje["estado"], "reprocesado");
    assert_eq!(resultado.mensaje["reprocesado_por"], "operador");

    let repetido = dead_letters
        .reproducir(
            id_uuid,
            "segunda-llamada",
            |_routing_key, _payload, _headers| async {
                panic!("un mensaje ya reprocesado no debe republicarse")
            },
        )
        .await
        .expect("replay idempotente")
        .expect("existe");
    assert!(!repetido.reproducido);
    assert_eq!(repetido.mensaje["estado"], "reprocesado");
    assert_eq!(repetido.mensaje["reprocesado_por"], "operador");

    let reprocesados = dead_letters
        .listar(Some("reprocesado"), 10)
        .await
        .expect("listar reprocesados");
    assert_eq!(reprocesados.len(), 1);
    assert_eq!(reprocesados[0]["id"], id);

    let parking = dead_letters.parking();
    parking(MensajeMuerto {
        cola: "incluir_orders.resultados".to_string(),
        routing_key: "stock.reservado".to_string(),
        payload: b"payload-parking".to_vec(),
        headers: json!({"x-request-id": "req-parking"}),
        error: "fallo parking".to_string(),
        intentos: 3,
    })
    .await
    .expect("parking durable");
    let todos = dead_letters.listar(None, 10).await.expect("listar todos");
    assert!(todos
        .iter()
        .any(|mensaje| mensaje["payload"] == "payload-parking"));

    let _ = dead_letters.actualizar_gauge().await;
    pool.close().await;
}

#[tokio::test]
async fn debe_listar_detallar_y_replay_por_http() {
    let Some(url) = std::env::var("TEST_DATABASE_URL").ok() else {
        return;
    };
    let _guard = DB_LOCK.lock().await;
    let pool = sqlx::PgPool::connect(&url).await.expect("postgres");
    let _ = sqlx::query("CREATE SCHEMA IF NOT EXISTS orders")
        .execute(&pool)
        .await;
    let mut tx = pool.begin().await.expect("tx ddl");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('dead_letters_pg_orders'))")
        .execute(&mut *tx)
        .await
        .expect("lock ddl");
    sqlx::raw_sql(DDL).execute(&mut *tx).await.expect("ddl");
    sqlx::query("DELETE FROM orders.dead_letters")
        .execute(&mut *tx)
        .await
        .expect("limpieza");
    tx.commit().await.expect("commit ddl");

    let db = Arc::new(Db::conectar(&url).await.expect("db"));
    let dead_letters =
        DeadLetters::nueva(Arc::clone(&db), Arc::new(Metrics::nueva("orders-service")));
    let id = dead_letters
        .guardar(MensajeMuerto {
            cola: "incluir_orders.resultados".to_string(),
            routing_key: "stock.reservado".to_string(),
            payload: br#"{"event_id":"22222222-2222-2222-2222-222222222222"}"#.to_vec(),
            headers: json!({"x-request-id":"req-http"}),
            error: "fallo http".to_string(),
            intentos: 3,
        })
        .await
        .expect("guardar");
    let id_uuid = Uuid::parse_str(&id).expect("uuid");

    let mut estado = estado_de_prueba(config());
    estado = estado.con_db(Arc::clone(&db));
    estado.rabbit = Some(Arc::new(Rabbit::nueva("amqp://127.0.0.1:1/desconocido")));
    let app = build_router(estado);

    let (status, cuerpo) = enviar_interno(&app, "GET", "/internal/orders/dead-letters").await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    assert!(cuerpo.contains(&id), "{cuerpo}");
    assert!(cuerpo.contains("fallo http"), "{cuerpo}");

    let (status, cuerpo) =
        enviar_interno(&app, "GET", &format!("/internal/orders/dead-letters/{id}")).await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    assert!(cuerpo.contains("req-http"), "{cuerpo}");

    let (status, _) = enviar_interno(
        &app,
        "GET",
        &format!("/internal/orders/dead-letters/{}", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, cuerpo) = enviar_interno(
        &app,
        "POST",
        &format!("/internal/orders/dead-letters/{id}/replay"),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{cuerpo}");
    let pendiente = dead_letters
        .obtener(id_uuid)
        .await
        .expect("obtener")
        .expect("existe");
    assert_eq!(pendiente["estado"], "pendiente");

    sqlx::query(
        "UPDATE orders.dead_letters
            SET estado = 'reprocesado', reprocesado_en = NOW(), reprocesado_por = 'operador'
          WHERE id = $1",
    )
    .bind(id_uuid)
    .execute(&pool)
    .await
    .expect("marcar reprocesado");

    let (status, cuerpo) = enviar_interno(
        &app,
        "POST",
        &format!("/internal/orders/dead-letters/{id}/replay"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    assert!(cuerpo.contains("\"reprocesado\":false"), "{cuerpo}");
    assert!(cuerpo.contains("reprocesado"), "{cuerpo}");

    let (status, _) = enviar_interno(
        &app,
        "POST",
        &format!("/internal/orders/dead-letters/{}/replay", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let (status, cuerpo) = enviar_interno(
        &app,
        "GET",
        "/internal/orders/dead-letters?estado=reprocesado&limite=1",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    assert!(cuerpo.contains("reprocesado"), "{cuerpo}");

    sqlx::query("DROP TABLE orders.dead_letters")
        .execute(&pool)
        .await
        .expect("drop tabla");
    let (status, cuerpo) = enviar_interno(&app, "GET", "/internal/orders/dead-letters").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{cuerpo}");
    let (status, _) = enviar_interno(
        &app,
        "GET",
        &format!("/internal/orders/dead-letters/{}", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let (status, _) = enviar_interno(
        &app,
        "POST",
        &format!("/internal/orders/dead-letters/{}/replay", Uuid::new_v4()),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    pool.close().await;
}

#[tokio::test]
async fn debe_republicar_en_rabbit_real_cuando_esta_configurado() {
    let (Some(url), Some(rabbit_url)) = (
        std::env::var("TEST_DATABASE_URL").ok(),
        std::env::var("TEST_RABBITMQ_URL").ok(),
    ) else {
        return;
    };
    let _guard = DB_LOCK.lock().await;
    let pool = sqlx::PgPool::connect(&url).await.expect("postgres");
    let _ = sqlx::query("CREATE SCHEMA IF NOT EXISTS orders")
        .execute(&pool)
        .await;
    let mut tx = pool.begin().await.expect("tx ddl");
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('dead_letters_pg_orders'))")
        .execute(&mut *tx)
        .await
        .expect("lock ddl");
    sqlx::raw_sql(DDL).execute(&mut *tx).await.expect("ddl");
    sqlx::query("DELETE FROM orders.dead_letters")
        .execute(&mut *tx)
        .await
        .expect("limpieza");
    tx.commit().await.expect("commit ddl");

    let db = Arc::new(Db::conectar(&url).await.expect("db"));
    let metrics = Arc::new(Metrics::nueva("orders-service"));
    let dead_letters = DeadLetters::nueva(Arc::clone(&db), Arc::clone(&metrics));
    let id = dead_letters
        .guardar(MensajeMuerto {
            cola: "orders.resultados".to_string(),
            routing_key: "stock.reservado".to_string(),
            payload: br#"{"event_id":"33333333-3333-3333-3333-333333333333","tipo":"stock.reservado","data":{}}"#.to_vec(),
            headers: json!({"x-request-id":"req-rabbit","x-intentos":3,"x-muerto":true}),
            error: "fallo real".to_string(),
            intentos: 3,
        })
        .await
        .expect("guardar");
    let id_uuid = Uuid::parse_str(&id).expect("uuid");
    let rabbit = Arc::new(Rabbit::nueva(&rabbit_url));
    rabbit.conectar().await.expect("conectar rabbit");
    let primera = dead_letters
        .reproducir(id_uuid, "operador", |routing_key, payload, headers| {
            let rabbit = Arc::clone(&rabbit);
            async move { rabbit.republicar(&routing_key, &payload, &headers).await }
        })
        .await
        .expect("replay")
        .expect("existe");
    assert!(primera.reproducido, "el primer replay debe publicar");
    assert_eq!(primera.mensaje["estado"], "reprocesado");

    let segunda = dead_letters
        .reproducir(
            id_uuid,
            "otra-vez",
            |_routing_key, _payload, _headers| async {
                panic!("no debe republicar una fila ya reprocesada")
            },
        )
        .await
        .expect("replay idempotente")
        .expect("existe");
    assert!(!segunda.reproducido);
    assert!(metrics.texto().contains("core_engine_dlq_replayed_total 1"));
    rabbit.cerrar().await;
    pool.close().await;
}
