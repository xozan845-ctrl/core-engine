//! Pruebas de integración contra PostgreSQL (solo si `TEST_DATABASE_URL` está
//! definida). El runner de CI las ejecuta con la BD efímera.

use async_trait::async_trait;
use commissions_service::clients::{ItemOrden, KpisNoDisponible, OrdenInterna, Ordenes};
use commissions_service::comisiones::{Comisiones, DatosLinea, DatosPago};
use commissions_service::db::Db;
use commissions_service::liquidaciones::{Liquidaciones, LiquidacionesPort, Periodo};
use commissions_service::outbox::Outbox;
use commissions_service::pedidos::PedidosConsumer;
use commissions_service::reportes::ReportesPort;
use serde_json::Value;
use sqlx::PgPool;
use std::sync::Arc;
use tokio::sync::OnceCell;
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

struct OrdenFija {
    orden: OrdenInterna,
}

#[async_trait]
impl Ordenes for OrdenFija {
    async fn obtener(&self, _order_id: &str) -> Option<OrdenInterna> {
        Some(self.orden.clone())
    }
}

fn item(empresa: Uuid, tienda: Uuid, vendedor: Uuid, oferta: Uuid) -> ItemOrden {
    ItemOrden {
        oferta_id: oferta.to_string(),
        vendedor_id: Some(vendedor.to_string()),
        empresa_id: Some(empresa.to_string()),
        negocio_id: None,
        tienda_id: Some(tienda.to_string()),
        precio_base_unitario_cents: 100_000,
        comision: true,
        precio_unitario_cents: 115_000,
        cantidad: 1,
        descuento_cents: 0,
        descuento_cupon_cents: 0,
        participacion_empresa_bps: 0,
        participacion_empresa_cents: 1_050,
        impuesto_cents: 0,
        total_linea_cents: 0,
    }
}

#[tokio::test]
async fn debe_acreditar_una_linea_una_sola_vez_y_con_los_montos_de_rn04() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let comisiones = Comisiones::nueva(Arc::clone(&db), 0.12);
        let order_id = Uuid::new_v4().to_string();
        let datos = DatosLinea {
            order_id: order_id.clone(),
            linea_clave: "of-1".into(),
            empresa_id: Uuid::new_v4().to_string(),
            negocio_id: None,
            tienda_id: Uuid::new_v4().to_string(),
            vendedor_id: Uuid::new_v4().to_string(),
            venta_cents: 115_000,
            base_cents: 100_000,
            participacion_empresa_porcentaje: Some(7),
            cantidad: 1,
        };
        let mut tx = db.transaccion().await.expect("tx");
        let primera = comisiones
            .acreditar_linea_con_participacion(&mut tx, &datos, 1_050, true)
            .await
            .expect("acreditar")
            .expect("primera");
        tx.commit().await.expect("commit");
        assert_eq!(primera.comision_cents, 1_800);
        assert_eq!(primera.monto_vendedor_cents, 12_150);
        assert_eq!(primera.monto_empresario_cents, Some(100_000));
        assert_eq!(primera.participacion_empresa_cents, 1_050);
        assert_eq!(primera.estado, "acreditada");
        assert!(primera.creado_en.ends_with('Z'));

        let mut tx = db.transaccion().await.expect("tx");
        let segunda = comisiones
            .acreditar_linea_con_participacion(&mut tx, &datos, 1_050, true)
            .await
            .expect("acreditar de nuevo");
        tx.commit().await.expect("commit");
        assert!(segunda.is_none(), "idempotencia por orden y linea");

        let filas: Vec<(Uuid, i32)> = sqlx::query_as(
            "SELECT id, comision_cents FROM commissions.comisiones WHERE order_id = $1",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .fetch_all(&pool)
        .await
        .expect("consulta");
        assert_eq!(filas.len(), 1);
        assert_eq!(filas[0].1, 1_800);

        db.pool().close().await;
        pool.close().await;
    })
    .await
}

#[tokio::test]
async fn debe_compensar_una_devolucion_una_sola_vez() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let comisiones = Comisiones::nueva(Arc::clone(&db), 0.12);
        let order_id = Uuid::new_v4().to_string();
        let empresa = Uuid::new_v4();
        let datos = DatosLinea {
            order_id: order_id.clone(),
            linea_clave: "of-2".into(),
            empresa_id: empresa.to_string(),
            negocio_id: None,
            tienda_id: Uuid::new_v4().to_string(),
            vendedor_id: Uuid::new_v4().to_string(),
            venta_cents: 10_000,
            base_cents: 5_000,
            participacion_empresa_porcentaje: None,
            cantidad: 1,
        };
        let mut tx = db.transaccion().await.expect("tx");
        comisiones
            .acreditar_linea(&mut tx, &datos)
            .await
            .expect("acreditar")
            .expect("comision");
        comisiones
            .compensar(&mut tx, &order_id, "devolucion aprobada")
            .await
            .expect("compensar");
        tx.commit().await.expect("commit");

        let mut tx = db.transaccion().await.expect("tx");
        comisiones
            .compensar(&mut tx, &order_id, "devolucion aprobada")
            .await
            .expect("compensar de nuevo");
        tx.commit().await.expect("commit");

        let filas: Vec<(i32, i32, String)> = sqlx::query_as(
            "SELECT monto_cents, monto_empresario_cents, motivo
             FROM commissions.compensaciones_devoluciones WHERE order_id = $1",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .fetch_all(&pool)
        .await
        .expect("compensaciones");
        assert_eq!(filas.len(), 1, "una devolucion no duplica la compensacion");
        assert_eq!(filas[0].0, -4_400);
        assert_eq!(filas[0].1, -5_000);
        assert_eq!(filas[0].2, "devolucion aprobada");

        let estado: (String,) =
            sqlx::query_as("SELECT estado FROM commissions.comisiones WHERE order_id = $1")
                .bind(Uuid::parse_str(&order_id).expect("uuid"))
                .fetch_one(&pool)
                .await
                .expect("estado");
        assert_eq!(estado.0, "compensada");

        db.pool().close().await;
        pool.close().await;
    })
    .await
}

