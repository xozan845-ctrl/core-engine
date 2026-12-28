//! Aislamiento HTTP multi-tenant con JWT y RLS real en storage.

#[allow(dead_code)]
mod aislamiento {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test-support/aislamiento.rs"
    ));
}
use aislamiento::*;

use axum::http::StatusCode;
use serde_json::json;
use std::sync::Arc;
use storage_service::almacen::AlmacenS3;
use storage_service::config::Config;
use storage_service::db::Db;
use storage_service::http::build_router;
use storage_service::metrics::Metrics;
use storage_service::outbox::Outbox;
use storage_service::state::AppState;
use storage_service::storage::buckets::Buckets;
use storage_service::storage::objetos::Objetos;
use uuid::Uuid;

fn estado_storage(db: Arc<Db>) -> AppState {
    let config = Config::from_pairs([
        ("SERVICIO", "storage-service"),
        ("INTERNAL_API_KEY_STORAGE", "clave-interna"),
        ("OUTBOX_TABLA", "storage.outbox"),
        ("MINIO_ENDPOINT", "http://127.0.0.1:9000"),
        ("MINIO_ACCESS_KEY", "test"),
        ("MINIO_SECRET_KEY", "test-secret"),
    ])
    .expect("config");
    let config = Arc::new(config);
    let almacen = Arc::new(AlmacenS3::nueva(&config));
    let buckets = Arc::new(Buckets::nueva(
        Arc::clone(&db),
        almacen.clone(),
        Arc::clone(&config),
    ));
    let objetos = Arc::new(Objetos::nuevo(
        Arc::clone(&db),
        Arc::clone(&buckets),
        Arc::new(Outbox::nueva("storage.outbox")),
        almacen,
        Arc::clone(&config),
    ));
    AppState::con_dependencias(
        (*config).clone(),
        Arc::new(Metrics::nueva("storage-service")),
        buckets,
        objetos,
    )
}

#[tokio::test]
async fn debe_aislar_storage_y_respetar_objetos_publicos() {
    let Some(url) = std::env::var("TEST_DATABASE_URL").ok() else {
        return;
    };
    let (owner_url, rls_url) = preparar_rls(&url, "rls_test_storage", "rls_test_storage_pw").await;
    let owner = sqlx::PgPool::connect(&owner_url).await.expect("owner db");
    let db = Arc::new(Db::conectar(&rls_url).await.expect("db rls"));

    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let user_a = Uuid::new_v4();
    let user_b = Uuid::new_v4();
    let objeto_a = Uuid::new_v4();
    let objeto_b = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO storage.buckets (tenant_id, bucket, cuota_bytes, usado_bytes)
         VALUES ($1, $2, 1000000, 10), ($3, $4, 1000000, 10)",
    )
    .bind(tenant_a)
    .bind(format!("bucket-a-{}", &tenant_a.to_string()[..8]))
    .bind(tenant_b)
    .bind(format!("bucket-b-{}", &tenant_b.to_string()[..8]))
    .execute(&owner)
    .await
    .expect("buckets");

    sqlx::query(
        "INSERT INTO storage.objetos
           (id, tenant_id, bucket, objeto, nombre_original, content_type,
            tamano_bytes, estado, publico)
         VALUES
           ($1, $3, $5, $7, 'privado-a.txt', 'text/plain', 4, 'activo', false),
           ($2, $4, $6, $8, 'publico-b.png', 'image/png', 4, 'activo', true)",
    )
    .bind(objeto_a)
    .bind(objeto_b)
    .bind(tenant_a)
    .bind(tenant_b)
    .bind(format!("bucket-a-{}", &tenant_a.to_string()[..8]))
    .bind(format!("bucket-b-{}", &tenant_b.to_string()[..8]))
    .bind(format!("a-{objeto_a}.txt"))
    .bind(format!("b-{objeto_b}.txt"))
    .execute(&owner)
    .await
    .expect("objetos");
    owner.close().await;

    let router = build_router(estado_storage(db));
    let secreto = "secreto-jwt-aislamiento-storage";
    let token_a = firmar_jwt(
        secreto,
        &json!({
            "sub": user_a.to_string(),
            "rol": "empresario",
            "tenant_id": tenant_a.to_string(),
            "email": "a@example.test"
        }),
    );
    let token_b = firmar_jwt(
        secreto,
        &json!({
            "sub": user_b.to_string(),
            "rol": "empresario",
            "tenant_id": tenant_b.to_string(),
            "email": "b@example.test"
        }),
    );
    let headers_a = cabeceras_desde_jwt(secreto, &token_a);
    let headers_b = cabeceras_desde_jwt(secreto, &token_b);

    let (status, lista_a) =
        pedir(&router, "GET", "/api/v2/storage/objetos", &headers_a, None).await;
    assert_eq!(status, StatusCode::OK, "{lista_a}");
    let items_a = lista_a["data"]["items"].as_array().expect("objetos A");
    assert_eq!(items_a.len(), 1);
    assert_eq!(items_a[0]["id"], objeto_a.to_string());
    assert!(items_a
        .iter()
        .all(|item| item["id"] != objeto_b.to_string()));

    let (status, lista_b) =
        pedir(&router, "GET", "/api/v2/storage/objetos", &headers_b, None).await;
    assert_eq!(status, StatusCode::OK, "{lista_b}");
    let items_b = lista_b["data"]["items"].as_array().expect("objetos B");
    assert_eq!(items_b.len(), 1);
    assert_eq!(items_b[0]["id"], objeto_b.to_string());

    // Detalle ajeno oculto por RLS.
    let (status, _) = pedir(
        &router,
        "GET",
        &format!("/api/v2/storage/objetos/{objeto_b}"),
        &headers_a,
        None,
    )
    .await;
    assert!(
        status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN,
        "A no debe ver el objeto B: {status}"
    );

    // Superficie pública: solo objetos activos con publico=true.
    let (status, _) = pedir(
        &router,
        "HEAD",
        &format!("/api/v2/storage/public/objetos/{objeto_b}"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = pedir(
        &router,
        "HEAD",
        &format!("/api/v2/storage/public/objetos/{objeto_a}"),
        &[],
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
