//! Aislamiento HTTP multi-tenant con JWT y RLS real en pedidos.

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
use orders_service::carrito::Carrito;
use orders_service::checkout::Checkout;
use orders_service::clients::{
    Capacidad, ClientesPort, CreditoEstado, ItemStock, OfertaExterna, PreciosExternos,
};
use orders_service::config::Config;
use orders_service::contratos::Contratos;
use orders_service::db::Db;
use orders_service::entregas::EntregasDigitales;
use orders_service::fulfillments::Fulfillments;
use orders_service::http::build_router;
use orders_service::metrics::Metrics;
use orders_service::outbox::Outbox;
use orders_service::pagos::Pagos;
use orders_service::pedidos::Pedidos;
use orders_service::salon::Salon;
use orders_service::state::AppState;
use orders_service::suscripciones::Suscripciones;
use orders_service::tipos_orden::TiposOrden;
use orders_service::views::OrderViewRepository;
use serde_json::{json, Value};
use std::sync::Arc;
use uuid::Uuid;

struct ClientesVacio;

#[async_trait]
impl ClientesPort for ClientesVacio {
    async fn capacidades(
        &self,
        _empresas: &[String],
        _negocio_id: Option<&str>,
        _capacidades: &[String],
    ) -> Option<Vec<Capacidad>> {
        Some(Vec::new())
    }

    async fn ofertas(&self, _ids: &[String]) -> Vec<OfertaExterna> {
        Vec::new()
    }

    async fn precios(
        &self,
        _empresa_id: &str,
        _lineas: Vec<Value>,
        _lista_codigo: Option<&str>,
        _segmento_codigo: Option<&str>,
    ) -> PreciosExternos {
        PreciosExternos::Error
    }

    async fn registrar_credito(
        &self,
        _empresa_id: &str,
        _parte_id: &str,
        _order_id: &str,
        _monto_cents: i64,
        _concepto: &str,
        _vendedor_id: Option<&str>,
    ) -> CreditoEstado {
        CreditoEstado::Error
    }

    async fn anular_credito(&self, _order_id: &str) -> bool {
        false
    }

    async fn items_lote(&self, _skus: &[String]) -> Option<Vec<ItemStock>> {
        None
    }
}

fn estado_orders(db: Arc<Db>) -> AppState {
    let config = Config::from_pairs([
        ("SERVICIO", "orders-service"),
        ("INTERNAL_API_KEY_ORDERS", "clave-interna"),
        ("OUTBOX_TABLA", "orders.outbox"),
    ])
    .expect("config");
    let clientes: Arc<dyn ClientesPort> = Arc::new(ClientesVacio);
    let carrito = Arc::new(Carrito::nueva(Arc::clone(&db), Arc::clone(&clientes)));
    let vistas = Arc::new(OrderViewRepository);
    let pedidos = Arc::new(Pedidos {
        tasa_comision: 0.12,
    });
    let entregas = Arc::new(EntregasDigitales::nueva(Arc::clone(&db)));
    let pagos = Arc::new(Pagos::nueva(Arc::clone(&db)));
    let tipos = Arc::new(TiposOrden::nueva(Arc::clone(&db)));
    let fulfillments = Arc::new(Fulfillments::nueva(Arc::clone(&db)));
    let checkout = Arc::new(Checkout {
        db: Arc::clone(&db),
        clientes: Arc::clone(&clientes),
        carrito: Arc::clone(&carrito),
        vistas: Arc::clone(&vistas),
        pedidos: Arc::clone(&pedidos),
        outbox: Outbox::nueva(config.outbox_tabla.clone()),
        pagos: Arc::clone(&pagos),
        tipos: Arc::clone(&tipos),
        fulfillments: Arc::clone(&fulfillments),
        tasa_comision: 0.12,
    });
    let contratos = Arc::new(Contratos::nueva(Arc::clone(&db)));
    let suscripciones = Arc::new(Suscripciones::nueva(Arc::clone(&db), Arc::clone(&checkout)));
    let salon = Arc::new(Salon::nueva(Arc::clone(&db)));
    AppState::con_dependencias(
        config,
        Arc::new(Metrics::nueva("orders-service")),
        db,
        clientes,
        checkout,
        carrito,
        vistas,
        entregas,
        pedidos,
        contratos,
        suscripciones,
        salon,
        pagos,
        tipos,
        fulfillments,
    )
}

