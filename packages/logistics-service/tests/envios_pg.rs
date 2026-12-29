//! Pruebas de integración contra PostgreSQL (solo si `TEST_DATABASE_URL` está
//! definida). Provisionan su propio esquema `logistics` para correr en CI.

use async_trait::async_trait;
use logistics_service::auth::{CapacidadActiva, Capacidades};
use logistics_service::clients::{OrdenExterna, OrdenItemExterna, Orders, Storage};
use logistics_service::consumidor::LogisticsConsumer;
use logistics_service::db::Db;
use logistics_service::envios::{CambioConfiguracion, CambioZona, Envios, FiltroEnvios, NuevaZona};
use logistics_service::errors::ApiError;
use logistics_service::outbox::Outbox;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

struct StorageFake {
    permitido: Option<String>,
    falla: bool,
}

#[async_trait]
impl Storage for StorageFake {
    async fn objeto_activo(&self, _: &str, objeto_id: &str) -> Result<bool, ()> {
        if self.falla {
            return Err(());
        }
        Ok(self.permitido.as_deref() == Some(objeto_id))
    }
}

static DB_LOCK: Mutex<()> = Mutex::const_new(());

fn url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL").ok()
}

struct CapacidadesFijas(Vec<CapacidadActiva>);

#[async_trait]
impl Capacidades for CapacidadesFijas {
    async fn activas(
        &self,
        _empresa_id: &str,
        _requeridas: &[&str],
    ) -> Result<Vec<CapacidadActiva>, ()> {
        Ok(self.0.clone())
    }
}

#[derive(Default)]
struct OrdersFake {
    orden: Mutex<Option<OrdenExterna>>,
    avances: Mutex<Vec<Avance>>,
}

type Avance = (String, String, Option<String>, Option<String>);

#[async_trait]
impl Orders for OrdersFake {
    async fn consultar(&self, _order_id: &str) -> Result<Option<OrdenExterna>, ()> {
        Ok(self.orden.lock().await.clone())
    }

    async fn avanzar(
        &self,
        order_id: &str,
        estado: &str,
        motivo: Option<&str>,
        actor: Option<&str>,
    ) -> Result<OrdenExterna, ApiError> {
        self.avances.lock().await.push((
            order_id.to_string(),
            estado.to_string(),
            motivo.map(str::to_string),
            actor.map(str::to_string),
        ));
        let mut orden = self.orden.lock().await.clone().expect("orden");
        orden.estado = estado.to_string();
        Ok(orden)
    }
}

