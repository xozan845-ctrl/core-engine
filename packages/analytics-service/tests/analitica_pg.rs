//! Pruebas de integración PostgreSQL del servicio de analítica.

use analytics_service::clients::{ItemOrden, OrdenInterna, Ordenes};
use analytics_service::consumidor::AnalyticsConsumer;
use analytics_service::db::Db;
use async_trait::async_trait;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

static DB_LOCK: Mutex<()> = Mutex::const_new(());

fn url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL").ok()
}

async fn preparar() -> Option<(Arc<Db>, sqlx::PgPool)> {
    let url = url()?;
    let pool = sqlx::PgPool::connect(&url).await.expect("postgres");
    sqlx::raw_sql(include_str!("sql/analytics.sql"))
        .execute(&pool)
        .await
        .expect("migracion analytics");
    sqlx::raw_sql(
        "TRUNCATE analytics.hechos_venta, analytics.comisiones,
                  analytics.eventos_procesados, analytics.reporte_ejecuciones,
                  analytics.reportes_programados, identity.empresas, identity.negocios
         CASCADE",
    )
    .execute(&pool)
    .await
    .expect("limpieza analytics");
    let db = Arc::new(Db::conectar(&url).await.expect("pool"));
    Some((db, pool))
}

struct OrdenFija {
    orden: OrdenInterna,
}

#[async_trait]
impl Ordenes for OrdenFija {
    async fn obtener(&self, _order_id: &str) -> Option<OrdenInterna> {
        Some(self.orden.clone())
    }
}

fn item(empresa: Uuid, negocio: Uuid, tienda: Uuid, oferta: &str, cantidad: i64) -> ItemOrden {
    ItemOrden {
        oferta_id: oferta.to_string(),
        vendedor_id: Some(Uuid::new_v4().to_string()),
        empresa_id: Some(empresa.to_string()),
        negocio_id: Some(negocio.to_string()),
        tienda_id: Some(tienda.to_string()),
        participacion_porcentaje: Some(60),
        precio_unitario_cents: 1000,
        cantidad,
    }
}

#[tokio::test]
async fn debe_calcular_negocio_empresa_plataforma_y_cohortes() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let empresa = Uuid::new_v4();
        let otra_empresa = Uuid::new_v4();
        let negocio_a = Uuid::new_v4();
        let negocio_b = Uuid::new_v4();
        let comprador_a = Uuid::new_v4();
        let comprador_b = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO identity.empresas (id, nombre) VALUES ($1, 'Centro'), ($2, 'Norte')",
        )
        .bind(empresa)
        .bind(otra_empresa)
        .execute(&pool)
        .await
        .expect("empresas");
        sqlx::query(
            "INSERT INTO identity.negocios (id, nombre) VALUES ($1, 'Centro'), ($2, 'Norte')",
        )
        .bind(negocio_a)
        .bind(negocio_b)
        .execute(&pool)
        .await
        .expect("negocios");

        let hechos = [
            (
                Uuid::new_v4(),
                "of-1",
                empresa,
                negocio_a,
                comprador_a,
                2,
                "2026-05-10T10:00:00Z",
            ),
            (
                Uuid::new_v4(),
                "of-1",
                empresa,
                negocio_b,
                comprador_b,
                1,
                "2026-06-02T10:00:00Z",
            ),
            (
                Uuid::new_v4(),
                "of-2",
                empresa,
                negocio_a,
                comprador_a,
                1,
                "2026-06-15T10:00:00Z",
            ),
            (
                Uuid::new_v4(),
                "of-1",
                otra_empresa,
                Uuid::new_v4(),
                Uuid::new_v4(),
                1,
                "2026-06-20T10:00:00Z",
            ),
        ];
        for (order_id, linea, emp, neg, comp, cantidad, fecha) in hechos {
            sqlx::query(
                "INSERT INTO analytics.hechos_venta
                   (order_id, linea_clave, empresa_id, negocio_id, tienda_id, vendedor_id,
                    comprador_id, cantidad, precio_unitario_cents, venta_cents, orden_creada_en)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 1000, $9, $10::timestamptz)",
            )
            .bind(order_id)
            .bind(linea)
            .bind(emp)
            .bind(neg)
            .bind(Uuid::new_v4())
            .bind(Uuid::new_v4())
            .bind(comp)
            .bind(cantidad)
            .bind(cantidad * 1000)
            .bind(fecha)
            .execute(&pool)
            .await
            .expect("hecho");
        }
        sqlx::query(
            "INSERT INTO analytics.comisiones
               (order_id, linea_clave, empresa_id, negocio_id, tienda_id, vendedor_id,
                comision_cents, monto_vendedor_cents, monto_empresario_cents)
             VALUES ($1, 'of-2', $2, $3, $4, $5, 170, 900, 3830)",
        )
        .bind(hechos[2].0)
        .bind(empresa)
        .bind(negocio_a)
        .bind(Uuid::new_v4())
        .bind(Uuid::new_v4())
        .execute(&pool)
        .await
        .expect("comision");

        let empresa_txt = empresa.to_string();
        let resumen = analytics_service::analitica::resumen_negocios(
            &db,
            &empresa_txt,
            None,
            Some("2026-01-01"),
            Some("2026-12-31T23:59:59Z"),
        )
        .await
        .expect("resumen");
        assert_eq!(resumen["totales"]["ordenes"], 3);
        assert_eq!(resumen["totales"]["ventas_cents"], 4000);
        assert_eq!(resumen["totales"]["comisiones_cents"], 170);
        assert_eq!(resumen["negocios"].as_array().expect("negocios").len(), 2);

        let cohortes = analytics_service::analitica::cohortes_negocios(
            &db,
            &empresa_txt,
            None,
            Some("2026-01-01"),
            Some("2026-12-31T23:59:59Z"),
        )
        .await
        .expect("cohortes");
        assert_eq!(cohortes["totales"]["cohortes"], 2);
        assert_eq!(cohortes["totales"]["clientes"], 2);
        assert_eq!(cohortes["totales"]["retencion_mes_1_pct"], 50.0);

        let plataforma = analytics_service::analitica::resumen_plataforma(
            &db,
            Some("2026-01-01"),
            Some("2026-12-31T23:59:59Z"),
        )
        .await
        .expect("plataforma");
        assert_eq!(plataforma["totales"]["empresas"], 2);
        assert_eq!(plataforma["totales"]["ventas_cents"], 5000);
        assert_eq!(
            plataforma["empresas"].as_array().expect("empresas").len(),
            2
        );
    })
    .await
}