#[tokio::test]
async fn debe_registrar_el_pago_una_sola_vez_por_orden() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let comisiones = Comisiones::nueva(Arc::clone(&db), 0.12);
        let order_id = Uuid::new_v4().to_string();
        let mut tx = db.transaccion().await.expect("tx");
        let primero = comisiones
            .registrar_pago(
                &mut tx,
                &DatosPago {
                    order_id: order_id.clone(),
                    monto_cents: 2_500,
                    metodo: "simulado".to_string(),
                    ..DatosPago::default()
                },
            )
            .await
            .expect("pago");
        let segundo = comisiones
            .registrar_pago(
                &mut tx,
                &DatosPago {
                    order_id: order_id.clone(),
                    monto_cents: 9_999,
                    metodo: "simulado".to_string(),
                    ..DatosPago::default()
                },
            )
            .await
            .expect("pago repetido");
        tx.commit().await.expect("commit");
        assert_eq!(primero.id, segundo.id);
        assert_eq!(segundo.monto_cents, 2_500);
        assert_eq!(segundo.estado, "procesado");
        assert_eq!(segundo.metodo, "simulado");
        let total: (i64,) =
            sqlx::query_as("SELECT COUNT(*)::bigint FROM commissions.pagos WHERE order_id = $1")
                .bind(Uuid::parse_str(&order_id).expect("uuid"))
                .fetch_one(&pool)
                .await
                .expect("conteo");
        assert_eq!(total.0, 1);

        db.pool().close().await;
        pool.close().await;
    })
    .await
}

#[tokio::test]
async fn debe_consolidar_el_corte_quincenal_por_vendedor_y_empresa() {
    __core_engine_en_contexto(async {

        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let v1 = Uuid::new_v4();
        let v2 = Uuid::new_v4();
        let e1 = Uuid::new_v4();
        let e2 = Uuid::new_v4();
        // Periodo aleatorio para aislar la prueba de ejecuciones anteriores.
        let entropia = Uuid::new_v4().as_u128();
        let anio = 2040 + (entropia % 30) as i32;
        let mes = 1 + ((entropia >> 8) % 12) as u32;
        let fecha = format!("{anio:04}-{mes:02}-10");
        let inicio = format!("{anio:04}-{mes:02}-01");
        let fin = format!("{anio:04}-{mes:02}-15");
        for (vendedor, empresa, venta, comision, mv, me, participacion_empresa) in [
            (v1, e1, 10_000_i32, 1_200_i32, 5_280_i32, 3_520_i32, 300_i32),
            (v1, e1, 5_000, 600, 2_640, 1_760, 200),
            (v2, e2, 20_000, 2_400, 10_560, 7_040, 400),
        ] {
            sqlx::query(
                "INSERT INTO commissions.comisiones
                    (id, order_id, linea_clave, empresa_id, tienda_id, vendedor_id, venta_cents,
                     comision_cents, monto_vendedor_cents, monto_empresario_cents,
                     participacion_empresa_cents, estado, creado_en)
                 VALUES (gen_random_uuid(), $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'acreditada', $11::date)",
            )
            .bind(Uuid::new_v4())
            .bind(format!("of-{}", Uuid::new_v4()))
            .bind(empresa)
            .bind(Uuid::new_v4())
            .bind(vendedor)
            .bind(venta)
            .bind(comision)
            .bind(mv)
            .bind(me)
            .bind(participacion_empresa)
            .bind(&fecha)
            .execute(&pool)
            .await
            .expect("comision");
        }
        sqlx::query(
            "INSERT INTO commissions.compensaciones_devoluciones
                (id, comision_id, order_id, vendedor_id, empresa_id, monto_cents,
                 monto_empresario_cents, monto_participacion_empresa_cents, motivo, creado_en)
             VALUES (gen_random_uuid(), NULL, $1, $2, $3, -100, -20, -25, 'devolucion', $4::date)",
        )
        .bind(Uuid::new_v4())
        .bind(v1)
        .bind(e1)
        .bind(format!("{anio:04}-{mes:02}-12"))
        .execute(&pool)
        .await
        .expect("compensacion");

        let liquidaciones = Liquidaciones::nueva(Arc::clone(&db));
        let filas = liquidaciones
            .cerrar_periodo(Periodo {
                inicio: inicio.clone(),
                fin: fin.clone(),
            })
            .await
            .expect("corte");
        assert_eq!(filas.len(), 2);
        let mut por_vendedor: Vec<(String, i64)> = filas
            .iter()
            .map(|fila| (fila.vendedor_id.clone(), fila.monto_cents))
            .collect();
        por_vendedor.sort();
        let mut esperado = vec![
            (v1.to_string(), 5_280 + 2_640 - 100),
            (v2.to_string(), 10_560),
        ];
        esperado.sort();
        assert_eq!(por_vendedor, esperado);
        assert!(filas
            .iter()
            .all(|fila| fila.periodo_inicio.starts_with(&inicio)));

        let empresas: Vec<(i32,)> = sqlx::query_as(
            "SELECT monto_cents FROM commissions.liquidaciones_empresas
             WHERE empresa_id = ANY($1) ORDER BY monto_cents",
        )
        .bind(vec![e1, e2])
        .fetch_all(&pool)
        .await
        .expect("liquidaciones empresa");
        assert_eq!(
            empresas,
            vec![(1_760 + 3_520 + 200 + 300 - 20 - 25,), (7_040 + 400,)]
        );

        let pagada = liquidaciones
            .marcar_pagada(&filas[0].id)
            .await
            .expect("pagar")
            .expect("liquidacion");
        assert_eq!(pagada.estado, "pagada");

        db.pool().close().await;
        pool.close().await;

        })
        .await
}