async fn provisionar(url: &str) {
    let pool = sqlx::PgPool::connect(url).await.expect("postgres");
    sqlx::raw_sql(
        r#"
        DROP SCHEMA IF EXISTS logistics CASCADE;
        CREATE SCHEMA logistics;
        CREATE TABLE logistics.envios (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          guia text NOT NULL UNIQUE,
          order_id uuid NOT NULL,
          monto_cents integer NOT NULL,
          estado text NOT NULL DEFAULT 'en_preparacion',
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          empresa_id uuid,
          negocio_id uuid,
          proveedor_tipo text,
          proveedor_tenant_id uuid,
          parte_id uuid,
          pod_receptor text,
          pod_notas text,
          pod_foto_objeto_id uuid,
          pod_firma_objeto_id uuid,
          pod_capturado_en timestamptz
        );
        CREATE UNIQUE INDEX idx_envios_orden_empresa
          ON logistics.envios (order_id, empresa_id);
        CREATE TABLE logistics.asignaciones_envio (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          envio_id uuid NOT NULL REFERENCES logistics.envios(id),
          proveedor_tipo_anterior text,
          proveedor_tipo_nuevo text NOT NULL,
          proveedor_tenant_id uuid NOT NULL,
          origen text NOT NULL,
          actor_usuario_id uuid,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE UNIQUE INDEX idx_asignacion_automatica_unica
          ON logistics.asignaciones_envio (envio_id) WHERE origen = 'automatica';
        CREATE TABLE logistics.envio_eventos (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          envio_id uuid NOT NULL REFERENCES logistics.envios(id) ON DELETE CASCADE,
          estado_anterior text NOT NULL,
          estado_nuevo text NOT NULL,
          motivo text,
          actor_usuario_id uuid,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE INDEX idx_envio_eventos_envio
          ON logistics.envio_eventos (envio_id, creado_en);
        CREATE TABLE logistics.eventos_procesados (
          event_id uuid PRIMARY KEY,
          tipo text NOT NULL,
          procesado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE logistics.outbox (
          event_id uuid PRIMARY KEY,
          tipo text NOT NULL,
          payload jsonb NOT NULL,
          estado text NOT NULL DEFAULT 'pendiente',
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          publicado_en timestamptz
        );
        CREATE TABLE logistics.zonas (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          negocio_id uuid,
          nombre text NOT NULL,
          codigo text NOT NULL,
          color text,
          activo boolean NOT NULL DEFAULT true,
          eliminado_en timestamptz,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE UNIQUE INDEX idx_zonas_empresa_codigo
          ON logistics.zonas (empresa_id, lower(codigo))
          WHERE eliminado_en IS NULL;
        CREATE TABLE logistics.configuracion (
          empresa_id uuid PRIMARY KEY,
          nombre_operacion text NOT NULL DEFAULT 'Operación logística',
          telefono_contacto text,
          correo_contacto text,
          hora_corte text,
          permitir_contraentrega boolean NOT NULL DEFAULT false,
          notificar_incidencias boolean NOT NULL DEFAULT true,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE logistics.dead_letters (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          cola text NOT NULL,
          routing_key text NOT NULL,
          payload bytea NOT NULL,
          headers jsonb NOT NULL DEFAULT '{}'::jsonb,
          error text NOT NULL,
          intentos integer NOT NULL CHECK (intentos >= 0),
          estado text NOT NULL DEFAULT 'pendiente'
            CHECK (estado IN ('pendiente', 'reprocesado')),
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          reprocesado_en timestamptz,
          reprocesado_por text
        );
        "#,
    )
    .execute(&pool)
    .await
    .expect("migracion logistics");
    pool.close().await;
}

fn capacidades(empresa: &str, rutas: bool, delivery: bool) -> Arc<dyn Capacidades> {
    let mut filas = Vec::new();
    if rutas {
        filas.push(CapacidadActiva {
            empresa_id: empresa.to_string(),
            capacidad_codigo: "logistica_rutas".to_string(),
            activo: true,
        });
    }
    if delivery {
        filas.push(CapacidadActiva {
            empresa_id: empresa.to_string(),
            capacidad_codigo: "fulfillment_delivery".to_string(),
            activo: true,
        });
    }
    Arc::new(CapacidadesFijas(filas))
}

fn capacidades_con_pod(empresa: &str) -> Arc<dyn Capacidades> {
    let mut filas = Vec::new();
    for codigo in ["logistica_rutas", "fulfillment_delivery", "logistica_pod"] {
        filas.push(CapacidadActiva {
            empresa_id: empresa.to_string(),
            capacidad_codigo: codigo.to_string(),
            activo: true,
        });
    }
    Arc::new(CapacidadesFijas(filas))
}

fn orden(order_id: &str, empresas: &[&str]) -> OrdenExterna {
    OrdenExterna {
        id: order_id.to_string(),
        comprador_id: Uuid::new_v4().to_string(),
        parte_id: None,
        items: empresas
            .iter()
            .map(|empresa| OrdenItemExterna {
                empresa_id: (*empresa).to_string(),
                negocio_id: None,
                sku: "SKU-1".to_string(),
                cantidad: 1,
                producto_nombre: "Cafe".to_string(),
                precio_unitario_cents: 1_500,
                fulfillment: None,
                vendedor_id: None,
            })
            .collect(),
        total: "30.00".to_string(),
        total_cents: 3_000,
        estado: "pagada".to_string(),
    }
}

#[tokio::test]
async fn debe_preparar_envio_idempotente_y_derivar_la_flota() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let orders = Arc::new(OrdersFake::default());
        let empresa = Uuid::new_v4().to_string();
        let envios = Envios::nueva(
            db.clone(),
            orders,
            capacidades(&empresa, true, true),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );

        let primero = envios
            .preparar_envio(
                "00000000-0000-4000-8000-000000000001",
                &empresa,
                None,
                150_000,
                None,
            )
            .await
            .expect("preparar");
        assert!(primero.guia.starts_with("BGH-"));
        assert_eq!(primero.estado, "en_preparacion");
        assert_eq!(primero.monto_cents, 150_000);
        assert_eq!(primero.proveedor_tipo, None);

        let segundo = envios
            .preparar_envio(
                "00000000-0000-4000-8000-000000000001",
                &empresa,
                None,
                150_000,
                None,
            )
            .await
            .expect("idempotente");
        assert_eq!(primero.id, segundo.id);

        let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM logistics.envios")
            .fetch_one(db.pool())
            .await
            .expect("conteo");
        assert_eq!(total, 1);

        let otra_empresa = Uuid::new_v4().to_string();
        let envios = Envios::nueva(
            db.clone(),
            Arc::new(OrdersFake::default()),
            capacidades(&otra_empresa, false, true),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );
        let plataforma = envios
            .preparar_envio(
                "00000000-0000-4000-8000-000000000002",
                &otra_empresa,
                None,
                1_000,
                None,
            )
            .await
            .expect("plataforma");
        assert_eq!(plataforma.proveedor_tipo.as_deref(), Some("plataforma"));
        assert_eq!(
            plataforma.proveedor_tenant_id.as_deref(),
            Some("00000000-0000-0000-0000-000000000001")
        );
        let asignaciones: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM logistics.asignaciones_envio")
                .fetch_one(db.pool())
                .await
                .expect("asignaciones");
        assert_eq!(asignaciones, 1);
    })
    .await
}

struct OrdersSinServicio;

#[async_trait]
impl Orders for OrdersSinServicio {
    async fn consultar(&self, _order_id: &str) -> Result<Option<OrdenExterna>, ()> {
        Err(())
    }

    async fn avanzar(
        &self,
        _order_id: &str,
        _estado: &str,
        _motivo: Option<&str>,
        _actor: Option<&str>,
    ) -> Result<OrdenExterna, ApiError> {
        Err(ApiError::servicio_no_disponible("orders-service"))
    }
}

#[tokio::test]
async fn debe_procesar_una_sola_vez_un_evento_concurrente() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let order_id = Uuid::new_v4().to_string();
        let orders = Arc::new(OrdersFake::default());
        *orders.orden.lock().await = Some(orden(&order_id, &[&empresa]));
        let envios = Arc::new(Envios::nueva(
            db.clone(),
            orders,
            capacidades(&empresa, true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        ));
        let consumidor = Arc::new(LogisticsConsumer::nuevo(
            db.clone(),
            envios,
            Outbox::nueva("logistics.outbox"),
        ));
        let evento = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "payment.procesado",
            "ocurrido_en": "2026-11-13T00:00:00.000Z",
            "data": {"order_id": order_id, "monto_cents": 1500, "estado": "procesado", "metodo": "simulado"}
        });
        let (primero, segundo) = tokio::join!(
            consumidor.manejar(evento.clone()),
            consumidor.manejar(evento.clone())
        );
        primero.expect("primer consumo");
        segundo.expect("segundo consumo");

        let outbox: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM logistics.outbox WHERE tipo = 'shipment.started'",
        )
        .fetch_one(db.pool())
        .await
        .expect("outbox");
        assert_eq!(outbox, 1);
        let envios_creados: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM logistics.envios WHERE order_id = $1")
                .bind(Uuid::parse_str(&order_id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("envios");
        assert_eq!(envios_creados, 1);
    })
    .await
}