#[tokio::test]
async fn debe_proyectar_eventos_de_orden_y_comision_una_sola_vez() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let empresa = Uuid::new_v4();
        let negocio = Uuid::new_v4();
        let tienda = Uuid::new_v4();
        let comprador = Uuid::new_v4();
        let order_id = Uuid::new_v4();
        let oferta = Uuid::new_v4();
        let orden = OrdenInterna {
            comprador_id: Some(comprador.to_string()),
            creado_en: Some("2026-06-01T10:00:00Z".to_string()),
            items: vec![item(empresa, negocio, tienda, &oferta.to_string(), 2)],
        };
        let consumidor = AnalyticsConsumer::nuevo(Arc::clone(&db), Arc::new(OrdenFija { orden }));
        let evento = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "order.completado",
            "data": { "order_id": order_id.to_string() }
        });
        consumidor.manejar(evento.clone()).await.expect("primera");
        consumidor.manejar(evento).await.expect("idempotente");

        let hechos: (i64,) = sqlx::query_as(
            "SELECT COUNT(*)::bigint FROM analytics.hechos_venta WHERE order_id = $1",
        )
        .bind(order_id)
        .fetch_one(&pool)
        .await
        .expect("hechos");
        assert_eq!(hechos.0, 1);

        let comision = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "comision.acreditada",
            "data": {
                "order_id": order_id.to_string(),
                "linea_clave": oferta.to_string(),
                "empresa_id": empresa.to_string(),
                "negocio_id": negocio.to_string(),
                "tienda_id": tienda.to_string(),
                "vendedor_id": Uuid::new_v4().to_string(),
                "monto_cents": 120,
                "monto_vendedor_cents": 1080,
                "monto_empresario_cents": 800,
                "participacion_porcentaje": 60
            }
        });
        consumidor
            .manejar(comision.clone())
            .await
            .expect("comision");
        consumidor
            .manejar(comision)
            .await
            .expect("comision idempotente");

        let comisiones: (i64,) =
            sqlx::query_as("SELECT COUNT(*)::bigint FROM analytics.comisiones WHERE order_id = $1")
                .bind(order_id)
                .fetch_one(&pool)
                .await
                .expect("comisiones");
        assert_eq!(comisiones.0, 1);
    })
    .await
}