#[tokio::test]
async fn debe_procesar_el_evento_de_orden_completada_una_sola_vez() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let order_id = Uuid::new_v4();
        let orden = OrdenInterna {
            total_cents: 115_000,
            items: vec![item(
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
            )],
        };
        let comisiones = Arc::new(Comisiones::nueva(Arc::clone(&db), 0.12));
        let consumidor = PedidosConsumer::nuevo(
            Arc::clone(&db),
            Arc::clone(&comisiones),
            Outbox::nueva("commissions.outbox"),
            Arc::new(OrdenFija { orden }),
        );
        let evento = serde_json::json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "order.completado",
            "ocurrido_en": "2026-09-01T00:00:00.000Z",
            "data": { "order_id": order_id.to_string(), "entregado_en": "2026-09-01T00:00:00.000Z" }
        });
        consumidor.manejar(evento.clone()).await.expect("primera");
        consumidor.manejar(evento).await.expect("segunda");

        let comisiones_filas: (i64,) = sqlx::query_as(
            "SELECT COUNT(*)::bigint FROM commissions.comisiones WHERE order_id = $1",
        )
        .bind(order_id)
        .fetch_one(&pool)
        .await
        .expect("conteo comisiones");
        assert_eq!(comisiones_filas.0, 1);
        let outbox: (i64,) = sqlx::query_as(
            "SELECT COUNT(*)::bigint FROM commissions.outbox
             WHERE tipo = 'comision.acreditada' AND payload->'data'->>'order_id' = $1",
        )
        .bind(order_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("conteo outbox");
        assert_eq!(outbox.0, 1);

        db.pool().close().await;
        pool.close().await;
    })
    .await
}

#[tokio::test]
async fn debe_registrar_la_venta_directa_para_cerrar_fondos_por_liquidar() {
    __core_engine_en_contexto(async {

        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let order_id = Uuid::new_v4();
        let empresa_id = Uuid::new_v4();
        let mut linea = item(empresa_id, Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        linea.vendedor_id = None;
        linea.comision = false;
        linea.impuesto_cents = 1_500;
        let orden = OrdenInterna {
            total_cents: 116_500,
            items: vec![linea],
        };
        let comisiones = Arc::new(Comisiones::nueva(Arc::clone(&db), 0.12));
        let consumidor = PedidosConsumer::nuevo(
            Arc::clone(&db),
            comisiones,
            Outbox::nueva("commissions.outbox"),
            Arc::new(OrdenFija { orden }),
        );
        consumidor
            .manejar(serde_json::json!({
                "event_id": Uuid::new_v4().to_string(),
                "tipo": "order.completado",
                "ocurrido_en": "2026-09-01T00:00:00.000Z",
                "data": { "order_id": order_id.to_string(), "entregado_en": "2026-09-01T00:00:00.000Z" }
            }))
            .await
            .expect("consumir venta directa");

        let comisiones_filas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM commissions.comisiones WHERE order_id = $1",
        )
        .bind(order_id)
        .fetch_one(&pool)
        .await
        .expect("conteo comisiones");
        assert_eq!(comisiones_filas, 0);
        let evento: Value = sqlx::query_scalar(
            "SELECT payload FROM commissions.outbox
              WHERE tipo = 'venta.directa.acreditada'
                AND payload->'data'->>'order_id' = $1",
        )
        .bind(order_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("evento venta directa");
        assert_eq!(evento["data"]["empresa_id"], empresa_id.to_string());
        assert_eq!(evento["data"]["base_cents"], 115_000);
        assert_eq!(evento["data"]["impuesto_cents"], 1_500);

        db.pool().close().await;
        pool.close().await;

        })
        .await
}

#[tokio::test]
async fn debe_registrar_pago_y_compensar_por_eventos() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let order_id = Uuid::new_v4();
        let orden = OrdenInterna {
            total_cents: 10_000,
            items: vec![item(
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
            )],
        };
        let comisiones = Arc::new(Comisiones::nueva(Arc::clone(&db), 0.12));
        let consumidor = PedidosConsumer::nuevo(
            Arc::clone(&db),
            comisiones,
            Outbox::nueva("commissions.outbox"),
            Arc::new(OrdenFija { orden }),
        );
        let pago_id = Uuid::new_v4();
        let devolucion_id = Uuid::new_v4();
        let pago = serde_json::json!({
            "event_id": pago_id.to_string(),
            "tipo": "payment.procesado",
            "data": { "order_id": order_id.to_string(), "monto_cents": 10_000 }
        });
        let devolucion = serde_json::json!({
            "event_id": devolucion_id.to_string(),
            "tipo": "devolucion.solicitada",
            "data": { "order_id": order_id.to_string(), "motivo": "cliente devuelve" }
        });
        consumidor.manejar(pago).await.expect("pago");
        consumidor.manejar(devolucion).await.expect("devolucion");
        let pagos: (i64,) =
            sqlx::query_as("SELECT COUNT(*)::bigint FROM commissions.pagos WHERE order_id = $1")
                .bind(order_id)
                .fetch_one(&pool)
                .await
                .expect("pagos");
        assert_eq!(pagos.0, 1);
        let eventos: (i64,) = sqlx::query_as(
            "SELECT COUNT(*)::bigint FROM commissions.eventos_procesados WHERE event_id = ANY($1)",
        )
        .bind(vec![pago_id, devolucion_id])
        .fetch_one(&pool)
        .await
        .expect("eventos");
        assert_eq!(eventos.0, 2);

        let reportes = commissions_service::reportes::Reportes::nueva(
            Arc::clone(&db),
            Arc::new(KpisNoDisponible),
        );
        let kpis = reportes.kpis().await.expect("kpis");
        assert!(kpis.gmv_mes_cents >= 0);
        assert!(kpis.pedidos_mes >= 1);

        db.pool().close().await;
        pool.close().await;
    })
    .await
}