#[tokio::test]
async fn debe_devolver_503_cuando_orders_no_esta_disponible() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let envios = Envios::nueva(
            db,
            Arc::new(OrdersSinServicio),
            capacidades(&empresa, true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );
        let error = envios
            .preparar_envios_de_orden("00000000-0000-4000-8000-000000000011")
            .await
            .expect_err("orders caido");
        assert_eq!(error.codigo, "SERVICIO_NO_DISPONIBLE");
        assert_eq!(error.status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
    })
    .await
}

#[tokio::test]
async fn debe_consumir_payment_procesado_y_emitir_shipment_started() {
    __core_engine_en_contexto(async {

        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let order_id = Uuid::new_v4().to_string();
        let orders = Arc::new(OrdersFake::default());
        *orders.orden.lock().await = Some(orden(&order_id, &[&empresa]));
        let envios = Arc::new(Envios::nueva(
            db.clone(),
            orders,
            capacidades(&empresa, true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        ));
        let consumidor =
            LogisticsConsumer::nuevo(db.clone(), envios, Outbox::nueva("logistics.outbox"));

        let evento = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "payment.procesado",
            "ocurrido_en": "2026-11-13T00:00:00.000Z",
            "data": {"order_id": order_id, "monto_cents": 1500, "estado": "procesado", "metodo": "simulado"}
        });
        consumidor.manejar(evento.clone()).await.expect("consumir");
        consumidor.manejar(evento.clone()).await.expect("replay");

        let eventos: Vec<(String, serde_json::Value)> =
            sqlx::query_as("SELECT tipo, payload FROM logistics.outbox ORDER BY creado_en")
                .fetch_all(db.pool())
                .await
                .expect("outbox");
        assert_eq!(eventos.len(), 1);
        assert_eq!(eventos[0].0, "shipment.started");
        assert_eq!(eventos[0].1["data"]["order_id"], order_id);
        assert_eq!(eventos[0].1["data"]["estado"], "en_preparacion");

        let procesados: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM logistics.eventos_procesados")
            .fetch_one(db.pool())
            .await
            .expect("procesados");
        assert_eq!(procesados, 1);

        })
        .await
}

#[tokio::test]
async fn debe_ignorar_la_emision_de_devolucion_solicitada_al_consumir_devuelta() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let order_id = Uuid::new_v4().to_string();
        let orders = Arc::new(OrdersFake::default());
        let envios = Arc::new(Envios::nueva(
            db.clone(),
            orders,
            capacidades(&empresa, true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        ));
        let consumidor =
            LogisticsConsumer::nuevo(db.clone(), envios, Outbox::nueva("logistics.outbox"));
        let evento = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "order.status.updated",
            "ocurrido_en": "2026-11-13T00:00:00.000Z",
            "data": {"order_id": order_id, "estado": "devuelta", "motivo": "rechazo"}
        });
        consumidor.manejar(evento).await.expect("consumir");

        let devoluciones: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM logistics.outbox WHERE tipo = 'devolucion.solicitada'",
        )
        .fetch_one(db.pool())
        .await
        .expect("outbox");
        assert_eq!(devoluciones, 0);
    })
    .await
}