#[tokio::test]
async fn debe_resumir_inicio_con_clientes_unicos_y_venta_directa_idempotente() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some((db, pool)) = preparar().await else {
            return;
        };
        let empresa = Uuid::new_v4();
        let negocio = Uuid::new_v4();
        let comprador = Uuid::new_v4();
        let order_a = Uuid::new_v4();
        let order_b = Uuid::new_v4();
        sqlx::query("INSERT INTO identity.empresas (id, nombre) VALUES ($1, 'Centro')")
            .bind(empresa)
            .execute(&pool)
            .await
            .expect("empresa");
        sqlx::query("INSERT INTO identity.negocios (id, nombre) VALUES ($1, 'Centro')")
            .bind(negocio)
            .execute(&pool)
            .await
            .expect("negocio");
        for (order_id, date, amount) in [
            (order_a, "2026-05-10T10:00:00Z", 1_000_i64),
            (order_b, "2026-06-10T10:00:00Z", 2_000_i64),
        ] {
            sqlx::query(
                "INSERT INTO analytics.hechos_venta
                   (order_id, linea_clave, empresa_id, negocio_id, tienda_id, vendedor_id,
                    comprador_id, cantidad, precio_unitario_cents, venta_cents, orden_creada_en)
                 VALUES ($1::uuid, 'of-1', $2::uuid, $3::uuid, $4::uuid, NULL,
                         $5::uuid, 1, $6, $6, $7::timestamptz)",
            )
            .bind(order_id)
            .bind(empresa)
            .bind(negocio)
            .bind(Uuid::new_v4())
            .bind(comprador)
            .bind(amount)
            .bind(date)
            .execute(&pool)
            .await
            .expect("hecho");
        }

        let consumidor = AnalyticsConsumer::nuevo(
            Arc::clone(&db),
            Arc::new(OrdenFija {
                orden: OrdenInterna {
                    comprador_id: Some(comprador.to_string()),
                    creado_en: Some("2026-06-10T10:00:00Z".to_string()),
                    items: vec![item(empresa, negocio, Uuid::new_v4(), "of-2", 1)],
                },
            }),
        );
        let directa = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "venta.directa.acreditada",
            "data": {
                "order_id": Uuid::new_v4().to_string(),
                "linea_clave": "of-directa",
                "empresa_id": empresa.to_string(),
                "negocio_id": negocio.to_string(),
                "base_cents": 500,
                "impuesto_cents": 75,
                "participacion_empresa_cents": 35
            }
        });
        consumidor.manejar(directa.clone()).await.expect("directa");
        consumidor
            .manejar(directa)
            .await
            .expect("directa idempotente");
        let (comision, empresario): (i64, i64) = sqlx::query_as(
            "SELECT comision_cents, monto_empresario_cents
               FROM analytics.comisiones
              WHERE empresa_id = $1::uuid AND linea_clave = 'of-directa'",
        )
        .bind(empresa)
        .fetch_one(&pool)
        .await
        .expect("comision directa");
        assert_eq!(comision, 0);
        assert_eq!(empresario, 500);

        let resumen = analytics_service::analitica::resumen_empresa_inicio(
            &db,
            &empresa.to_string(),
            None,
            Some("2026-01-01"),
            Some("2026-12-31"),
        )
        .await
        .expect("resumen inicio");
        assert_eq!(resumen["comercial"]["totales"]["ordenes"], 2);
        assert_eq!(resumen["comercial"]["totales"]["clientes_unicos"], 1);
        assert_eq!(resumen["comercial"]["totales"]["ventas_cents"], 3_000);
        assert_eq!(resumen["comercial"]["totales"]["comisiones_cents"], 0);
        assert_eq!(
            resumen["comercial"]["evolucion"].as_array().map(Vec::len),
            Some(2)
        );
        assert!(resumen["actualizado_en"].as_str().is_some());
    })
    .await;
}