#[tokio::test]
async fn debe_reportar_ventas_y_comisiones_por_negocio() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let empresa = Uuid::new_v4();
        let negocio_a = Uuid::new_v4();
        let negocio_b = Uuid::new_v4();
        for (negocio, venta, comision) in [
            (negocio_a, 10_000, 1_200),
            (negocio_a, 5_000, 600),
            (negocio_b, 8_000, 960),
        ] {
            sqlx::query(
                "INSERT INTO commissions.comisiones
                   (order_id, linea_clave, empresa_id, negocio_id, tienda_id, vendedor_id,
                    venta_cents, comision_cents, monto_vendedor_cents, monto_empresario_cents)
                 VALUES ($1, 'of-1', $2, $3, $4, $5, $6, $7, $6 - $7, 0)",
            )
            .bind(Uuid::new_v4())
            .bind(empresa)
            .bind(negocio)
            .bind(Uuid::new_v4())
            .bind(Uuid::new_v4())
            .bind(venta)
            .bind(comision)
            .execute(&pool)
            .await
            .expect("comision");
        }
        let reportes = commissions_service::reportes::Reportes::nueva(
            Arc::clone(&db),
            Arc::new(KpisNoDisponible),
        );
        let filas = reportes
            .por_negocio(&empresa.to_string(), None, None, None)
            .await
            .expect("reporte por negocio");
        assert_eq!(filas.len(), 2);
        let total: i64 = filas
            .iter()
            .filter_map(|fila| fila["ventas_cents"].as_i64())
            .sum();
        assert_eq!(total, 23_000);
        let comisiones: i64 = filas
            .iter()
            .filter_map(|fila| fila["comisiones_cents"].as_i64())
            .sum();
        assert_eq!(comisiones, 2_760);
        let empresario: i64 = filas
            .iter()
            .filter_map(|fila| fila["empresario_cents"].as_i64())
            .sum();
        assert_eq!(empresario, 0);
    })
    .await
}

#[tokio::test]

async fn debe_compensar_una_devolucion_parcial_proporcional() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let comisiones = Comisiones::nueva(Arc::clone(&db), 0.12);
        let order_id = Uuid::new_v4().to_string();
        let datos = DatosLinea {
            order_id: order_id.clone(),
            linea_clave: "of-rma".into(),
            empresa_id: Uuid::new_v4().to_string(),
            negocio_id: None,
            tienda_id: Uuid::new_v4().to_string(),
            vendedor_id: Uuid::new_v4().to_string(),
            venta_cents: 40_000,
            base_cents: 30_000,
            participacion_empresa_porcentaje: None,
            cantidad: 4,
        };
        let mut tx = db.transaccion().await.expect("tx");
        let comision = comisiones
            .acreditar_linea_con_participacion(&mut tx, &datos, 1_200, false)
            .await
            .expect("acreditar sin comisión de plataforma")
            .expect("comision");
        assert_eq!(comision.comision_cents, 0);
        assert_eq!(comision.participacion_empresa_cents, 1_200);
        comisiones
            .compensar_linea(&mut tx, &order_id, "of-rma", 2, "devolucion parcial")
            .await
            .expect("compensar");
        tx.commit().await.expect("commit");

        let fila: (i64, i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(monto_cents), 0)::bigint,
                    COALESCE(SUM(monto_empresario_cents), 0)::bigint,
                    COALESCE(SUM(monto_participacion_empresa_cents), 0)::bigint
               FROM commissions.compensaciones_devoluciones WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .fetch_one(&pool)
        .await
        .expect("compensacion");
        assert_eq!(fila.0, -(comision.monto_vendedor_cents / 2));
        assert_eq!(fila.1, -(comision.monto_empresario_cents.unwrap_or(0) / 2));
        assert_eq!(fila.2, -(comision.participacion_empresa_cents / 2));

        let estado: String = sqlx::query_scalar(
            "SELECT estado FROM commissions.comisiones WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .fetch_one(&pool)
        .await
        .expect("estado");
        assert_eq!(estado, "acreditada");

        db.pool().close().await;
        pool.close().await;
    })
    .await
}