#[tokio::test]
async fn debe_avanzar_la_orden_cuando_todos_los_envios_llegan_al_estado() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let order_id = Uuid::new_v4().to_string();
        let empresa_a = Uuid::new_v4().to_string();
        let empresa_b = Uuid::new_v4().to_string();
        let actor = Uuid::new_v4().to_string();
        let orders = Arc::new(OrdersFake::default());
        *orders.orden.lock().await = Some(orden(&order_id, &[&empresa_a, &empresa_b]));
        let envios = Envios::nueva(
            db.clone(),
            orders.clone(),
            capacidades(&empresa_a, true, true),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );

        let a = envios
            .preparar_envio(&order_id, &empresa_a, None, 1_500, None)
            .await
            .expect("envio a");
        let b = envios
            .preparar_envio(&order_id, &empresa_b, None, 1_500, None)
            .await
            .expect("envio b");
        // Ambos envíos deben pertenecer a la flota que avanza.
        sqlx::query(
            "UPDATE logistics.envios SET proveedor_tenant_id = $1, proveedor_tipo = 'empresa'",
        )
        .bind(Uuid::parse_str(&empresa_a).expect("uuid"))
        .execute(db.pool())
        .await
        .expect("flota");

        envios
            .avanzar_estado_envio(&a.id, &empresa_a, "enviada", Some("despacho"), Some(&actor))
            .await
            .expect("enviar a");
        envios
            .avanzar_estado_envio(
                &a.id,
                &empresa_a,
                "entregada",
                Some("recibido"),
                Some(&actor),
            )
            .await
            .expect("entregar a");
        assert!(orders.avances.lock().await.is_empty());

        envios
            .avanzar_estado_envio(&b.id, &empresa_a, "enviada", Some("despacho"), Some(&actor))
            .await
            .expect("enviar b");
        envios
            .avanzar_estado_envio(
                &b.id,
                &empresa_a,
                "entregada",
                Some("recibido"),
                Some(&actor),
            )
            .await
            .expect("entregar b");
        let avances = orders.avances.lock().await;
        let ultimo = avances.last().expect("avance final");
        assert_eq!(ultimo.0, order_id);
        assert_eq!(ultimo.1, "entregada");
        assert_eq!(ultimo.2.as_deref(), Some("recibido"));
        assert_eq!(ultimo.3.as_deref(), Some(actor.as_str()));
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_transiciones_invalidas_y_registrar_historial() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let order_id = "00000000-0000-4000-8000-000000000010";
        let orders = Arc::new(OrdersFake::default());
        *orders.orden.lock().await = Some(orden(order_id, &[&empresa]));
        let envios = Envios::nueva(
            db.clone(),
            orders,
            capacidades(&empresa, true, true),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );
        let envio = envios
            .preparar_envio(order_id, &empresa, None, 1_000, None)
            .await
            .expect("envio");
        sqlx::query(
            "UPDATE logistics.envios SET proveedor_tenant_id = $1, proveedor_tipo = 'empresa' WHERE id = $2",
        )
        .bind(Uuid::parse_str(&empresa).expect("uuid"))
        .bind(Uuid::parse_str(&envio.id).expect("uuid"))
        .execute(db.pool())
        .await
        .expect("flota");

        let invalida = envios
            .avanzar_estado_envio(&envio.id, &empresa, "entregada", None, None)
            .await
            .expect_err("salto invalido");
        assert_eq!(invalida.codigo, "TRANSICION_INVALIDA");

        let actor = Uuid::new_v4();
        envios
            .avanzar_estado_envio(
                &envio.id,
                &empresa,
                "enviada",
                Some("despacho"),
                Some(&actor.to_string()),
            )
            .await
            .expect("enviada");

        let eventos: Vec<(String, String, Option<String>, Option<Uuid>)> = sqlx::query_as(
            "SELECT estado_anterior, estado_nuevo, motivo, actor_usuario_id
               FROM logistics.envio_eventos
              WHERE envio_id = $1
              ORDER BY creado_en",
        )
        .bind(Uuid::parse_str(&envio.id).expect("uuid"))
        .fetch_all(db.pool())
        .await
        .expect("eventos");
        assert_eq!(eventos.len(), 1);
        assert_eq!(eventos[0].0, "en_preparacion");
        assert_eq!(eventos[0].1, "enviada");
        assert_eq!(eventos[0].2.as_deref(), Some("despacho"));
        assert_eq!(eventos[0].3, Some(actor));

        let terminal = envios
            .avanzar_estado_envio(&envio.id, &empresa, "cancelada", None, None)
            .await
            .expect("cancelar");
        assert_eq!(terminal.estado, "cancelada");
        let invalida_final = envios
            .avanzar_estado_envio(&envio.id, &empresa, "entregada", None, None)
            .await
            .expect_err("terminal");
        assert_eq!(invalida_final.codigo, "TRANSICION_INVALIDA");
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_entregar_una_orden_con_envios_pendientes() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let order_id = Uuid::new_v4().to_string();
        let empresa = Uuid::new_v4().to_string();
        let orders = Arc::new(OrdersFake::default());
        *orders.orden.lock().await = Some(orden(&order_id, &[&empresa]));
        let envios = Envios::nueva(
            db.clone(),
            orders,
            capacidades(&empresa, true, true),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );
        envios
            .preparar_envio(&order_id, &empresa, None, 1_500, None)
            .await
            .expect("envio");

        let error = envios
            .avanzar_estado_orden(&order_id, "entregada", None, None, None)
            .await
            .expect_err("envio pendiente");
        assert_eq!(error.codigo, "ENVIOS_PENDIENTES");
    })
    .await
}

#[tokio::test]
async fn debe_filtrar_y_paginar_envios_por_cursor() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa_a = Uuid::new_v4();
        let empresa_b = Uuid::new_v4();
        let negocio = Uuid::new_v4();
        let id_a = Uuid::new_v4();
        let id_b = Uuid::new_v4();
        let id_c = Uuid::new_v4();
        for (id, guia, estado, creado, empresa, negocio_id) in [
            (
                id_a,
                "G-A",
                "enviada",
                "2026-12-01T10:00:00Z",
                empresa_a,
                Some(negocio),
            ),
            (
                id_b,
                "G-B",
                "entregada",
                "2026-12-02T10:00:00Z",
                empresa_a,
                None,
            ),
            (
                id_c,
                "G-C",
                "enviada",
                "2026-12-03T10:00:00Z",
                empresa_b,
                None,
            ),
        ] {
            sqlx::query(
                "INSERT INTO logistics.envios
                    (id, guia, order_id, monto_cents, estado, creado_en, empresa_id, negocio_id)
                 VALUES ($1, $2, $3, 1000, $4, $5::timestamptz, $6, $7)",
            )
            .bind(id)
            .bind(guia)
            .bind(Uuid::new_v4())
            .bind(estado)
            .bind(creado)
            .bind(empresa)
            .bind(negocio_id)
            .execute(db.pool())
            .await
            .expect("envio");
        }
        let envios = Envios::nueva(
            db,
            Arc::new(OrdersFake::default()),
            capacidades(&empresa_a.to_string(), true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );

        let enviadas = envios
            .listar(&FiltroEnvios {
                estado: Some("enviada".into()),
                ..FiltroEnvios::default()
            })
            .await
            .expect("filtro estado");
        assert_eq!(
            enviadas
                .iter()
                .map(|e| e.envio.id.clone())
                .collect::<Vec<_>>(),
            vec![id_c.to_string(), id_a.to_string()]
        );

        let de_a = envios
            .de_empresa(
                &empresa_a.to_string(),
                &FiltroEnvios {
                    negocio_id: Some(negocio.to_string()),
                    ..FiltroEnvios::default()
                },
            )
            .await
            .expect("filtro empresa/negocio");
        assert_eq!(de_a.len(), 1);
        assert_eq!(de_a[0].id, id_a.to_string());

        let primera = envios
            .listar(&FiltroEnvios {
                limite: 1,
                ..FiltroEnvios::default()
            })
            .await
            .expect("primera pagina");
        assert_eq!(primera.len(), 1);
        assert_eq!(primera[0].envio.id, id_c.to_string());

        let segunda = envios
            .listar(&FiltroEnvios {
                cursor: Some(id_c.to_string()),
                limite: 2,
                ..FiltroEnvios::default()
            })
            .await
            .expect("segunda pagina");
        assert_eq!(
            segunda
                .iter()
                .map(|e| e.envio.id.clone())
                .collect::<Vec<_>>(),
            vec![id_b.to_string(), id_a.to_string()]
        );
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_la_asignacion_de_un_envio_ya_fijado() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let envios = Envios::nueva(
            db.clone(),
            Arc::new(OrdersFake::default()),
            capacidades(&empresa, true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );
        let envio = envios
            .preparar_envio(
                "00000000-0000-4000-8000-000000000009",
                &empresa,
                None,
                1_000,
                None,
            )
            .await
            .expect("envio");

        let error = envios
            .asignar_proveedor(&envio.id, &empresa, "plataforma", None)
            .await
            .expect_err("asignacion fija");
        assert_eq!(error.codigo, "ASIGNACION_FIJA");
    })
    .await
}