#[tokio::test]
async fn debe_guardar_y_ejecutar_reportes() {
    __core_engine_en_contexto(async {
        use chrono::{Duration, Utc};
        let _guard = DB_LOCK.lock().await;
        let Some((db, _pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let empresa = Uuid::new_v4().to_string();
        let reporte = analytics_service::reportes::crear(
            &db,
            &empresa,
            &Uuid::new_v4().to_string(),
            analytics_service::reportes::NuevoReporte {
                nombre: "Cohortes".to_string(),
                tipo: "cohortes".to_string(),
                formato: "csv".to_string(),
                frecuencia: "diaria".to_string(),
                destino: "ops@test.dev".to_string(),
                proxima_ejecucion: (Utc::now() - Duration::minutes(1)).to_rfc3339(),
                negocio_id: None,
            },
        )
        .await
        .expect("reporte");
        let id = reporte["id"].as_str().expect("id").to_string();
        let ejecucion = analytics_service::reportes::ejecutar(&db, &empresa, &id)
            .await
            .expect("ejecutar");
        assert_eq!(ejecucion["estado"], "ok");
        assert!(ejecucion["contenido"]
            .as_str()
            .expect("contenido")
            .starts_with("cohorte,indice"));
        assert_eq!(
            analytics_service::reportes::ejecuciones(&db, &empresa, &id)
                .await
                .expect("historial")
                .len(),
            1
        );
    })
    .await
}

#[tokio::test]
async fn debe_netear_devoluciones_y_cancelaciones_en_ventas_y_comisiones() {
    __core_engine_en_contexto(async {

        let _guard = DB_LOCK.lock().await;
        let Some((db, pool)) = preparar().await else {
            return;
        };
        let empresa = Uuid::new_v4();
        let negocio = Uuid::new_v4();
        let tienda = Uuid::new_v4();
        let comprador = Uuid::new_v4();
        let oferta = Uuid::new_v4();
        let order_id = Uuid::new_v4();
        let orden = OrdenInterna {
            comprador_id: Some(comprador.to_string()),
            creado_en: Some("2026-06-01T10:00:00Z".to_string()),
            items: vec![item(empresa, negocio, tienda, &oferta.to_string(), 2)],
        };
        let consumidor = AnalyticsConsumer::nuevo(
            Arc::clone(&db),
            Arc::new(OrdenFija {
                orden: orden.clone(),
            }),
        );
        consumidor
            .manejar(json!({
                "event_id": Uuid::new_v4().to_string(),
                "tipo": "order.completado",
                "data": { "order_id": order_id.to_string() }
            }))
            .await
            .expect("venta");
        consumidor
            .manejar(json!({
                "event_id": Uuid::new_v4().to_string(),
                "tipo": "comision.acreditada",
                "data": {
                    "order_id": order_id.to_string(),
                    "linea_clave": oferta.to_string(),
                    "empresa_id": empresa.to_string(),
                    "negocio_id": negocio.to_string(),
                    "tienda_id": tienda.to_string(),
                    "vendedor_id": Uuid::new_v4().to_string(),
                    "monto_cents": 120,
                    "monto_vendedor_cents": 1080,
                    "monto_empresario_cents": 800,
                    "participacion_porcentaje": 60
                }
            }))
            .await
            .expect("comision");

        let devolucion = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "devolucion.recibida",
            "data": {
                "order_id": order_id.to_string(),
                "devolucion_id": Uuid::new_v4().to_string(),
                "items": [{
                    "linea_clave": oferta.to_string(),
                    "sku": "SKU-1",
                    "cantidad": 1,
                    "monto_cents": 1000
                }]
            }
        });
        consumidor
            .manejar(devolucion.clone())
            .await
            .expect("devolucion");
        consumidor
            .manejar(devolucion)
            .await
            .expect("devolucion idempotente");

        let resumen =
            analytics_service::analitica::resumen_negocios(&db, &empresa.to_string(), None, None, None)
                .await
                .expect("resumen");
        assert_eq!(resumen["totales"]["ventas_cents"], 1000);
        assert_eq!(resumen["totales"]["comisiones_cents"], 60);

        let ajustes: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM analytics.hechos_venta
              WHERE order_id = $1 AND tipo = 'devolucion'",
        )
        .bind(order_id)
        .fetch_one(&pool)
        .await
        .expect("ajustes");
        assert_eq!(ajustes, 1);

        let neto: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(venta_cents), 0)::bigint FROM analytics.hechos_venta WHERE order_id = $1",
        )
        .bind(order_id)
        .fetch_one(&pool)
        .await
        .expect("neto");
        assert_eq!(
            neto, 1000,
            "la devolución debe dejar 1000 antes de cancelar"
        );

        // Cancelación completa: deja la orden en cero y es idempotente.
        let cancelacion = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "devolucion.solicitada",
            "data": { "order_id": order_id.to_string(), "motivo": "cancelada" }
        });
        consumidor
            .manejar(cancelacion.clone())
            .await
            .expect("cancelacion");
        consumidor
            .manejar(cancelacion)
            .await
            .expect("cancelacion idempotente");
        let resumen =
            analytics_service::analitica::resumen_negocios(&db, &empresa.to_string(), None, None, None)
                .await
                .expect("resumen cancelado");
        assert_eq!(resumen["totales"]["ventas_cents"], 0);
        assert_eq!(resumen["totales"]["comisiones_cents"], 0);

        })
        .await
}

