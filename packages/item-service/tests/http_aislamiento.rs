//! Aislamiento HTTP multi-tenant con JWT y RLS real en el catálogo (item-service).

#[allow(dead_code)]
mod aislamiento {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../test-support/aislamiento.rs"
    ));
}
use aislamiento::*;

use async_trait::async_trait;
use axum::http::StatusCode;
use item_service::auth::{CapacidadActiva, Capacidades};
use item_service::componentes::Componentes;
use item_service::config::Config;
use item_service::db::Db;
use item_service::http::build_router;
use item_service::items::Items;
use item_service::metrics::Metrics;
use item_service::operaciones::Operaciones;
use item_service::outbox::Outbox;
use item_service::productos::Productos;
use item_service::series::Series;
use item_service::servicios::Servicios;
use item_service::state::AppState;
use serde_json::json;
use std::sync::Arc;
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

fn estado_item(db: Arc<Db>) -> AppState {
    let config = Config::from_pairs([
        ("SERVICIO", "item-service"),
        ("INTERNAL_API_KEY_ITEM", "clave-interna"),
        ("OUTBOX_TABLA", "item.outbox"),
    ])
    .expect("config");
    let outbox = Arc::new(Outbox::nueva(config.outbox_tabla.clone()));
    let items = Arc::new(Items::nueva(Arc::clone(&db)));
    let productos = Arc::new(
        Productos::nueva(
            Arc::clone(&db),
            Some(Arc::clone(&outbox)),
            Some(Arc::clone(&items)),
        )
        .con_config(&config),
    );
    let servicios = Arc::new(Servicios::con_productos(
        Arc::clone(&db),
        Arc::clone(&productos),
        Some(Arc::clone(&items)),
    ));
    let series = Arc::new(Series::nueva(Arc::clone(&db)));
    let componentes = Arc::new(Componentes::nueva(Arc::clone(&db), Arc::clone(&items)));
    let operaciones = Arc::new(Operaciones::nueva(
        Arc::clone(&db),
        Some(outbox),
        Arc::clone(&productos),
        Arc::clone(&servicios),
        None,
    ));
    AppState::con_dependencias(
        config,
        Arc::new(Metrics::nueva("item-service")),
        db,
        Arc::new(CapacidadesActivas),
        items,
        productos,
        servicios,
        series,
        componentes,
        operaciones,
    )
}

#[tokio::test]
async fn debe_aislar_catalogo_entre_dos_tenants_por_jwt() {
    let Some(url) = std::env::var("TEST_DATABASE_URL").ok() else {
        return;
    };
    let (owner_url, rls_url) = preparar_rls(&url, "rls_test_item", "rls_test_item_pw").await;
    let owner = sqlx::PgPool::connect(&owner_url).await.expect("owner db");
    let db = Arc::new(Db::conectar(&rls_url).await.expect("db rls"));

    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let user_a = Uuid::new_v4();
    let user_b = Uuid::new_v4();
    let item_a = Uuid::new_v4();
    let item_b = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO item.items
           (id, empresa_id, tipo, codigo, nombre, estado)
         VALUES ($1, $2, 'producto', 'SKU-A', 'Producto tenant A', 'activo'),
                ($3, $4, 'producto', 'SKU-B', 'Producto tenant B', 'activo')",
    )
    .bind(item_a)
    .bind(tenant_a)
    .bind(item_b)
    .bind(tenant_b)
    .execute(&owner)
    .await
    .expect("items");
    owner.close().await;

    let router = build_router(estado_item(db));
    let secreto = "secreto-jwt-aislamiento-item";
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

    let (status, lista_a) = pedir(&router, "GET", "/api/v2/catalog/items", &headers_a, None).await;
    assert_eq!(status, StatusCode::OK, "{lista_a}");
    let items_a = lista_a["data"]["items"].as_array().expect("items A");
    assert_eq!(items_a.len(), 1);
    assert_eq!(items_a[0]["codigo"], "SKU-A");
    assert!(items_a.iter().all(|item| item["codigo"] != "SKU-B"));

    let (status, lista_b) = pedir(&router, "GET", "/api/v2/catalog/items", &headers_b, None).await;
    assert_eq!(status, StatusCode::OK, "{lista_b}");
    let items_b = lista_b["data"]["items"].as_array().expect("items B");
    assert_eq!(items_b.len(), 1);
    assert_eq!(items_b[0]["codigo"], "SKU-B");

    // Pedir explícitamente el catálogo del otro tenant con el JWT de A falla.
    let (status, intento) = pedir(
        &router,
        "GET",
        &format!("/api/v2/catalog/items?empresa_id={tenant_b}"),
        &headers_a,
        None,
    )
    .await;
    assert!(
        status == StatusCode::FORBIDDEN || status == StatusCode::BAD_REQUEST,
        "esperaba rechazo, recibido {status}: {intento}"
    );

    // Detalle directo de un item ajeno: RLS lo oculta.
    let (status, _) = pedir(
        &router,
        "GET",
        &format!("/api/v2/catalog/items/{item_b}"),
        &headers_a,
        None,
    )
    .await;
    assert!(
        status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN,
        "item ajeno no debe ser accesible: {status}"
    );
}