#[tokio::test]
async fn debe_exportar_y_purgar_el_tenant() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Db::conectar(&url).await.expect("db");
        let empresa_id = Uuid::new_v4().to_string();
        let req = logistics_service::lifecycle::TenantRequest {
            empresa_id: empresa_id.clone(),
            negocio_ids: vec![],
            usuario_ids: vec![],
        };
        let payload = format!(
            "{{\"tipo\":\"order.completado\",\"data\":{{\"empresa_id\":\"{empresa_id}\",\"order_id\":\"{empresa_id}\"}}}}"
        );
        sqlx::query(
            "INSERT INTO logistics.outbox (event_id, tipo, payload)
             VALUES ($1, 'order.completado', $2::jsonb)",
        )
        .bind(Uuid::new_v4())
        .bind(&payload)
        .execute(db.pool())
        .await
        .expect("outbox");
        sqlx::query(
            "INSERT INTO logistics.dead_letters (cola, routing_key, payload, error, intentos)
             VALUES ('logistics.pagos', 'payment.procesado', convert_to($1, 'UTF8'), 'fallo', 3)",
        )
        .bind(&payload)
        .execute(db.pool())
        .await
        .expect("dead_letter");
        let datos = logistics_service::lifecycle::exportar(&db, &req)
            .await
            .expect("exportar");
        assert!(datos["envios"].is_array());
        assert!(datos["asignaciones"].is_array());
        assert_eq!(datos["outbox"].as_array().map(Vec::len), Some(1));
        assert_eq!(datos["dead_letters"].as_array().map(Vec::len), Some(1));
        logistics_service::lifecycle::purgar(&db, &req)
            .await
            .expect("purgar");
        let outbox: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM logistics.outbox")
            .fetch_one(db.pool())
            .await
            .expect("outbox restante");
        let dead_letters: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM logistics.dead_letters")
                .fetch_one(db.pool())
                .await
                .expect("dlq restante");
        assert_eq!(outbox, 0);
        assert_eq!(dead_letters, 0);
    })
    .await
}

#[tokio::test]
async fn debe_servir_los_endpoints_internos_de_ciclo_de_vida() {
    __core_engine_en_contexto(async {
        use axum::extract::State;
        use axum::http::{HeaderMap, HeaderValue};
        use axum::Json;
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let config = logistics_service::config::Config::from_pairs([
            ("SERVICIO", "logistics-service"),
            ("INTERNAL_API_KEY_LOGISTICS", "clave-interna"),
        ])
        .expect("config");
        let estado = logistics_service::state::AppState::nueva(
            config,
            logistics_service::metrics::Metrics::nueva("logistics-service"),
        )
        .con_db(db);
        assert!(estado.db().is_ok());
        let mut headers = HeaderMap::new();
        headers.insert("x-internal-key", HeaderValue::from_static("clave-interna"));
        let empresa_id = Uuid::new_v4().to_string();
        let req = || logistics_service::lifecycle::TenantRequest {
            empresa_id: empresa_id.clone(),
            negocio_ids: vec![],
            usuario_ids: vec![],
        };
        let _ = logistics_service::http::interno::exportar_tenant(
            State(estado.clone()),
            headers.clone(),
            Json(req()),
        )
        .await
        .expect("exportar http");
        let _ =
            logistics_service::http::interno::purgar_tenant(State(estado), headers, Json(req()))
                .await
                .expect("purgar http");
    })
    .await
}

