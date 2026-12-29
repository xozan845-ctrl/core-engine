//! Pruebas de integración contra PostgreSQL (solo si `TEST_DATABASE_URL` está
//! definida). Provisionan su propio esquema `logistics` para correr en CI.

use async_trait::async_trait;
use logistics_service::auth::{CapacidadActiva, Capacidades};
use logistics_service::clients::{OrdenExterna, OrdenItemExterna, Orders};
use logistics_service::consumidor::LogisticsConsumer;
use logistics_service::db::Db;
use logistics_service::envios::Envios;
use logistics_service::errors::ApiError;
use logistics_service::outbox::Outbox;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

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
        let req = logistics_service::lifecycle::TenantRequest {
            empresa_id: Uuid::new_v4().to_string(),
            negocio_ids: vec![],
            usuario_ids: vec![],
        };
        let datos = logistics_service::lifecycle::exportar(&db, &req)
            .await
            .expect("exportar");
        assert!(datos["envios"].is_array());
        logistics_service::lifecycle::purgar(&db, &req)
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

        let entregado = envios
            .avanzar_estado_envio(&envio.id, &empresa, "entregada", None, Some(&actor))
            .await
            .expect("entregado");
        assert_eq!(entregado.estado, "entregada");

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