#[tokio::test]
async fn debe_tope_la_compensacion_acumulada_a_la_cantidad_original() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let comisiones = Comisiones::nueva(Arc::clone(&db), 0.12);
        let order_id = Uuid::new_v4().to_string();
        let datos = DatosLinea {
            order_id: order_id.clone(),
            linea_clave: "of-tope".into(),
            empresa_id: Uuid::new_v4().to_string(),
            negocio_id: None,
            tienda_id: Uuid::new_v4().to_string(),
            vendedor_id: Uuid::new_v4().to_string(),
            venta_cents: 40_000,
            base_cents: 30_000,
            participacion_empresa_porcentaje: None,
            cantidad: 4,
        };
        let mut tx = db.transaccion().await.expect("tx");
        let comision = comisiones
            .acreditar_linea(&mut tx, &datos)
            .await
            .expect("acreditar")
            .expect("comision");
        comisiones
            .compensar_linea(&mut tx, &order_id, "of-tope", 3, "primera")
            .await
            .expect("primera compensacion");
        comisiones
            .compensar_linea(&mut tx, &order_id, "of-tope", 3, "segunda")
            .await
            .expect("segunda compensacion");
        tx.commit().await.expect("commit");

        let total: (i64, i64, i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(cantidad), 0)::bigint,
                    COALESCE(-SUM(monto_cents), 0)::bigint,
                    COALESCE(-SUM(monto_empresario_cents), 0)::bigint,
                    COALESCE(-SUM(monto_comision_cents), 0)::bigint
               FROM commissions.compensaciones_devoluciones WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .fetch_one(&pool)
        .await
        .expect("compensaciones");
        assert_eq!(total.0, 4);
        assert_eq!(total.1, comision.monto_vendedor_cents);
        assert_eq!(total.2, comision.monto_empresario_cents.unwrap_or(0));
        assert_eq!(total.3, comision.comision_cents);

        db.pool().close().await;
        pool.close().await;
    })
    .await
}

#[tokio::test]
async fn debe_compensar_la_linea_completa_y_ser_idempotente() {
    __core_engine_en_contexto(async {

        let Some((db, pool)) = preparar().await else {
            return;
        };
        let comisiones = Comisiones::nueva(Arc::clone(&db), 0.12);
        let order_id = Uuid::new_v4().to_string();
        let datos = DatosLinea {
            order_id: order_id.clone(),
            linea_clave: "of-full".into(),
            empresa_id: Uuid::new_v4().to_string(),
            negocio_id: None,
            tienda_id: Uuid::new_v4().to_string(),
            vendedor_id: Uuid::new_v4().to_string(),
            venta_cents: 10_000,
            base_cents: 5_000,
            participacion_empresa_porcentaje: None,
            cantidad: 2,
        };
        let mut tx = db.transaccion().await.expect("tx");
        comisiones
            .acreditar_linea(&mut tx, &datos)
            .await
            .expect("acreditar")
            .expect("comision");
        tx.commit().await.expect("commit");

        let mut tx = db.transaccion().await.expect("tx");
        comisiones
            .compensar_linea(&mut tx, &order_id, "of-full", 2, "total")
            .await
            .expect("compensar total");
        comisiones
            .compensar_linea(&mut tx, &order_id, "of-full", 2, "repetido")
            .await
            .expect("idempotente");
        comisiones
            .compensar_linea(&mut tx, &order_id, "of-full", 0, "cero")
            .await
            .expect("cero");
        comisiones
            .compensar_linea(&mut tx, &order_id, "no-existe", 1, "otra")
            .await
            .expect("sin linea");
        tx.commit().await.expect("commit");

        let estado: String =
            sqlx::query_scalar("SELECT estado FROM commissions.comisiones WHERE order_id = $1::uuid")
                .bind(Uuid::parse_str(&order_id).expect("uuid"))
                .fetch_one(&pool)
                .await
                .expect("estado");
        assert_eq!(estado, "compensada");
        let compensaciones: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM commissions.compensaciones_devoluciones WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .fetch_one(&pool)
        .await
        .expect("compensaciones");
        assert_eq!(compensaciones, 1);

        db.pool().close().await;
        pool.close().await;

        })
        .await
}

