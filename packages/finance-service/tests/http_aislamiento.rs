//! Aislamiento HTTP multi-tenant con JWT y RLS real en `finance-service`.
//!
//! Verifica `/libro-ventas`, `/asientos` y `/libro-mayor` con dos tenants:
//! cada JWT recibe los claims firmados, la conexión usa un rol restringido
//! `NOSUPERUSER NOBYPASSRLS` y RLS filtra las filas del otro tenant.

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

#[tokio::test]
async fn debe_aislar_libro_ventas_asientos_y_libro_mayor_entre_dos_tenants() {
    let Some(url) = std::env::var("TEST_DATABASE_URL").ok() else {
        return;
    };
    let (owner_url, rls_url) = preparar_rls(&url, "rls_test_finance", "rls_test_finance_pw").await;
    let owner = sqlx::PgPool::connect(&owner_url).await.expect("owner db");
    let db = Arc::new(Db::conectar(&rls_url).await.expect("db rls"));

    let tenant_a = Uuid::new_v4();
    let tenant_b = Uuid::new_v4();
    let user_a = Uuid::new_v4();
    let user_b = Uuid::new_v4();
    let serie_a = format!("A-{}", &tenant_a.to_string()[..8]);
    let serie_b = format!("B-{}", &tenant_b.to_string()[..8]);
    let comp_a = Uuid::new_v4();
    let comp_b = Uuid::new_v4();
    let asiento_a = Uuid::new_v4();
    let asiento_b = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO finance.series_comprobantes
           (serie, tipo, prefijo, secuencial_actual, ruc_emisor, jurisdiccion, activa, empresa_id)
         VALUES ($1, 'FACTURA', $1, 1, 'RUC-A', 'NI', true, $3),
                ($2, 'FACTURA', $2, 1, 'RUC-B', 'NI', true, $4)",
    )
    .bind(&serie_a)
    .bind(&serie_b)
    .bind(tenant_a)
    .bind(tenant_b)
    .execute(&owner)
    .await
    .expect("series");

    sqlx::query(
        "INSERT INTO finance.comprobantes
           (id, serie, numero, tipo, base_gravada_cents, iva_cents, exento_cents,
            total_cents, moneda, estado, emitido_en, empresa_id)
         VALUES ($1, $2, '1', 'FACTURA', 10000, 1500, 0, 11500, 'C$', 'EMITIDO', NOW(), $5),
                ($3, $4, '1', 'FACTURA', 20000, 3000, 0, 23000, 'C$', 'EMITIDO', NOW(), $6)",
    )
    .bind(comp_a)
    .bind(&serie_a)
    .bind(comp_b)
    .bind(&serie_b)
    .bind(tenant_a)
    .bind(tenant_b)
    .execute(&owner)
    .await
    .expect("comprobantes");

    sqlx::query(
        "INSERT INTO finance.asientos
           (id, fecha, concepto, tipo, moneda, estado, creado_por, empresa_id)
         VALUES ($1, NOW(), 'Venta tenant A', 'INGRESO', 'C$', 'REGISTRADO', 'test', $3),
                ($2, NOW(), 'Venta tenant B', 'INGRESO', 'C$', 'REGISTRADO', 'test', $4)",
    )
    .bind(asiento_a)
    .bind(asiento_b)
    .bind(tenant_a)
    .bind(tenant_b)
    .execute(&owner)
    .await
    .expect("asientos");
    sqlx::query(
        "INSERT INTO finance.asiento_detalles
           (asiento_id, cuenta_codigo, debe_cents, haber_cents, concepto, orden)
         VALUES ($1, '1.1.1', 10000, 0, 'Caja A', 0),
                ($1, '2.1.2', 0, 10000, 'Fondos A', 1),
                ($2, '1.1.1', 20000, 0, 'Caja B', 0),
                ($2, '2.1.2', 0, 20000, 'Fondos B', 1)",
    )
    .bind(asiento_a)
    .bind(asiento_b)
    .execute(&owner)
    .await
    .expect("detalles");
    owner.close().await;

    let router = build_router(estado_finanzas(db));
    let secreto = "secreto-jwt-aislamiento-finance";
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

    // Libro de ventas: A ve solo su comprobante (11500), no el de B (23000).
    let (status, libro_a) = pedir(
        &router,
        "GET",
        "/api/v2/finanzas/libro-ventas",
        &headers_a,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let filas_a = libro_a["data"].as_array().expect("libro ventas A");
    assert_eq!(filas_a.len(), 1);
    assert_eq!(filas_a[0]["total_cents"], 11500);
    assert_eq!(filas_a[0]["comprobantes"], 1);

    let (status, libro_b) = pedir(
        &router,
        "GET",
        "/api/v2/finanzas/libro-ventas",
        &headers_b,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let filas_b = libro_b["data"].as_array().expect("libro ventas B");
    assert_eq!(filas_b.len(), 1);
    assert_eq!(filas_b[0]["total_cents"], 23000);

    // Asientos: cada tenant ve solo su asiento.
    let (status, asientos_a) = pedir(
        &router,
        "GET",
        "/api/v2/finanzas/asientos",
        &headers_a,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let lista_a = asientos_a["data"].as_array().expect("asientos A");
    assert_eq!(lista_a.len(), 1);
    assert_eq!(lista_a[0]["concepto"], "Venta tenant A");
    assert!(lista_a
        .iter()
        .all(|asiento| asiento["concepto"] != "Venta tenant B"));

    let (status, asientos_b) = pedir(
        &router,
        "GET",
        "/api/v2/finanzas/asientos",
        &headers_b,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let lista_b = asientos_b["data"].as_array().expect("asientos B");
    assert_eq!(lista_b.len(), 1);
    assert_eq!(lista_b[0]["concepto"], "Venta tenant B");

    // Libro mayor: saldo de A = 10000 y un solo movimiento; no suma a B.
    let (status, mayor_a) = pedir(
        &router,
        "GET",
        "/api/v2/finanzas/libro-mayor/1.1.1",
        &headers_a,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mayor_a["data"]["saldo_final_cents"], 10000);
    assert_eq!(
        mayor_a["data"]["movimientos"]
            .as_array()
            .expect("movimientos A")
            .len(),
        1
    );
    assert!(mayor_a["data"]["movimientos"][0]["concepto"]
        .as_str()
        .unwrap_or_default()
        .contains("Caja A"));

    let (status, mayor_b) = pedir(
        &router,
        "GET",
        "/api/v2/finanzas/libro-mayor/1.1.1",
        &headers_b,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(mayor_b["data"]["saldo_final_cents"], 20000);
    assert!(mayor_b["data"]["movimientos"][0]["concepto"]
        .as_str()
        .unwrap_or_default()
        .contains("Caja B"));

    // Escritura de tenant A: el alta de asiento queda asociada a su empresa y
    // visible solo para A.
    let mut headers_a_post = headers_a.clone();
    headers_a_post.push((
        "idempotency-key".to_string(),
        "asiento-tenant-a-1".to_string(),
    ));
    let (status, creado) = pedir(
        &router,
        "POST",
        "/api/v2/finanzas/asientos",
        &headers_a_post,
        Some(json!({
            "concepto": "Ajuste manual tenant A",
            "tipo": "MANUAL",
            "detalles": [
                {"cuenta_codigo": "1.1.1", "debe_cents": 500, "haber_cents": 0, "concepto": "Caja"},
                {"cuenta_codigo": "2.1.2", "debe_cents": 0, "haber_cents": 500, "concepto": "Fondos"}
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "crear asiento: {creado}");
    let (_, asientos_a2) = pedir(
        &router,
        "GET",
        "/api/v2/finanzas/asientos",
        &headers_a,
        None,
    )
    .await;
    assert_eq!(
        asientos_a2["data"].as_array().expect("asientos A2").len(),
        2
    );
    let (_, asientos_b2) = pedir(
        &router,
        "GET",
        "/api/v2/finanzas/asientos",
        &headers_b,
        None,
    )
    .await;
    assert_eq!(
        asientos_b2["data"].as_array().expect("asientos B2").len(),
        1
    );
}