#[tokio::test]
async fn debe_exigir_y_guardar_la_prueba_de_entrega() {
    __core_engine_en_contexto(async {

        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let order_id = "00000000-0000-4000-8000-000000000099";
        let orders = Arc::new(OrdersFake::default());
        *orders.orden.lock().await = Some(orden(order_id, &[&empresa]));
        let envios = Envios::nueva(
            Arc::clone(&db),
            orders,
            capacidades_con_pod(&empresa),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );
        let envio = envios
            .preparar_envio(order_id, &empresa, None, 1_500, None)
            .await
            .expect("envio");
        sqlx::query("UPDATE logistics.envios SET proveedor_tenant_id = $1, proveedor_tipo = 'empresa' WHERE id = $2")
            .bind(Uuid::parse_str(&empresa).expect("uuid"))
            .bind(Uuid::parse_str(&envio.id).expect("uuid"))
            .execute(db.pool())
            .await
            .expect("flota");

        let actor = Uuid::new_v4().to_string();
        envios
            .avanzar_estado_envio(&envio.id, &empresa, "enviada", None, Some(&actor))
            .await
            .expect("enviado");
        let error = envios
            .avanzar_estado_envio(&envio.id, &empresa, "entregada", None, Some(&actor))
            .await
            .expect_err("sin pod");
        assert_eq!(error.codigo, "POD_REQUERIDO");

        let con_pod = envios
            .registrar_pod(
                &envio.id,
                &empresa,
                "María López",
                Some(&Uuid::new_v4().to_string()),
                None,
                Some("entregado en portería"),
            )
            .await
            .expect("pod");
        assert_eq!(con_pod.pod_receptor.as_deref(), Some("María López"));
        assert!(con_pod.pod_capturado_en.is_some());
        assert!(con_pod.pod_foto_objeto_id.is_some());

        let duplicado = envios
            .registrar_pod(
                &envio.id,
                &empresa,
                "Otra Persona",
                Some(&Uuid::new_v4().to_string()),
                None,
                None,
            )
            .await
            .expect_err("pod duplicado");
        assert_eq!(duplicado.codigo, "POD_YA_REGISTRADO");

        let entregado = envios
            .avanzar_estado_envio(&envio.id, &empresa, "entregada", None, Some(&actor))
            .await
            .expect("entregado");
        assert_eq!(entregado.estado, "entregada");

        let finalizado = envios
            .registrar_pod(
                &envio.id,
                &empresa,
                "Receptor Tardio",
                Some(&Uuid::new_v4().to_string()),
                None,
                None,
            )
            .await
            .expect_err("pod en entregada");
        assert_eq!(finalizado.codigo, "ENVIO_FINALIZADO");

        })
        .await
}

#[tokio::test]
async fn debe_validar_evidencia_pod_contra_storage() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let order_id = Uuid::new_v4().to_string();
        let orders = Arc::new(OrdersFake::default());
        *orders.orden.lock().await = Some(orden(&order_id, &[&empresa]));
        let envio = {
            let base = Envios::nueva(
                Arc::clone(&db),
                orders.clone(),
                capacidades(&empresa, true, false),
                "00000000-0000-0000-0000-000000000001",
                "logistics.outbox",
            );
            base.preparar_envio(&order_id, &empresa, None, 1_500, None)
                .await
                .expect("envio")
        };
        let foto = Uuid::new_v4().to_string();
        let envios = Envios::nueva(
            Arc::clone(&db),
            orders,
            capacidades(&empresa, true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        )
        .con_storage(Arc::new(StorageFake {
            permitido: Some(foto.clone()),
            falla: false,
        }));

        let invalida = envios
            .registrar_pod(
                &envio.id,
                &empresa,
                "Ana",
                Some(&Uuid::new_v4().to_string()),
                None,
                None,
            )
            .await
            .expect_err("evidencia ajena");
        assert_eq!(invalida.codigo, "EVIDENCIA_INVALIDA");

        let valida = envios
            .registrar_pod(
                &envio.id,
                &empresa,
                "Ana",
                Some(&foto),
                None,
                Some("Portería"),
            )
            .await
            .expect("evidencia válida");
        assert_eq!(valida.pod_receptor.as_deref(), Some("Ana"));
        assert_eq!(valida.pod_foto_objeto_id.as_deref(), Some(foto.as_str()));

        let caido = Envios::nueva(
            Arc::clone(&db),
            Arc::new(OrdersFake::default()),
            capacidades(&empresa, true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        )
        .con_storage(Arc::new(StorageFake {
            permitido: Some(foto.clone()),
            falla: true,
        }));
        let error = caido
            .registrar_pod(&envio.id, &empresa, "Ana", Some(&foto), None, None)
            .await
            .expect_err("storage caido");
        assert_eq!(error.codigo, "SERVICIO_NO_DISPONIBLE");
    })
    .await
}