#[tokio::test]
async fn debe_consumir_la_devolucion_recibida_y_compensar_por_evento() {
    __core_engine_en_contexto(async {

        let Some((db, pool)) = preparar().await else {
            return;
        };
        let order_id = Uuid::new_v4().to_string();
        let comisiones = Arc::new(Comisiones::nueva(Arc::clone(&db), 0.12));
        let datos = DatosLinea {
            order_id: order_id.clone(),
            linea_clave: "of-event".into(),
            empresa_id: Uuid::new_v4().to_string(),
            negocio_id: None,
            tienda_id: Uuid::new_v4().to_string(),
            vendedor_id: Uuid::new_v4().to_string(),
            venta_cents: 20_000,
            base_cents: 10_000,
            participacion_empresa_porcentaje: None,
            cantidad: 2,
        };
        let mut tx = db.transaccion().await.expect("tx");
        comisiones
            .acreditar_linea(&mut tx, &datos)
            .await
            .expect("acreditar")
            .expect("comision");
        tx.commit().await.expect("commit");

        let consumidor = PedidosConsumer::nuevo(
            Arc::clone(&db),
            Arc::clone(&comisiones),
            Outbox::nueva("commissions.outbox"),
            Arc::new(OrdenFija {
                orden: OrdenInterna {
                    total_cents: 20_000,
                    items: Vec::new(),
                },
            }),
        );
        let evento = serde_json::json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "devolucion.recibida",
            "data": {
                "order_id": order_id,
                "items": [{"linea_clave": "of-event", "cantidad": 2}]
            }
        });
        consumidor.manejar(evento.clone()).await.expect("primera");
        consumidor.manejar(evento).await.expect("idempotente");

        let compensaciones: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM commissions.compensaciones_devoluciones WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .fetch_one(&pool)
        .await
        .expect("compensaciones");
        assert_eq!(compensaciones, 1);

        db.pool().close().await;
        pool.close().await;

        })
        .await
}

#[tokio::test]
async fn debe_exportar_y_purgar_el_tenant() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            return;
        };
        sqlx::raw_sql(
            "CREATE SCHEMA IF NOT EXISTS orders;
             CREATE TABLE IF NOT EXISTS orders.orden_vista (
               id uuid PRIMARY KEY, negocio_id uuid, vendedor_id uuid
             );",
        )
        .execute(&pool)
        .await
        .expect("ordenes minimas");
        let req = commissions_service::lifecycle::TenantRequest {
            empresa_id: Uuid::new_v4().to_string(),
            negocio_ids: vec![],
            usuario_ids: vec![],
        };
        let datos = commissions_service::lifecycle::exportar(db.as_ref(), &req)
            .await
            .expect("exportar");
        assert!(datos["comisiones"].is_array());
        commissions_service::lifecycle::purgar(db.as_ref(), &req)
            .await
            .expect("purgar");
    })
    .await
}

#[tokio::test]
async fn debe_servir_los_endpoints_internos_de_ciclo_de_vida() {
    __core_engine_en_contexto(async {
        use axum::extract::State;
        use axum::http::{HeaderMap, HeaderValue};
        use axum::Json;
        let Some((db, _pool)) = preparar().await else {
            return;
        };
        let config = commissions_service::config::Config::from_pairs([
            ("SERVICIO", "commissions-service"),
            ("INTERNAL_API_KEY_COMMISSIONS", "clave-interna"),
        ])
        .expect("config");
        let estado = commissions_service::state::AppState::nueva(
            config,
            commissions_service::metrics::Metrics::nueva("commissions-service"),
        )
        .con_db(Arc::clone(&db));
        assert!(estado.db().is_ok());
        let mut headers = HeaderMap::new();
        headers.insert("x-internal-key", HeaderValue::from_static("clave-interna"));
        let empresa_id = Uuid::new_v4().to_string();
        let req = || commissions_service::lifecycle::TenantRequest {
            empresa_id: empresa_id.clone(),
            negocio_ids: vec![],
            usuario_ids: vec![],
        };
        let _ = commissions_service::http::interno::exportar_tenant(
            State(estado.clone()),
            headers.clone(),
            Json(req()),
        )
        .await
        .expect("exportar http");
        let _ =
            commissions_service::http::interno::purgar_tenant(State(estado), headers, Json(req()))
                .await
                .expect("purgar http");
    })
    .await
}