#[tokio::test]
async fn debe_entregar_los_reportes_por_webhook() {
    __core_engine_en_contexto(async {
        use axum::{routing::post, Json, Router};
        use std::sync::Arc as StdArc;
        let _guard = DB_LOCK.lock().await;
        let Some((db, pool)) = preparar().await else {
            return;
        };
        let recibido = StdArc::new(tokio::sync::Mutex::new(Vec::<serde_json::Value>::new()));
        let estado = StdArc::clone(&recibido);
        let app = Router::new().route(
            "/webhook",
            post(move |Json(cuerpo): Json<serde_json::Value>| {
                let estado = StdArc::clone(&estado);
                async move {
                    estado.lock().await.push(cuerpo);
                    axum::http::StatusCode::OK
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let direccion = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let empresa = Uuid::new_v4().to_string();
        let reporte = analytics_service::reportes::crear(
            &db,
            &empresa,
            &Uuid::new_v4().to_string(),
            analytics_service::reportes::NuevoReporte {
                nombre: "Webhook".to_string(),
                tipo: "analitica".to_string(),
                formato: "json".to_string(),
                frecuencia: "diaria".to_string(),
                destino: format!("http://{direccion}/webhook"),
                proxima_ejecucion: chrono::Utc::now().to_rfc3339(),
                negocio_id: None,
            },
        )
        .await
        .expect("reporte");
        let id = reporte["id"].as_str().expect("id").to_string();
        let ejecucion = analytics_service::reportes::ejecutar(&db, &empresa, &id)
            .await
            .expect("ejecutar");
        assert_eq!(ejecucion["entrega_estado"], "entregado");
        assert_eq!(recibido.lock().await.len(), 1);
        let guardado: String = sqlx::query_scalar(
            "SELECT entrega_estado FROM analytics.reporte_ejecuciones WHERE id = $1::uuid",
        )
        .bind(ejecucion["id"].as_str().expect("id"))
        .fetch_one(&pool)
        .await
        .expect("estado");
        assert_eq!(guardado, "entregado");
    })
    .await
}

fn __core_engine_contexto_pruebas() -> analytics_service::logs::ContextoCorrelacion {
    analytics_service::logs::ContextoCorrelacion {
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
    analytics_service::logs::ejecutar_con_contexto(__core_engine_contexto_pruebas(), futuro).await
}

#[tokio::test]
async fn no_debe_proyectar_venta_si_falla_el_registro_de_idempotencia() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some((db, pool)) = preparar().await else {
            return;
        };
        let event_id = Uuid::new_v4();
        let order_id = Uuid::new_v4();
        let orden = OrdenInterna {
            comprador_id: Some(Uuid::new_v4().to_string()),
            creado_en: Some("2026-06-01T10:00:00Z".to_string()),
            items: vec![item(
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
                &Uuid::new_v4().to_string(),
                1,
            )],
        };
        let consumidor = AnalyticsConsumer::nuevo(Arc::clone(&db), Arc::new(OrdenFija { orden }));
        let trigger = format!(
            "CREATE OR REPLACE FUNCTION analytics.fn_test_fallar_evento_procesado()
             RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
               IF NEW.event_id = '{event_id}'::uuid THEN
                 RAISE EXCEPTION 'fallo simulado al registrar event_id';
               END IF;
               RETURN NEW;
             END;
             $$;
             DROP TRIGGER IF EXISTS fail_evento_procesado ON analytics.eventos_procesados;
             CREATE TRIGGER fail_evento_procesado
               BEFORE INSERT ON analytics.eventos_procesados
               FOR EACH ROW EXECUTE FUNCTION analytics.fn_test_fallar_evento_procesado();"
        );
        sqlx::raw_sql(&trigger)
            .execute(&pool)
            .await
            .expect("trigger de fallo");
        let evento = json!({
            "event_id": event_id.to_string(),
            "tipo": "order.completado",
            "data": { "order_id": order_id.to_string() }
        });
        let _error = consumidor
            .manejar(evento.clone())
            .await
            .expect_err("el claim debe fallar");
        let hechos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM analytics.hechos_venta WHERE order_id = $1",
        )
        .bind(order_id)
        .fetch_one(&pool)
        .await
        .expect("hechos");
        assert_eq!(hechos, 0);
        sqlx::raw_sql(
            "DROP TRIGGER fail_evento_procesado ON analytics.eventos_procesados;
             DROP FUNCTION analytics.fn_test_fallar_evento_procesado();",
        )
        .execute(&pool)
        .await
        .expect("limpiar trigger");
        consumidor
            .manejar(evento)
            .await
            .expect("reintento tras limpiar fallo");
        let hechos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM analytics.hechos_venta WHERE order_id = $1",
        )
        .bind(order_id)
        .fetch_one(&pool)
        .await
        .expect("hechos finales");
        assert_eq!(hechos, 1);
    })
    .await
}