#[tokio::test]
async fn debe_calcular_el_resumen_de_envios_por_empresa() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa_a = Uuid::new_v4();
        let empresa_b = Uuid::new_v4();
        for (guia, estado, monto, empresa) in [
            ("G-R1", "en_preparacion", 1000, empresa_a),
            ("G-R2", "entregada", 2500, empresa_a),
            ("G-R3", "cancelada", 500, empresa_a),
            ("G-R4", "entregada", 4000, empresa_b),
        ] {
            sqlx::query(
                "INSERT INTO logistics.envios (id, guia, order_id, monto_cents, estado, empresa_id)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(Uuid::new_v4())
            .bind(guia)
            .bind(Uuid::new_v4())
            .bind(monto)
            .bind(estado)
            .bind(empresa)
            .execute(db.pool())
            .await
            .expect("envio");
        }
        let envios = Envios::nueva(
            db,
            Arc::new(OrdersFake::default()),
            capacidades(&empresa_a.to_string(), true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );
        let resumen = envios
            .resumen(Some(&empresa_a.to_string()))
            .await
            .expect("resumen empresa");
        assert_eq!(resumen.total_envios, 3);
        assert_eq!(resumen.en_preparacion, 1);
        assert_eq!(resumen.enviada, 0);
        assert_eq!(resumen.entregada, 1);
        assert_eq!(resumen.cancelada, 1);
        assert_eq!(resumen.monto_total, "40.00");
        assert_eq!(resumen.monto_entregado, "25.00");

        let global = envios.resumen(None).await.expect("resumen global");
        assert_eq!(global.total_envios, 4);
        assert_eq!(global.entregada, 2);
        assert_eq!(global.monto_total, "80.00");
        assert_eq!(global.monto_entregado, "65.00");
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_zonas_con_aislamiento_por_empresa() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let otra = Uuid::new_v4().to_string();
        let envios = Envios::nueva(
            db.clone(),
            Arc::new(OrdersFake::default()),
            capacidades(&empresa, true, true),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );

        let creada = envios
            .crear_zona(&NuevaZona {
                empresa_id: empresa.clone(),
                negocio_id: None,
                nombre: "Centro histórico".to_string(),
                codigo: "centro-1".to_string(),
                color: Some("#2563eb".to_string()),
            })
            .await
            .expect("crear zona");
        assert_eq!(creada.codigo, "centro-1");
        assert!(creada.activo);

        let duplicada = envios
            .crear_zona(&NuevaZona {
                empresa_id: empresa.clone(),
                negocio_id: None,
                nombre: "Otro centro".to_string(),
                codigo: "CENTRO-1".to_string(),
                color: None,
            })
            .await
            .expect_err("codigo duplicado");
        assert_eq!(duplicada.codigo, "CONFLICTO");

        let propias = envios
            .listar_zonas(Some(&empresa))
            .await
            .expect("listar propias");
        assert_eq!(propias.len(), 1);
        let ajenas = envios
            .listar_zonas(Some(&otra))
            .await
            .expect("listar ajenas");
        assert!(ajenas.is_empty());

        let actualizada = envios
            .actualizar_zona(
                &creada.id,
                Some(&empresa),
                &CambioZona {
                    nombre: Some("Centro".to_string()),
                    codigo: None,
                    color: None,
                    activo: Some(false),
                },
            )
            .await
            .expect("actualizar");
        assert_eq!(actualizada.nombre, "Centro");
        assert!(!actualizada.activo);

        let cruzar = envios
            .actualizar_zona(
                &creada.id,
                Some(&otra),
                &CambioZona {
                    nombre: Some("Intrusión".to_string()),
                    ..CambioZona::default()
                },
            )
            .await
            .expect_err("zona ajena");
        assert_eq!(cruzar.codigo, "NO_ENCONTRADO");

        envios
            .eliminar_zona(&creada.id, Some(&empresa))
            .await
            .expect("eliminar");
        let restantes = envios
            .listar_zonas(Some(&empresa))
            .await
            .expect("listar tras borrar");
        assert!(restantes.is_empty());

        let no_existe = envios
            .eliminar_zona(&creada.id, Some(&empresa))
            .await
            .expect_err("ya eliminada");
        assert_eq!(no_existe.codigo, "NO_ENCONTRADO");
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_la_configuracion_logistica_por_empresa() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let otra = Uuid::new_v4().to_string();
        let envios = Envios::nueva(
            db,
            Arc::new(OrdersFake::default()),
            capacidades(&empresa, true, true),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        );

        let inicial = envios
            .obtener_configuracion(&empresa)
            .await
            .expect("configuración por defecto");
        assert!(!inicial.configurada);
        assert_eq!(inicial.nombre_operacion, "Operación logística");
        assert!(!inicial.permitir_contraentrega);
        assert!(inicial.notificar_incidencias);
        assert!(inicial.actualizado_en.is_none());

        let guardada = envios
            .actualizar_configuracion(
                &empresa,
                &CambioConfiguracion {
                    nombre_operacion: Some("Operación Norte".to_string()),
                    telefono_contacto: Some("+505 8888 1111".to_string()),
                    correo_contacto: Some("ops@empresa.test".to_string()),
                    hora_corte: Some("17:00".to_string()),
                    permitir_contraentrega: Some(true),
                    notificar_incidencias: Some(false),
                },
            )
            .await
            .expect("guardar configuración");
        assert!(guardada.configurada);
        assert_eq!(guardada.nombre_operacion, "Operación Norte");
        assert_eq!(
            guardada.telefono_contacto.as_deref(),
            Some("+505 8888 1111")
        );
        assert_eq!(guardada.hora_corte.as_deref(), Some("17:00"));
        assert!(guardada.permitir_contraentrega);
        assert!(!guardada.notificar_incidencias);
        assert!(guardada.actualizado_en.is_some());

        let parcial = envios
            .actualizar_configuracion(
                &empresa,
                &CambioConfiguracion {
                    telefono_contacto: Some(String::new()),
                    ..CambioConfiguracion::default()
                },
            )
            .await
            .expect("actualización parcial");
        assert_eq!(parcial.nombre_operacion, "Operación Norte");
        assert!(parcial.telefono_contacto.is_none());
        assert_eq!(parcial.hora_corte.as_deref(), Some("17:00"));
        assert!(parcial.permitir_contraentrega);

        let ajena = envios
            .obtener_configuracion(&otra)
            .await
            .expect("configuración ajena");
        assert!(!ajena.configurada);
        assert_eq!(ajena.empresa_id, otra);
    })
    .await
}