#[tokio::test]
async fn debe_cerrar_dia_y_pagar_a_vendedor_y_empresa_con_retencion() {
    __core_engine_en_contexto(async {
        use commissions_service::dispersion::Dispersion;
        use serde_json::json;

        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let comisiones = Comisiones::nueva(Arc::clone(&db), 0.12);
        let liquidaciones = Arc::new(Liquidaciones::nueva(Arc::clone(&db)));
        let dispersion = Dispersion::nueva(Arc::clone(&db), liquidaciones);
        let order_id = Uuid::new_v4().to_string();
        let empresa = Uuid::new_v4().to_string();
        let vendedor = Uuid::new_v4().to_string();
        let fecha = chrono::NaiveDate::from_ymd_opt(2001, 1, 1).expect("fecha aislada");
        let mut tx = db.transaccion().await.expect("tx");
        comisiones
            .acreditar_linea(
                &mut tx,
                &DatosLinea {
                    order_id: order_id.clone(),
                    linea_clave: "of-dispersion".into(),
                    empresa_id: empresa.clone(),
                    negocio_id: None,
                    tienda_id: Uuid::new_v4().to_string(),
                    vendedor_id: vendedor.clone(),
                    venta_cents: 10_000,
                    base_cents: 5_000,
                    participacion_empresa_porcentaje: None,
                    cantidad: 1,
                },
            )
            .await
            .expect("acreditar");
        tx.commit().await.expect("commit");
        sqlx::query(
            "UPDATE commissions.comisiones SET creado_en = $2::date WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .bind(fecha)
        .execute(&pool)
        .await
        .expect("fecha aislada");

        dispersion
            .guardar_configuracion(&json!({
                "proveedor_codigo": "tilopay",
                "activo": false,
                "hora_local": "00:10",
                "minimo_cents": 0,
                "moneda": "NIO",
                "retencion_bps": 100,
            }))
            .await
            .expect("configuracion");
        let resumen = dispersion.cerrar_dia(fecha).await.expect("cerrar dia");
        assert!(resumen.payouts_creados >= 2);

        let payouts_vendedor = dispersion
            .listar_payouts(None, None, Some(("vendedor", &vendedor)))
            .await
            .expect("payouts vendedor");
        let payout_vendedor = payouts_vendedor.first().expect("payout vendedor");
        assert_eq!(payout_vendedor.monto_cents, 4_400);
        assert_eq!(payout_vendedor.retencion_cents, 44);
        assert_eq!(payout_vendedor.monto_neto_cents, 4_356);

        let payouts_empresa = dispersion
            .listar_payouts_empresa(&empresa, None)
            .await
            .expect("payouts empresa");
        let payout_empresa = payouts_empresa.first().expect("payout empresa");
        assert_eq!(payout_empresa.monto_cents, 5_000);
        assert_eq!(payout_empresa.retencion_cents, 50);
        assert_eq!(payout_empresa.monto_neto_cents, 4_950);

        let confirmado = dispersion
            .confirmar(&payout_vendedor.id, Some("ext-dispersion-1"))
            .await
            .expect("confirmar");
        assert_eq!(confirmado.estado, "confirmado");
        let estado: String = sqlx::query_scalar(
            "SELECT estado FROM commissions.liquidaciones WHERE vendedor_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&vendedor).expect("uuid"))
        .fetch_one(&pool)
        .await
        .expect("liquidacion");
        assert_eq!(estado, "pagada");

        db.pool().close().await;
        pool.close().await;
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_configuracion_cuentas_y_payouts_de_dispersion() {
    __core_engine_en_contexto(async {

        use commissions_service::dispersion::Dispersion;
        use serde_json::json;

        let Some((db, pool)) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integracion");
            return;
        };
        let comisiones = Comisiones::nueva(Arc::clone(&db), 0.12);
        let liquidaciones = Arc::new(Liquidaciones::nueva(Arc::clone(&db)));
        let dispersion = Dispersion::nueva(Arc::clone(&db), liquidaciones);
        let empresa = Uuid::new_v4().to_string();
        let vendedor = Uuid::new_v4().to_string();

        assert!(
            dispersion
                .configuracion()
                .await
                .expect("config")
                .proveedor_codigo
                == "tilopay"
        );
        for invalido in [
            json!({"proveedor_codigo": "otro"}),
            json!({"hora_local": "25:00"}),
            json!({"moneda": "NI"}),
            json!({"minimo_cents": -1}),
            json!({"retencion_bps": 20_000}),
        ] {
            let error = dispersion
                .guardar_configuracion(&invalido)
                .await
                .expect_err("configuracion invalida");
            assert_eq!(error.codigo, "VALIDACION");
        }
        let config = dispersion
            .guardar_configuracion(&json!({
                "proveedor_codigo": "tilopay",
                "activo": false,
                "hora_local": "00:20",
                "minimo_cents": 0,
                "moneda": "NIO",
                "retencion_bps": 100,
            }))
            .await
            .expect("configuracion valida");
        assert_eq!(config.hora_local, "00:20");
        assert_eq!(config.retencion_bps, 100);

        for invalido in [
            json!({"beneficiario_tipo": "otro", "beneficiario_id": empresa, "proveedor": "tilopay", "referencia_externa": "x"}),
            json!({"beneficiario_tipo": "empresa", "beneficiario_id": empresa, "proveedor": "otro", "referencia_externa": "x"}),
            json!({"beneficiario_tipo": "empresa", "beneficiario_id": empresa, "proveedor": "tilopay", "referencia_externa": ""}),
        ] {
            let error = dispersion
                .guardar_cuenta(&invalido)
                .await
                .expect_err("cuenta invalida");
            assert_eq!(error.codigo, "VALIDACION");
        }
        let cuenta = dispersion
            .guardar_cuenta(&json!({
                "beneficiario_tipo": "empresa",
                "beneficiario_id": empresa,
                "proveedor": "tilopay",
                "referencia_externa": "cta-1",
                "moneda": "NIO",
            }))
            .await
            .expect("cuenta");
        assert_eq!(cuenta.referencia_externa, "cta-1");
        let cuentas = dispersion.listar_cuentas().await.expect("cuentas");
        assert!(cuentas.iter().any(|fila| fila.id == cuenta.id));
        let actualizada = dispersion
            .guardar_cuenta(&json!({
                "beneficiario_tipo": "empresa",
                "beneficiario_id": empresa,
                "proveedor": "tilopay",
                "referencia_externa": "cta-2",
                "moneda": "NIO",
            }))
            .await
            .expect("cuenta actualizada");
        assert_eq!(actualizada.id, cuenta.id);
        assert_eq!(actualizada.referencia_externa, "cta-2");

        let order_id = Uuid::new_v4().to_string();
        let fecha = chrono::NaiveDate::from_ymd_opt(2002, 1, 2).expect("fecha aislada");
        let mut tx = db.transaccion().await.expect("tx");
        comisiones
            .acreditar_linea(
                &mut tx,
                &DatosLinea {
                    order_id: order_id.clone(),
                    linea_clave: "of-config".into(),
                    empresa_id: empresa.clone(),
                    negocio_id: None,
                    tienda_id: Uuid::new_v4().to_string(),
                    vendedor_id: vendedor.clone(),
                    venta_cents: 10_000,
                    base_cents: 5_000,
                    participacion_empresa_porcentaje: None,
                    cantidad: 1,
                },
            )
            .await
            .expect("acreditar");
        tx.commit().await.expect("commit");
        sqlx::query("UPDATE commissions.comisiones SET creado_en = $2::date WHERE order_id = $1::uuid")
            .bind(Uuid::parse_str(&order_id).expect("uuid"))
            .bind(fecha)
            .execute(&pool)
            .await
            .expect("fecha aislada");

        let resumen = dispersion.cerrar_dia(fecha).await.expect("cerrar dia");
        assert!(resumen.payouts_creados >= 2);
        let payouts_empresa = dispersion
            .listar_payouts_empresa(&empresa, None)
            .await
            .expect("payouts empresa");
        let payout = payouts_empresa.first().expect("payout empresa");
        let por_fecha = dispersion
            .listar_payouts(Some(fecha), Some("pendiente"), None)
            .await
            .expect("payouts filtrados");
        assert!(por_fecha.iter().any(|fila| fila.id == payout.id));
        let vendedor_payouts = dispersion
            .listar_payouts_vendedor(&vendedor)
            .await
            .expect("payouts vendedor");
        assert_eq!(vendedor_payouts.len(), 1);
        let fallido = dispersion
            .marcar_fallido(&payout.id, "prueba")
            .await
            .expect("fallido");
        assert_eq!(fallido.estado, "fallido");
        let envio = dispersion.enviar_pendientes().await.expect("sin activo");
        assert_eq!(envio.payouts_enviados, 0);

        db.pool().close().await;
        pool.close().await;

        })
        .await
}

fn __core_engine_contexto_pruebas() -> commissions_service::logs::ContextoCorrelacion {
    commissions_service::logs::ContextoCorrelacion {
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
    commissions_service::logs::ejecutar_con_contexto(__core_engine_contexto_pruebas(), futuro).await
}

#[tokio::test]
async fn no_debe_acreditar_comision_si_falla_el_registro_de_idempotencia() {
    __core_engine_en_contexto(async {
        let Some((db, pool)) = preparar().await else {
            return;
        };
        let order_id = Uuid::new_v4();
        let event_id = Uuid::new_v4();
        let orden = OrdenInterna {
            total_cents: 115_000,
            items: vec![item(
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
                Uuid::new_v4(),
            )],
        };
        let comisiones = Arc::new(Comisiones::nueva(Arc::clone(&db), 0.12));
        let consumidor = PedidosConsumer::nuevo(
            Arc::clone(&db),
            Arc::clone(&comisiones),
            Outbox::nueva("commissions.outbox"),
            Arc::new(OrdenFija { orden }),
        );
        let trigger = format!(
            "CREATE OR REPLACE FUNCTION commissions.fn_test_fallar_evento_procesado()
             RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
               IF NEW.event_id = '{event_id}'::uuid THEN
                 RAISE EXCEPTION 'fallo simulado al registrar event_id';
               END IF;
               RETURN NEW;
             END;
             $$;
             DROP TRIGGER IF EXISTS fail_evento_procesado ON commissions.eventos_procesados;
             CREATE TRIGGER fail_evento_procesado
               BEFORE INSERT ON commissions.eventos_procesados
               FOR EACH ROW EXECUTE FUNCTION commissions.fn_test_fallar_evento_procesado();"
        );
        sqlx::raw_sql(&trigger)
            .execute(&pool)
            .await
            .expect("trigger de fallo");
        let evento = serde_json::json!({
            "event_id": event_id.to_string(),
            "tipo": "order.completado",
            "data": { "order_id": order_id.to_string() }
        });
        let _error = consumidor
            .manejar(evento.clone())
            .await
            .expect_err("el claim debe fallar");
        let comisiones_filas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM commissions.comisiones WHERE order_id = $1",
        )
        .bind(order_id)
        .fetch_one(&pool)
        .await
        .expect("comisiones");
        let outbox: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM commissions.outbox
              WHERE payload->'data'->>'order_id' = $1",
        )
        .bind(order_id.to_string())
        .fetch_one(&pool)
        .await
        .expect("outbox");
        assert_eq!(comisiones_filas, 0);
        assert_eq!(outbox, 0);
        sqlx::raw_sql(
            "DROP TRIGGER fail_evento_procesado ON commissions.eventos_procesados;
             DROP FUNCTION commissions.fn_test_fallar_evento_procesado();",
        )
        .execute(&pool)
        .await
        .expect("limpiar trigger");
        consumidor
            .manejar(evento)
            .await
            .expect("reintento tras limpiar fallo");
        let comisiones_filas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM commissions.comisiones WHERE order_id = $1",
        )
        .bind(order_id)
        .fetch_one(&pool)
        .await
        .expect("comisiones finales");
        assert_eq!(comisiones_filas, 1);
    })
    .await
}