#[tokio::test]
async fn debe_aislar_pedidos_entre_dos_tenants_por_jwt() {
    let Some(url) = std::env::var("TEST_DATABASE_URL").ok() else {
        return;
    };
    let (owner_url, rls_url) = preparar_rls(&url, "rls_test_orders", "rls_test_orders_pw").await;
    let owner = sqlx::PgPool::connect(&owner_url).await.expect("owner db");
    let db = Arc::new(Db::conectar(&rls_url).await.expect("db rls"));

    let comprador_a = Uuid::new_v4();
    let comprador_b = Uuid::new_v4();
    let vendedor = Uuid::new_v4();
    let tienda = Uuid::new_v4();
    let orden_a = Uuid::new_v4();
    let orden_b = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO orders.orden_vista
           (id, vendedor_id, comprador_id, tienda_id, estado, total_cents,
            items_json, creado_en, tipo_orden)
         VALUES
           ($1, $3, $4, $5, 'pagada', 1000, '[]'::jsonb, NOW(), 'compra'),
           ($2, $3, $6, $5, 'pagada', 2000, '[]'::jsonb, NOW(), 'compra')",
    )
    .bind(orden_a)
    .bind(orden_b)
    .bind(vendedor)
    .bind(comprador_a)
    .bind(tienda)
    .bind(comprador_b)
    .execute(&owner)
    .await
    .expect("ordenes");
    owner.close().await;

    let router = build_router(estado_orders(db));
    let secreto = "secreto-jwt-aislamiento-orders";
    let token_a = firmar_jwt(
        secreto,
        &json!({
            "sub": comprador_a.to_string(),
            "rol": "comprador",
            "email": "a@example.test"
        }),
    );
    let token_b = firmar_jwt(
        secreto,
        &json!({
            "sub": comprador_b.to_string(),
            "rol": "comprador",
            "email": "b@example.test"
        }),
    );
    let headers_a = cabeceras_desde_jwt(secreto, &token_a);
    let headers_b = cabeceras_desde_jwt(secreto, &token_b);

    let (status, lista_a) = pedir(&router, "GET", "/api/v2/orders", &headers_a, None).await;
    assert_eq!(status, StatusCode::OK, "{lista_a}");
    let ordenes_a = lista_a["data"].as_array().expect("ordenes A");
    assert_eq!(ordenes_a.len(), 1);
    assert_eq!(ordenes_a[0]["id"], orden_a.to_string());

    let (status, lista_b) = pedir(&router, "GET", "/api/v2/orders", &headers_b, None).await;
    assert_eq!(status, StatusCode::OK, "{lista_b}");
    let ordenes_b = lista_b["data"].as_array().expect("ordenes B");
    assert_eq!(ordenes_b.len(), 1);
    assert_eq!(ordenes_b[0]["id"], orden_b.to_string());

    // A puede leer su orden pero no la de B.
    let (status, detalle_a) = pedir(
        &router,
        "GET",
        &format!("/api/v2/orders/{orden_a}"),
        &headers_a,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{detalle_a}");
    assert_eq!(detalle_a["data"]["id"], orden_a.to_string());

    let (status, intento) = pedir(
        &router,
        "GET",
        &format!("/api/v2/orders/{orden_b}"),
        &headers_a,
        None,
    )
    .await;
    assert!(
        status == StatusCode::NOT_FOUND || status == StatusCode::FORBIDDEN,
        "A no debe ver la orden B: {status} {intento}"
    );
}