#[tokio::test]
async fn debe_entregar_envio_al_consumir_parada_completada_de_campo() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let order_id = Uuid::new_v4().to_string();
        let orders = Arc::new(OrdersFake::default());
        *orders.orden.lock().await = Some(orden(&order_id, &[&empresa]));
        let envios = Arc::new(Envios::nueva(
            db.clone(),
            orders.clone(),
            capacidades(&empresa, true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        ));
        let envio = envios
            .preparar_envio(&order_id, &empresa, None, 1_500, None)
            .await
            .expect("envio");
        assert_eq!(envio.proveedor_tipo.as_deref(), Some("empresa"));
        envios
            .avanzar_estado_envio(&envio.id, &empresa, "enviada", None, None)
            .await
            .expect("marcar envio en ruta");
        let envio_port: Arc<dyn logistics_service::envios::EnviosPort> = envios.clone();
        let consumidor = Arc::new(LogisticsConsumer::nuevo(
            db.clone(),
            envio_port,
            Outbox::nueva("logistics.outbox"),
        ));
        let event_id = Uuid::new_v4().to_string();
        let foto = Uuid::new_v4().to_string();
        let evento = json!({
            "event_id": event_id,
            "tipo": "field.parada.completada",
            "data": {
                "empresa_id": empresa,
                "ruta_id": Uuid::new_v4().to_string(),
                "parada_id": Uuid::new_v4().to_string(),
                "envio_id": envio.id,
                "receptor": "Ana Pérez",
                "pod_foto_objeto_id": foto,
                "pod_notas": "Entregado en portería"
            }
        });
        consumidor.manejar(evento.clone()).await.expect("consumir parada");

        let fila = sqlx::query(
            "SELECT estado, pod_receptor, pod_foto_objeto_id, pod_notas, pod_capturado_en
               FROM logistics.envios WHERE id = $1",
        )
        .bind(Uuid::parse_str(&envio.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("envio entregado");
        use sqlx::Row;
        assert_eq!(fila.try_get::<String, _>("estado").expect("estado"), "entregada");
        assert_eq!(
            fila.try_get::<Option<String>, _>("pod_receptor")
                .expect("receptor")
                .as_deref(),
            Some("Ana Pérez")
        );
        assert_eq!(
            fila.try_get::<Option<Uuid>, _>("pod_foto_objeto_id")
                .expect("foto")
                .map(|id| id.to_string())
                .as_deref(),
            Some(foto.as_str())
        );
        assert_eq!(
            fila.try_get::<Option<String>, _>("pod_notas")
                .expect("notas")
                .as_deref(),
            Some("Entregado en portería")
        );
        assert!(fila
            .try_get::<Option<chrono::DateTime<chrono::Utc>>, _>("pod_capturado_en")
            .expect("capturado")
            .is_some());
        let avances = orders.avances.lock().await.clone();
        assert!(avances.iter().any(|(orden, estado, _, _)| {
            orden == &order_id && estado == "entregada"
        }));
        let procesados: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM logistics.eventos_procesados WHERE event_id = $1",
        )
        .bind(Uuid::parse_str(&event_id).expect("uuid evento"))
        .fetch_one(db.pool())
        .await
        .expect("procesados");
        assert_eq!(procesados, 1);

        // Reentrega del mismo evento: idempotente.
        consumidor.manejar(evento).await.expect("reintento");
        let procesados: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM logistics.eventos_procesados WHERE tipo = 'field.parada.completada'",
        )
        .fetch_one(db.pool())
        .await
        .expect("procesados 2");
        assert_eq!(procesados, 1);

        // Evento sin envío vinculado: se marca procesado sin tocar envíos.
        let sin_envio = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": "field.parada.completada",
            "data": {"empresa_id": empresa, "envio_id": null}
        });
        consumidor.manejar(sin_envio).await.expect("sin envio");
    })
    .await
}

fn __core_engine_contexto_pruebas() -> logistics_service::logs::ContextoCorrelacion {
    logistics_service::logs::ContextoCorrelacion {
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
    logistics_service::logs::ejecutar_con_contexto(__core_engine_contexto_pruebas(), futuro).await
}

#[tokio::test]
async fn no_debe_crear_envio_ni_outbox_si_falla_el_registro_de_idempotencia() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else {
            eprintln!("TEST_DATABASE_URL no definida: se omite la integración");
            return;
        };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("postgres"));
        let empresa = Uuid::new_v4().to_string();
        let order_id = Uuid::new_v4().to_string();
        let event_id = Uuid::new_v4().to_string();
        let orders = Arc::new(OrdersFake::default());
        *orders.orden.lock().await = Some(orden(&order_id, &[&empresa]));
        let envios = Arc::new(Envios::nueva(
            db.clone(),
            orders,
            capacidades(&empresa, true, false),
            "00000000-0000-0000-0000-000000000001",
            "logistics.outbox",
        ));
        let consumidor =
            LogisticsConsumer::nuevo(db.clone(), envios, Outbox::nueva("logistics.outbox"));
        let trigger = format!(
            "CREATE OR REPLACE FUNCTION logistics.fn_test_fallar_evento_procesado()
             RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
               IF NEW.event_id = '{event_id}'::uuid THEN
                 RAISE EXCEPTION 'fallo simulado al registrar event_id';
               END IF;
               RETURN NEW;
             END;
             $$;
             DROP TRIGGER IF EXISTS fail_evento_procesado ON logistics.eventos_procesados;
             CREATE TRIGGER fail_evento_procesado
               BEFORE INSERT ON logistics.eventos_procesados
               FOR EACH ROW EXECUTE FUNCTION logistics.fn_test_fallar_evento_procesado();"
        );
        sqlx::raw_sql(&trigger)
            .execute(db.pool())
            .await
            .expect("trigger de fallo");
        let evento = json!({
            "event_id": event_id,
            "tipo": "payment.procesado",
            "ocurrido_en": "2026-11-13T00:00:00.000Z",
            "data": {"order_id": order_id, "monto_cents": 1500, "estado": "procesado", "metodo": "simulado"}
        });
        let _error = consumidor
            .manejar(evento.clone())
            .await
            .expect_err("el claim debe fallar");
        let envios_creados: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM logistics.envios")
            .fetch_one(db.pool())
            .await
            .expect("envios");
        let outbox: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM logistics.outbox")
            .fetch_one(db.pool())
            .await
            .expect("outbox");
        assert_eq!(envios_creados, 0, "no debe crearse envio si falla el claim");
        assert_eq!(outbox, 0, "no debe emitirse shipment.started si falla el claim");
        sqlx::raw_sql(
            "DROP TRIGGER fail_evento_procesado ON logistics.eventos_procesados;
             DROP FUNCTION logistics.fn_test_fallar_evento_procesado();",
        )
        .execute(db.pool())
        .await
        .expect("limpiar trigger");
        consumidor.manejar(evento).await.expect("reintento tras limpiar fallo");
        let outbox: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM logistics.outbox")
            .fetch_one(db.pool())
            .await
            .expect("outbox final");
        assert_eq!(outbox, 1);
    })
    .await
}
