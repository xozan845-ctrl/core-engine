//! Pruebas de integración contra PostgreSQL (solo si `TEST_DATABASE_URL` está
//! definida). Provisionan su propio esquema `finance` para correr en CI.

use async_trait::async_trait;
use finance_service::auth::UsuarioContexto;
use finance_service::comercio::{
    ClienteComercio, Comercio, CreditoInterno, CuentaCreditoInput, Gasto, ImportarClientes,
    PartesRemotas,
};
use finance_service::consumidor::Consumidor;
use finance_service::contabilidad::{Contabilidad, DetalleAsiento, ParametrosAsiento};
use finance_service::db::Db;
use finance_service::facturacion::{
    Comprobante, EmitirComprobante, Facturacion, NotaCreditoDto, OrdenItemFiscal, OrdenResumen,
    Ordenes,
};
use finance_service::finanzas::proyecciones::{Proyecciones, SupuestosProyeccion};
use finance_service::outbox::Outbox;
use finance_service::tributacion::{
    ActualizarJurisdiccion, CrearTasaImpuesto, FiltrosDeclaracion, PeriodoMensual, Tributacion,
};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

static DB_LOCK: Mutex<()> = Mutex::const_new(());

fn url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL").ok()
}

fn usuario(rol: &str, tenant: Option<&str>) -> UsuarioContexto {
    UsuarioContexto {
        user_id: "11111111-1111-4111-8111-111111111111".into(),
        rol: rol.into(),
        tenant_id: tenant.map(str::to_string),
        ..Default::default()
    }
}

struct OrdenesFijas;

#[async_trait]
impl Ordenes for OrdenesFijas {
    async fn consultar(&self, order_id: &str) -> Option<OrdenResumen> {
        (order_id == "22222222-2222-4222-8222-222222222222").then_some(OrdenResumen {
            total_cents: 100_000,
            empresa_id: Some("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_string()),
            negocio_id: None,
            tienda_id: None,
            items: vec![
                OrdenItemFiscal {
                    sku: "SKU-60".into(),
                    precio_unitario_cents: 60_000,
                    cantidad: 1,
                    descuento_cents: 0,
                    impuesto_cents: 0,
                    tasa_impuesto_bps: 0,
                    impuesto_codigo: None,
                    total_linea_cents: 0,
                },
                OrdenItemFiscal {
                    sku: "SKU-40".into(),
                    precio_unitario_cents: 40_000,
                    cantidad: 1,
                    descuento_cents: 0,
                    impuesto_cents: 0,
                    tasa_impuesto_bps: 0,
                    impuesto_codigo: None,
                    total_linea_cents: 0,
                },
            ],
            descuento_cupon_cents: 0,
        })
    }
}

struct OrdenesSnapshot;

#[async_trait]
impl Ordenes for OrdenesSnapshot {
    async fn consultar(&self, order_id: &str) -> Option<OrdenResumen> {
        (order_id == "33333333-3333-4333-8333-333333333333").then_some(OrdenResumen {
            total_cents: 23_000,
            empresa_id: Some("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_string()),
            negocio_id: None,
            tienda_id: None,
            items: vec![OrdenItemFiscal {
                sku: "SKU-1".into(),
                precio_unitario_cents: 10_000,
                cantidad: 2,
                descuento_cents: 0,
                impuesto_cents: 3_000,
                tasa_impuesto_bps: 1_500,
                impuesto_codigo: Some("GENERAL".into()),
                total_linea_cents: 23_000,
            }],
            descuento_cupon_cents: 0,
        })
    }
}

struct PartesFake {
    db: Arc<Db>,
}

#[async_trait]
impl PartesRemotas for PartesFake {
    async fn crear_parte(
        &self,
        datos: &serde_json::Value,
    ) -> Result<String, finance_service::errors::ApiError> {
        let empresa_id = datos["empresa_id"].as_str().unwrap_or_default();
        let creado_por = datos["creado_por"].as_str().unwrap_or_default();
        let tipo = datos["tipo"].as_str().unwrap_or("persona");
        let nombre = datos["nombre"].as_str().unwrap_or_default();
        let nombre_comercial = datos["nombre_comercial"].as_str().unwrap_or_default();
        let metadata = datos.get("metadata").cloned().unwrap_or_else(|| json!({}));
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO identity.partes
               (empresa_id, tipo, nombre, nombre_comercial, metadata, creado_por)
             VALUES ($1::uuid, $2, $3, $4, $5::jsonb, $6::uuid)
             RETURNING id",
        )
        .bind(empresa_id)
        .bind(tipo)
        .bind(nombre)
        .bind(nombre_comercial)
        .bind(metadata)
        .bind(creado_por)
        .fetch_one(self.db.pool())
        .await
        .map_err(|_| finance_service::errors::ApiError::interno())?;
        Ok(id.to_string())
    }
}

async fn provisionar(url: &str) {
    let pool = sqlx::PgPool::connect(url).await.expect("postgres");
    sqlx::raw_sql(
        r#"
        DROP SCHEMA IF EXISTS finance CASCADE;
        CREATE SCHEMA finance;
        DROP SCHEMA IF EXISTS identity CASCADE;
        CREATE SCHEMA identity;

        CREATE TABLE IF NOT EXISTS identity.partes (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          tipo text NOT NULL DEFAULT 'persona',
          nombre text NOT NULL,
          nombre_comercial text NOT NULL DEFAULT '',
          estado text NOT NULL DEFAULT 'activo',
          metadata jsonb NOT NULL DEFAULT '{}'::jsonb,
          creado_por uuid NOT NULL DEFAULT gen_random_uuid(),
          eliminado_en timestamptz
        );

        -- Región tributaria elegida por el tenant (ADR-0049). El esquema de
        -- prueba es mínimo: finance solo lee id + región como fallback.
        CREATE TABLE IF NOT EXISTS identity.empresas (
          id uuid PRIMARY KEY,
          region_tributaria text
        );

        CREATE TABLE finance.tipos_cambio (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          base text NOT NULL,
          quote text NOT NULL,
          tasa numeric(18,8) NOT NULL,
          vigente_desde timestamptz NOT NULL DEFAULT NOW(),
          creado_por uuid NOT NULL,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );

        CREATE TABLE finance.plan_cuentas (
          codigo text PRIMARY KEY,
          nombre text NOT NULL,
          tipo text NOT NULL,
          naturaleza text NOT NULL,
          nivel integer NOT NULL DEFAULT 1,
          estado text NOT NULL DEFAULT 'activa'
        );
        CREATE SCHEMA IF NOT EXISTS orders;
        CREATE TABLE IF NOT EXISTS orders.orden_vista (
          id uuid PRIMARY KEY,
          tienda_id uuid
        );
        CREATE SCHEMA IF NOT EXISTS stores;
        CREATE TABLE IF NOT EXISTS stores.tiendas (
          id uuid PRIMARY KEY,
          empresa_id uuid
        );
        CREATE TABLE finance.asientos (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          fecha timestamptz NOT NULL DEFAULT NOW(),
          concepto text NOT NULL,
          tipo text NOT NULL DEFAULT 'MANUAL',
          referencia_tipo text,
          referencia_id text,
          moneda text NOT NULL DEFAULT 'C$',
          estado text NOT NULL DEFAULT 'REGISTRADO',
          creado_por text,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          empresa_id uuid
        );
        CREATE TABLE finance.asiento_detalles (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          asiento_id uuid NOT NULL REFERENCES finance.asientos(id) ON DELETE CASCADE,
          cuenta_codigo text NOT NULL,
          debe_cents integer NOT NULL DEFAULT 0,
          haber_cents integer NOT NULL DEFAULT 0,
          concepto text,
          orden integer NOT NULL DEFAULT 0
        );
        CREATE TABLE finance.asientos_vista (
          id uuid PRIMARY KEY,
          fecha timestamptz NOT NULL,
          concepto text NOT NULL,
          tipo text NOT NULL,
          referencia_tipo text,
          referencia_id text,
          moneda text NOT NULL,
          estado text NOT NULL,
          creado_por text,
          creado_en timestamptz NOT NULL,
          debe_cents integer NOT NULL,
          haber_cents integer NOT NULL,
          periodo date NOT NULL,
          detalles_jsonb jsonb NOT NULL DEFAULT '[]'
        );
        CREATE TABLE finance.libro_mayor_mv (
          cuenta_codigo text NOT NULL,
          periodo date NOT NULL,
          debe_cents integer NOT NULL DEFAULT 0,
          haber_cents integer NOT NULL DEFAULT 0,
          saldo_cents integer NOT NULL DEFAULT 0,
          movimientos_jsonb jsonb NOT NULL DEFAULT '[]',
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          PRIMARY KEY (cuenta_codigo, periodo)
        );
        CREATE OR REPLACE FUNCTION finance.fn_refrescar_mes(p_mes date)
        RETURNS void LANGUAGE plpgsql AS $$
        BEGIN
          DELETE FROM finance.asientos_vista WHERE periodo = p_mes;
          INSERT INTO finance.asientos_vista
            (id, fecha, concepto, tipo, referencia_tipo, referencia_id, moneda, estado,
             creado_por, creado_en, debe_cents, haber_cents, periodo, detalles_jsonb)
          SELECT a.id, a.fecha, a.concepto, a.tipo, a.referencia_tipo, a.referencia_id,
                 a.moneda, a.estado, a.creado_por, a.creado_en,
                 COALESCE(d.debe_cents, 0), COALESCE(d.haber_cents, 0),
                 date_trunc('month', a.fecha)::date, COALESCE(d.aggs, '[]'::jsonb)
          FROM finance.asientos a
          LEFT JOIN (
            SELECT asiento_id, SUM(debe_cents) AS debe_cents, SUM(haber_cents) AS haber_cents,
                   jsonb_agg(jsonb_build_object(
                     'cuenta_codigo', cuenta_codigo, 'debe_cents', debe_cents,
                     'haber_cents', haber_cents, 'concepto', concepto, 'orden', orden
                   ) ORDER BY orden) AS aggs
            FROM finance.asiento_detalles GROUP BY asiento_id
          ) d ON d.asiento_id = a.id
          WHERE date_trunc('month', a.fecha)::date = p_mes;

          DELETE FROM finance.libro_mayor_mv WHERE periodo = p_mes;
          INSERT INTO finance.libro_mayor_mv
            (cuenta_codigo, periodo, debe_cents, haber_cents, saldo_cents, movimientos_jsonb)
          SELECT d.cuenta_codigo, p_mes, SUM(d.debe_cents), SUM(d.haber_cents),
                 CASE WHEN MAX(c.naturaleza) = 'DEUDORA'
                      THEN SUM(d.debe_cents) - SUM(d.haber_cents)
                      ELSE SUM(d.haber_cents) - SUM(d.debe_cents) END,
                 jsonb_agg(d.mov ORDER BY d.fecha, d.asiento_id)
          FROM (
            SELECT a.id AS asiento_id, a.fecha, d.cuenta_codigo, d.debe_cents, d.haber_cents,
                   jsonb_build_object('asiento_id', a.id, 'fecha', a.fecha,
                     'concepto', d.concepto, 'debe_cents', d.debe_cents,
                     'haber_cents', d.haber_cents, 'orden', d.orden) AS mov
            FROM finance.asiento_detalles d JOIN finance.asientos a ON a.id = d.asiento_id
            WHERE a.estado = 'REGISTRADO' AND date_trunc('month', a.fecha)::date = p_mes
          ) d
          JOIN finance.plan_cuentas c ON c.codigo = d.cuenta_codigo
          GROUP BY d.cuenta_codigo;
        END;
        $$;
        CREATE OR REPLACE FUNCTION finance.fn_trigger_detalle() RETURNS trigger LANGUAGE plpgsql AS $$
        DECLARE mes date;
        BEGIN
          SELECT date_trunc('month', a.fecha)::date INTO mes FROM finance.asientos a
          WHERE a.id = COALESCE(NEW.asiento_id, OLD.asiento_id);
          IF FOUND THEN PERFORM finance.fn_refrescar_mes(mes); END IF;
          RETURN NULL;
        END;
        $$;
        CREATE TRIGGER detalles_proyeccion_trigger
          AFTER INSERT OR UPDATE OR DELETE ON finance.asiento_detalles
          FOR EACH ROW EXECUTE FUNCTION finance.fn_trigger_detalle();

        CREATE TABLE finance.workspace_registros (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          tenant_id uuid,
          propietario_id uuid,
          tienda_id uuid,
          recurso text NOT NULL,
          datos jsonb NOT NULL DEFAULT '{}'::jsonb,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          eliminado_en timestamptz,
          parte_id uuid
        );
        CREATE TABLE finance.credito_cuentas (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          parte_id uuid NOT NULL,
          limite_cents integer NOT NULL,
          activo boolean NOT NULL DEFAULT true,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          UNIQUE (empresa_id, parte_id)
        );
        CREATE TABLE finance.jurisdicciones (
          codigo_pais text PRIMARY KEY,
          nombre text NOT NULL,
          moneda text NOT NULL,
          simbolo_moneda text NOT NULL,
          tasa_iva double precision NOT NULL,
          tasa_ir double precision NOT NULL,
          periodicidad_declaracion text NOT NULL DEFAULT 'MENSUAL',
          leyes jsonb NOT NULL DEFAULT '{}',
          activa boolean NOT NULL DEFAULT true,
          pais_iso text,
          subdivision text,
          moneda_iso text,
          locale text NOT NULL DEFAULT 'es',
          zona_horaria text NOT NULL DEFAULT 'UTC',
          documento_fiscal jsonb NOT NULL DEFAULT '{}',
          perfil jsonb NOT NULL DEFAULT '{}',
          vigente_desde date,
          tasa_default_codigo text NOT NULL DEFAULT 'GENERAL',
          retencion_activa boolean NOT NULL DEFAULT false,
          tasa_retencion double precision NOT NULL DEFAULT 0,
          retencion_codigo text NOT NULL DEFAULT 'IR'
        );
        CREATE TABLE finance.tasas_impuesto (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          jurisdiccion text NOT NULL,
          codigo text NOT NULL,
          nombre text NOT NULL,
          tasa double precision NOT NULL,
          exenta boolean NOT NULL DEFAULT false,
          activa boolean NOT NULL DEFAULT true,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          UNIQUE (jurisdiccion, codigo)
        );
        CREATE TABLE finance.configuracion_fiscal (
          empresa_id uuid NOT NULL,
          negocio_id uuid,
          jurisdiccion text NOT NULL,
          facturacion_electronica boolean NOT NULL DEFAULT false,
          formato_pdf boolean NOT NULL DEFAULT false,
          proveedor_electronico text NOT NULL DEFAULT 'simulado',
          ambiente_electronico text NOT NULL DEFAULT 'pruebas',
          impuesto_activo boolean NOT NULL DEFAULT false,
          precios_con_impuesto boolean NOT NULL DEFAULT true,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE UNIQUE INDEX ux_config_fiscal_empresa
          ON finance.configuracion_fiscal (empresa_id) WHERE negocio_id IS NULL;
        CREATE UNIQUE INDEX ux_config_fiscal_negocio
          ON finance.configuracion_fiscal (empresa_id, negocio_id) WHERE negocio_id IS NOT NULL;
        CREATE TABLE finance.regimenes_fiscales (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          jurisdiccion text NOT NULL,
          codigo text NOT NULL,
          nombre text NOT NULL,
          descripcion text NOT NULL DEFAULT '',
          periodicidad text NOT NULL DEFAULT 'MENSUAL',
          condicion_ingresos_anuales_cents integer,
          estado text NOT NULL DEFAULT 'activo',
          UNIQUE (jurisdiccion, codigo)
        );
        CREATE TABLE finance.sujetos_fiscales (
          id uuid PRIMARY KEY,
          jurisdiccion text NOT NULL,
          regimen_id uuid,
          razon_social text NOT NULL,
          ruc text,
          es_plataforma boolean NOT NULL DEFAULT false,
          estado text NOT NULL DEFAULT 'ACTIVO',
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE finance.declaraciones (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid,
          jurisdiccion text NOT NULL,
          tipo text NOT NULL,
          periodo_inicio date NOT NULL,
          periodo_fin date NOT NULL,
          base_gravada_cents integer NOT NULL DEFAULT 0,
          iva_debitado_cents integer NOT NULL DEFAULT 0,
          iva_credito_cents integer NOT NULL DEFAULT 0,
          iva_a_pagar_cents integer NOT NULL DEFAULT 0,
          renta_bruta_cents integer NOT NULL DEFAULT 0,
          renta_gravable_cents integer NOT NULL DEFAULT 0,
          ir_a_pagar_cents integer NOT NULL DEFAULT 0,
          cuota_cents integer NOT NULL DEFAULT 0,
          estado text NOT NULL DEFAULT 'GENERADA',
          detalle jsonb NOT NULL DEFAULT '{}',
          generada_en timestamptz,
          presentada_en timestamptz,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE UNIQUE INDEX ux_declaraciones_tenant_periodo
          ON finance.declaraciones (
            COALESCE(empresa_id, '00000000-0000-0000-0000-000000000000'::uuid),
            jurisdiccion, tipo, periodo_inicio
          );
        CREATE TABLE finance.comprobantes (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          serie text NOT NULL,
          numero text NOT NULL,
          tipo text NOT NULL,
          orden_id uuid,
          empresa_id uuid,
          negocio_id uuid,
          tienda_id uuid,
          parte_id uuid,
          base_gravada_cents integer NOT NULL,
          iva_cents integer NOT NULL,
          exento_cents integer NOT NULL DEFAULT 0,
          retencion_cents integer NOT NULL DEFAULT 0,
          retencion_tasa_bps integer NOT NULL DEFAULT 0,
          total_cents integer NOT NULL,
          moneda text NOT NULL DEFAULT 'C$',
          estado text NOT NULL DEFAULT 'BORRADOR',
          datos_cliente jsonb,
          emitido_en timestamptz,
          electronica_estado text,
          electronica_referencia text,
          electronica_enviada_en timestamptz,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );
        ALTER TABLE finance.comprobantes ADD COLUMN IF NOT EXISTS negocio_id uuid;
        ALTER TABLE finance.comprobantes ADD COLUMN IF NOT EXISTS empresa_id uuid;
        ALTER TABLE finance.comprobantes ADD COLUMN IF NOT EXISTS electronica_estado text;
        ALTER TABLE finance.comprobantes ADD COLUMN IF NOT EXISTS electronica_referencia text;
        CREATE TABLE IF NOT EXISTS finance.comprobante_pdf (
          comprobante_id uuid PRIMARY KEY,
          contenido bytea,
          objeto_id uuid,
          generado_en timestamptz NOT NULL DEFAULT NOW()
        );
        ALTER TABLE finance.comprobantes ADD COLUMN IF NOT EXISTS electronica_enviada_en timestamptz;
        CREATE TABLE finance.series_comprobantes (
          serie text PRIMARY KEY,
          empresa_id uuid,
          negocio_id uuid,
          tipo text NOT NULL,
          prefijo text NOT NULL,
          secuencial_actual integer NOT NULL DEFAULT 0,
          ruc_emisor text NOT NULL,
          jurisdiccion text NOT NULL,
          activa boolean NOT NULL DEFAULT true
        );
        ALTER TABLE finance.series_comprobantes ADD COLUMN IF NOT EXISTS negocio_id uuid;
        CREATE TABLE finance.proyecciones (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          nombre text NOT NULL,
          horizonte_meses integer NOT NULL,
          supuestos jsonb NOT NULL,
          filas jsonb NOT NULL,
          totales jsonb NOT NULL,
          inversion_inicial_cents integer NOT NULL,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE finance.metricas_mensuales (
          periodo date NOT NULL,
          tipo text NOT NULL,
          monto_cents integer NOT NULL DEFAULT 0,
          cantidad integer NOT NULL DEFAULT 0,
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          PRIMARY KEY (periodo, tipo)
        );
        CREATE TABLE finance.metricas_vendedores (
          vendedor_id uuid NOT NULL,
          periodo date NOT NULL,
          ventas integer NOT NULL DEFAULT 0,
          monto_cents integer NOT NULL DEFAULT 0,
          comision_cents integer NOT NULL DEFAULT 0,
          devoluciones integer NOT NULL DEFAULT 0,
          primera_venta_en timestamptz,
          ultima_venta_en timestamptz,
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          PRIMARY KEY (vendedor_id, periodo)
        );
        CREATE TABLE finance.eventos_procesados (
          event_id uuid PRIMARY KEY,
          tipo text NOT NULL,
          procesado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE finance.ventas_lineas (
          order_id uuid NOT NULL,
          linea_clave text NOT NULL,
          empresa_id uuid NOT NULL,
          negocio_id uuid,
          directa boolean NOT NULL DEFAULT false,
          base_cents integer NOT NULL,
          impuesto_cents integer NOT NULL DEFAULT 0,
          comision_cents integer NOT NULL DEFAULT 0,
          vendedor_cents integer NOT NULL DEFAULT 0,
          empresario_cents integer NOT NULL DEFAULT 0,
          cantidad integer NOT NULL DEFAULT 1,
          revertido_cantidad integer NOT NULL DEFAULT 0,
          revertido_base_cents integer NOT NULL DEFAULT 0,
          revertido_impuesto_cents integer NOT NULL DEFAULT 0,
          revertido_comision_cents integer NOT NULL DEFAULT 0,
          revertido_vendedor_cents integer NOT NULL DEFAULT 0,
          revertido_empresario_cents integer NOT NULL DEFAULT 0,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          PRIMARY KEY (order_id, linea_clave)
        );
        CREATE TABLE finance.devoluciones_reembolsadas (
          devolucion_id uuid PRIMARY KEY,
          order_id uuid NOT NULL,
          empresa_id uuid,
          reembolsado_cents integer NOT NULL DEFAULT 0,
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE finance.outbox (
          event_id uuid PRIMARY KEY,
          tipo text NOT NULL,
          payload jsonb NOT NULL,
          estado text NOT NULL DEFAULT 'pendiente',
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          publicado_en timestamptz
        );

        CREATE TABLE finance.idempotencia_http (
          actor_id text NOT NULL,
          clave text NOT NULL,
          metodo text NOT NULL,
          ruta text NOT NULL,
          request_hash text NOT NULL,
          estado text NOT NULL DEFAULT 'en_proceso',
          status integer,
          content_type text,
          respuesta bytea,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          completado_en timestamptz,
          PRIMARY KEY (actor_id, clave)
        );

        INSERT INTO finance.plan_cuentas (codigo, nombre, tipo, naturaleza, nivel) VALUES
          ('1.1.1', 'Caja', 'ACTIVO', 'DEUDORA', 3),
          ('2.1.1', 'Acreedores vendedores', 'PASIVO', 'ACREEDORA', 3),
          ('2.1.2', 'Fondos por liquidar', 'PASIVO', 'ACREEDORA', 3),
          ('2.1.3', 'IVA por pagar', 'PASIVO', 'ACREEDORA', 3),
          ('2.1.6', 'Acreedores empresarios', 'PASIVO', 'ACREEDORA', 3),
          ('4.1', 'Ingresos por comisiones', 'INGRESO', 'ACREEDORA', 1),
          ('5.1', 'Gastos operativos', 'GASTO', 'DEUDORA', 1);

        INSERT INTO finance.jurisdicciones
          (codigo_pais, nombre, moneda, simbolo_moneda, tasa_iva, tasa_ir, leyes,
           pais_iso, moneda_iso, locale, zona_horaria, perfil)
        VALUES ('NI', 'Nicaragua', 'NIO', 'C$', 0.15, 0.30, '{"iva":"Ley 822"}',
                'NI', 'NIO', 'es-NI', 'America/Managua',
                '{"features":["fiscal.iva","fiscal.declaraciones"]}');

        INSERT INTO finance.tasas_impuesto (jurisdiccion, codigo, nombre, tasa, exenta)
        VALUES ('NI', 'GENERAL', 'Tasa general', 0.15, false),
               ('NI', 'EXENTA', 'Exento', 0, true);

        INSERT INTO finance.series_comprobantes
          (serie, tipo, prefijo, secuencial_actual, ruc_emisor, jurisdiccion)
        VALUES ('F001', 'FACTURA', 'F001-', 0, 'RUC-1', 'NI'),
               ('NC001', 'NOTA_CREDITO', 'NC001-', 0, 'RUC-1', 'NI');
        "#,
    )
    .execute(&pool)
    .await
    .expect("migracion finance");
    pool.close().await;
}

#[tokio::test]
async fn debe_registrar_asientos_y_leer_libros() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Contabilidad::nueva(Arc::clone(&db), Outbox::nueva("finance.outbox"));

        let asiento = contabilidad
            .registrar(ParametrosAsiento {
                concepto: "Venta de prueba".into(),
                tipo: "INGRESO".into(),
                referencia_tipo: Some("order".into()),
                referencia_id: Some("orden-1".into()),
                fecha: None,
                moneda: None,
                creado_por: Some("tester".into()),
                empresa_id: None,
                detalles: vec![
                    DetalleAsiento {
                        cuenta_codigo: "1.1.1".into(),
                        debe_cents: 100_000,
                        haber_cents: 0,
                        concepto: Some("Caja".into()),
                        orden: None,
                    },
                    DetalleAsiento {
                        cuenta_codigo: "2.1.2".into(),
                        debe_cents: 0,
                        haber_cents: 100_000,
                        concepto: Some("Fondos por liquidar".into()),
                        orden: None,
                    },
                ],
            })
            .await
            .expect("asiento");
        assert_eq!(asiento.debe_cents, 100_000);
        assert_eq!(asiento.haber_cents, 100_000);

        let libro = contabilidad
            .libro_diario(None, None, 10)
            .await
            .expect("libro diario");
        assert_eq!(libro.len(), 1);
        assert_eq!(libro[0].concepto, "Venta de prueba");
        assert_eq!(libro[0].detalles.len(), 2);

        let mayor = contabilidad
            .libro_mayor("1.1.1", None)
            .await
            .expect("libro mayor");
        assert_eq!(mayor.saldo_final_cents, 100_000);
        assert_eq!(mayor.movimientos.len(), 1);

        let evento: (String, String) =
            sqlx::query_as("SELECT tipo, estado FROM finance.outbox LIMIT 1")
                .fetch_one(db.pool())
                .await
                .expect("outbox");
        assert_eq!(evento.0, "asiento.registrado");
        assert_eq!(evento.1, "pendiente");

        let anulado = contabilidad.anular(&asiento.id).await.expect("anular");
        assert_eq!(anulado.expect("asiento").estado, "ANULADO");
        assert!(contabilidad
            .anular(&Uuid::new_v4().to_string())
            .await
            .expect("inexistente")
            .is_none());
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_asientos_descuadrados_en_la_base() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Contabilidad::nueva(Arc::clone(&db), Outbox::nueva("finance.outbox"));
        let error = contabilidad
            .registrar(ParametrosAsiento {
                concepto: "Descuadre".into(),
                tipo: "MANUAL".into(),
                referencia_tipo: None,
                referencia_id: None,
                fecha: None,
                moneda: None,
                creado_por: None,
                empresa_id: None,
                detalles: vec![
                    DetalleAsiento {
                        cuenta_codigo: "1.1.1".into(),
                        debe_cents: 100,
                        haber_cents: 0,
                        concepto: None,
                        orden: None,
                    },
                    DetalleAsiento {
                        cuenta_codigo: "2.1.2".into(),
                        debe_cents: 0,
                        haber_cents: 90,
                        concepto: None,
                        orden: None,
                    },
                ],
            })
            .await
            .expect_err("descuadrado");
        assert_eq!(error.codigo, "PARTIDA_DOBLE_DESCUADRADA");
    })
    .await
}

#[tokio::test]
async fn debe_aislar_el_libro_de_comercio_por_ambito() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let comercio = Comercio::nuevo(Arc::clone(&db));

        let vendedor = usuario("vendedor", None);
        let otro = UsuarioContexto {
            user_id: "33333333-3333-4333-8333-333333333333".into(),
            rol: "vendedor".into(),
            ..Default::default()
        };
        let creado = comercio
            .crear(
                "clientes",
                json!({"name": "Ana", "phone": "8888-1111"}),
                &vendedor,
            )
            .await
            .expect("cliente");
        assert_eq!(creado["name"], "Ana");
        assert!(comercio
            .listar("clientes", &otro, None)
            .await
            .expect("listado")
            .is_empty());
        assert_eq!(
            comercio
                .listar("clientes", &vendedor, None)
                .await
                .expect("listado")
                .len(),
            1
        );

        let empresario = usuario("empresario", Some("44444444-4444-4444-8444-444444444444"));
        let gasto = comercio
            .crear_gasto(
                Gasto {
                    date: "2026-11-13".into(),
                    concept: "Luz".into(),
                    category: "servicios".into(),
                    tipo: "inmediato".into(),
                    amount_cents: 1_500,
                    payment_method: "efectivo".into(),
                    ..Default::default()
                },
                &empresario,
            )
            .await
            .expect("gasto");
        assert_eq!(gasto["status"], "pendiente");
        assert!(comercio
            .crear_gasto(
                Gasto {
                    date: "2026-11-13".into(),
                    concept: "Luz".into(),
                    category: "x".into(),
                    tipo: "inmediato".into(),
                    amount_cents: 1,
                    payment_method: "efectivo".into(),
                    ..Default::default()
                },
                &vendedor,
            )
            .await
            .is_err());
    })
    .await
}

#[tokio::test]
async fn debe_crear_parte_y_buyer_id_para_clientes_de_comercio() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let comercio = Comercio::con_partes(
            Arc::clone(&db),
            Arc::new(PartesFake {
                db: Arc::clone(&db),
            }),
        );
        let empresa = "44444444-4444-4444-8444-444444444444";
        let empresario = usuario("empresario", Some(empresa));

        let creado = comercio
            .crear_cliente(
                ClienteComercio {
                    name: "  Ana Pérez  ".into(),
                    phone: Some("8888-1111".into()),
                    email: Some("ana@example.com".into()),
                    company: Some("ACME".into()),
                    ..Default::default()
                },
                &empresario,
            )
            .await
            .expect("cliente");
        assert_eq!(creado["name"], "Ana Pérez");
        let buyer_id = creado["buyerId"].as_str().expect("buyerId");
        let parte_id = Uuid::parse_str(buyer_id).expect("uuid de parte");
        let enlazado: Option<Uuid> = sqlx::query_scalar(
            "SELECT parte_id FROM finance.workspace_registros WHERE id = $1::uuid",
        )
        .bind(Uuid::parse_str(creado["id"].as_str().expect("id")).unwrap())
        .fetch_one(db.pool())
        .await
        .expect("registro");
        assert_eq!(enlazado, Some(parte_id));
        let (tipo, nombre_comercial): (String, String) = sqlx::query_as(
            "SELECT tipo, nombre_comercial FROM identity.partes WHERE id = $1::uuid",
        )
        .bind(parte_id)
        .fetch_one(db.pool())
        .await
        .expect("parte");
        assert_eq!(tipo, "organizacion");
        assert_eq!(nombre_comercial, "ACME");

        let importados = comercio
            .importar_clientes(
                ImportarClientes {
                    clientes: vec![ClienteComercio {
                        name: "Luis".into(),
                        phone: Some("7777-2222".into()),
                        ..Default::default()
                    }],
                },
                &empresario,
            )
            .await
            .expect("importacion");
        assert_eq!(importados.imported, 1);
        let clientes = comercio
            .listar("clientes", &empresario, None)
            .await
            .expect("listado");
        assert_eq!(clientes.len(), 2);
        assert!(clientes.iter().all(|cliente| cliente
            .get("buyerId")
            .and_then(|value| value.as_str())
            .is_some()));
        let partes: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM identity.partes WHERE empresa_id = $1::uuid")
                .bind(Uuid::parse_str(empresa).unwrap())
                .fetch_one(db.pool())
                .await
                .expect("conteo");
        assert_eq!(partes, 2);
    })
    .await
}

#[tokio::test]
async fn debe_registrar_y_compensar_el_credito_de_una_orden() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let comercio = Comercio::nuevo(Arc::clone(&db));
        let empresa = "44444444-4444-4444-8444-444444444444";
        let parte = Uuid::new_v4().to_string();
        sqlx::query("INSERT INTO identity.partes (id, empresa_id, nombre) VALUES ($1, $2, 'Ana')")
            .bind(Uuid::parse_str(&parte).unwrap())
            .bind(Uuid::parse_str(empresa).unwrap())
            .execute(db.pool())
            .await
            .expect("parte");
        let empresario = usuario("empresario", Some(empresa));
        let cuenta = comercio
            .guardar_cuenta_credito(
                &parte,
                CuentaCreditoInput {
                    limite_cents: 10_000,
                    activo: Some(true),
                },
                &empresario,
                None,
            )
            .await
            .expect("cuenta");
        assert_eq!(cuenta.disponible_cents, 10_000);

        let entrada = CreditoInterno {
            empresa_id: empresa.into(),
            parte_id: parte.clone(),
            order_id: "22222222-2222-4222-8222-222222222222".into(),
            monto_cents: 4_000,
            concepto: "Pedido".into(),
            vendedor_id: None,
        };
        let credito = comercio
            .registrar_credito_orden(entrada.clone())
            .await
            .expect("credito");
        let credito_id = credito["credito_id"].as_str().expect("id").to_string();
        let repetido = comercio
            .registrar_credito_orden(entrada)
            .await
            .expect("idempotente");
        assert_eq!(repetido["credito_id"].as_str(), Some(credito_id.as_str()));

        let cuentas = comercio
            .listar_cuentas_credito(&empresario, None)
            .await
            .expect("cuentas");
        assert_eq!(cuentas[0].usado_cents, 4_000);
        assert_eq!(cuentas[0].disponible_cents, 6_000);

        assert!(comercio
            .anular_credito_orden("22222222-2222-4222-8222-222222222222")
            .await
            .expect("anular"));
        assert!(!comercio
            .anular_credito_orden("22222222-2222-4222-8222-222222222222")
            .await
            .expect("anular de nuevo"));
    })
    .await
}

#[tokio::test]
async fn debe_resolver_y_guardar_la_jurisdiccion_por_tenant() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let tributacion = Tributacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            contabilidad,
        );
        let empresa = Uuid::new_v4().to_string();
        let negocio = Uuid::new_v4().to_string();

        let guardada = tributacion
            .guardar_configuracion_fiscal(&empresa, None, "ni")
            .await
            .expect("config empresa");
        assert_eq!(guardada.codigo_pais, "NI");
        assert_eq!(guardada.moneda, "NIO");

        let leida = tributacion
            .jurisdiccion_de(&empresa, Some(&negocio))
            .await
            .expect("lectura")
            .expect("jurisdiccion");
        assert_eq!(leida.codigo_pais, "NI");

        let negocio_guardado = tributacion
            .guardar_configuracion_fiscal(&empresa, Some(&negocio), "NI")
            .await
            .expect("config negocio");
        assert_eq!(negocio_guardado.codigo_pais, "NI");

        let inexistente = tributacion
            .guardar_configuracion_fiscal(&empresa, None, "XX")
            .await
            .expect_err("jurisdiccion inexistente");
        assert_eq!(inexistente.codigo, "NO_ENCONTRADO");
    })
    .await
}

#[tokio::test]
async fn debe_generar_declaraciones_idempotentes() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let tributacion = Tributacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
        );
        let periodo = PeriodoMensual {
            inicio: "2026-10-01".into(),
            fin: "2026-10-31".into(),
        };
        let generadas = tributacion
            .generar_declaraciones(Some(periodo.clone()), None)
            .await
            .expect("declaraciones");
        let tipos: Vec<&str> = generadas.iter().map(|d| d.tipo.as_str()).collect();
        assert!(tipos.contains(&"IVA"));
        assert!(tipos.contains(&"IR"));
        assert_eq!(tipos.len(), 2);

        let repetidas = tributacion
            .generar_declaraciones(Some(periodo), None)
            .await
            .expect("repetidas");
        let ids: Vec<&str> = generadas.iter().map(|d| d.id.as_str()).collect();
        let ids_repetidos: Vec<&str> = repetidas.iter().map(|d| d.id.as_str()).collect();
        assert_eq!(ids, ids_repetidos);

        let presentada = tributacion
            .presentar(&generadas[0].id)
            .await
            .expect("presentar")
            .expect("declaracion");
        assert_eq!(presentada.estado, "PRESENTADA");
        let pagada = tributacion
            .marcar_pagada(&generadas[0].id)
            .await
            .expect("pagar")
            .expect("declaracion");
        assert_eq!(pagada.estado, "PAGADA");

        let listado = tributacion
            .declaraciones(FiltrosDeclaracion {
                empresa_id: None,
                tipo: Some("IVA".into()),
                periodo_inicio: None,
                estado: None,
            })
            .await
            .expect("listado");
        assert_eq!(listado.len(), 1);
    })
    .await
}

#[tokio::test]
async fn debe_emitir_comprobantes_con_secuencial_consecutivo() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            false,
        );
        let primero: Comprobante = facturacion
            .emitir(
                EmitirComprobante {
                    tipo: "FACTURA".into(),
                    orden_id: "22222222-2222-4222-8222-222222222222".into(),
                    parte_id: None,
                    razon_social: Some("Ana".into()),
                    ruc: None,
                },
                None,
                None,
            )
            .await
            .expect("comprobante");
        assert_eq!(primero.estado, "BORRADOR");
        assert_eq!(primero.numero, "F001-00000001");
        assert_eq!(primero.base_gravada_cents, 100_000);
        assert_eq!(primero.iva_cents, 15_000);
        assert_eq!(primero.total_cents, 115_000);
        assert!(primero.emitido_en.is_none());

        let segundo = facturacion
            .emitir(
                EmitirComprobante {
                    tipo: "FACTURA".into(),
                    orden_id: "22222222-2222-4222-8222-222222222222".into(),
                    parte_id: None,
                    razon_social: None,
                    ruc: None,
                },
                None,
                None,
            )
            .await
            .expect("segundo");
        assert_eq!(segundo.numero, "F001-00000002");

        let anulado = facturacion
            .anular(&primero.id, None, None)
            .await
            .expect("anular")
            .expect("comprobante");
        assert_eq!(anulado.estado, "ANULADO");

        let series = facturacion.series().await.expect("series");
        assert_eq!(series[0].secuencial_actual, 2);

        let inexistente = facturacion
            .emitir(
                EmitirComprobante {
                    tipo: "FACTURA".into(),
                    orden_id: "99999999-9999-4999-8999-999999999999".into(),
                    parte_id: None,
                    razon_social: None,
                    ruc: None,
                },
                None,
                None,
            )
            .await
            .expect_err("orden inexistente");
        assert_eq!(inexistente.codigo, "NO_ENCONTRADO");
    })
    .await
}

#[tokio::test]
async fn debe_reutilizar_el_snapshot_de_iva_de_la_orden() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesSnapshot),
            false,
        );
        let comprobante = facturacion
            .emitir(
                EmitirComprobante {
                    tipo: "FACTURA".into(),
                    orden_id: "33333333-3333-4333-8333-333333333333".into(),
                    parte_id: None,
                    razon_social: Some("Ana".into()),
                    ruc: None,
                },
                None,
                None,
            )
            .await
            .expect("comprobante");
        assert_eq!(comprobante.base_gravada_cents, 20_000);
        assert_eq!(comprobante.iva_cents, 3_000);
        assert_eq!(comprobante.total_cents, 23_000);
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_tasas_y_retencion_por_region() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let tributacion = Tributacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
        );
        let tasas = tributacion
            .guardar_tasas(
                "NI",
                vec![
                    CrearTasaImpuesto {
                        codigo: "GENERAL".into(),
                        nombre: "Tasa general".into(),
                        tasa_por_mil: 150,
                        exenta: false,
                        activa: None,
                    },
                    CrearTasaImpuesto {
                        codigo: "EXENTA".into(),
                        nombre: "Exento".into(),
                        tasa_por_mil: 0,
                        exenta: true,
                        activa: None,
                    },
                ],
            )
            .await
            .expect("tasas");
        assert!(tasas.iter().any(|tasa| tasa.codigo == "GENERAL"));
        assert!(tasas
            .iter()
            .any(|tasa| tasa.codigo == "EXENTA" && tasa.exenta));

        let actualizada = tributacion
            .actualizar_jurisdiccion(
                "NI",
                ActualizarJurisdiccion {
                    retencion_activa: Some(true),
                    tasa_retencion_por_mil: Some(20),
                    ..Default::default()
                },
            )
            .await
            .expect("retencion");
        assert!(actualizada.retencion_activa);
        assert_eq!(actualizada.tasa_retencion, 0.02);

        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesSnapshot),
            true,
        );
        let comprobante = facturacion
            .emitir(
                EmitirComprobante {
                    tipo: "FACTURA".into(),
                    orden_id: "33333333-3333-4333-8333-333333333333".into(),
                    parte_id: None,
                    razon_social: Some("Ana".into()),
                    ruc: None,
                },
                None,
                None,
            )
            .await
            .expect("comprobante con retencion");
        // Base 200.00, IVA 30.00 y retención 2 % sobre la base.
        assert_eq!(comprobante.base_gravada_cents, 20_000);
        assert_eq!(comprobante.iva_cents, 3_000);
        assert_eq!(comprobante.retencion_cents, 400);
        assert_eq!(comprobante.retencion_tasa_bps, 200);
    })
    .await
}

#[tokio::test]
async fn debe_usar_serie_del_tenant_y_generar_declaracion_por_tenant() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let empresa = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        sqlx::query(
            "INSERT INTO identity.empresas (id, region_tributaria)
             VALUES ($1::uuid, 'NI')",
        )
        .bind(empresa)
        .execute(db.pool())
        .await
        .expect("empresa");
        let hoy = chrono::Local::now().format("%Y-%m-%d").to_string();
        sqlx::query(
            "INSERT INTO finance.workspace_registros (tenant_id, recurso, datos)
             VALUES ($1::uuid, 'gastos', jsonb_build_object('date', $2, 'amountCents', 5000))",
        )
        .bind(empresa)
        .bind(&hoy)
        .execute(db.pool())
        .await
        .expect("gasto tenant");

        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesSnapshot),
            true,
        );
        facturacion
            .crear_serie(
                "F900",
                "FACTURA",
                "F900-",
                "RUC-TENANT",
                "NI",
                Some(empresa),
                None,
                true,
            )
            .await
            .expect("serie tenant");
        let comprobante = facturacion
            .emitir(
                EmitirComprobante {
                    tipo: "FACTURA".into(),
                    orden_id: "33333333-3333-4333-8333-333333333333".into(),
                    parte_id: None,
                    razon_social: Some("Ana".into()),
                    ruc: None,
                },
                None,
                None,
            )
            .await
            .expect("comprobante tenant");
        assert_eq!(comprobante.serie, "F900");
        assert_eq!(comprobante.empresa_id.as_deref(), Some(empresa));

        let tributacion = Tributacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
        );
        let periodo = Tributacion::periodo_del_mes(chrono::Local::now().date_naive());
        let declaraciones = tributacion
            .generar_declaraciones(Some(periodo), Some(empresa))
            .await
            .expect("declaraciones tenant");
        assert!(declaraciones
            .iter()
            .all(|declaracion| { declaracion.empresa_id.as_deref() == Some(empresa) }));
        let iva = declaraciones
            .iter()
            .find(|declaracion| declaracion.tipo == "IVA")
            .expect("IVA tenant");
        assert_eq!(iva.base_gravada_cents, 20_000);
        assert_eq!(iva.iva_debitado_cents, 3_000);
        let ir = declaraciones
            .iter()
            .find(|declaracion| declaracion.tipo == "IR")
            .expect("IR tenant");
        assert_eq!(ir.renta_bruta_cents, 20_000);
        assert_eq!(ir.renta_gravable_cents, 15_000);
        assert_eq!(ir.ir_a_pagar_cents, 4_500);
    })
    .await
}

#[tokio::test]
async fn debe_emitir_nota_de_credito_parcial() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            true,
        );
        let nota = facturacion
            .emitir_nota_credito(NotaCreditoDto {
                orden_id: "22222222-2222-4222-8222-222222222222".into(),
                devolucion_id: "44444444-4444-4444-8444-444444444444".into(),
                empresa_id: "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".into(),
                negocio_id: None,
                parte_id: None,
                base_cents: 10_000,
                iva_cents: 1_500,
                total_cents: 11_500,
                moneda: Some("NIO".into()),
                items: json!([{"sku": "SKU-1", "cantidad": 1}]),
            })
            .await
            .expect("nota credito");
        assert_eq!(nota.tipo, "NOTA_CREDITO");
        assert_eq!(nota.estado, "EMITIDO");
        assert_eq!(nota.base_gravada_cents, 10_000);
        assert_eq!(nota.iva_cents, 1_500);
        assert_eq!(nota.total_cents, 11_500);
        assert_eq!(nota.numero, "NC001-00000001");

        let asientos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM finance.asientos
              WHERE referencia_id = $1 AND referencia_tipo = 'comprobante'",
        )
        .bind(&nota.id)
        .fetch_one(db.pool())
        .await
        .expect("asientos");
        assert_eq!(asientos, 1);
    })
    .await
}

#[tokio::test]
async fn debe_emitir_electronica_y_generar_pdf_cuando_el_tenant_lo_activa() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let tributacion = Tributacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
        );
        tributacion
            .guardar_configuracion_facturacion(
                "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                None,
                "NI",
                true,
                true,
                "simulado",
                "pruebas",
                false,
                true,
            )
            .await
            .expect("configuracion");
        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            true,
        );
        let comprobante = facturacion
            .emitir(
                EmitirComprobante {
                    tipo: "FACTURA".into(),
                    orden_id: "22222222-2222-4222-8222-222222222222".into(),
                    parte_id: None,
                    razon_social: Some("Cliente".into()),
                    ruc: None,
                },
                None,
                None,
            )
            .await
            .expect("comprobante");
        assert_eq!(comprobante.electronica_estado.as_deref(), Some("no_fiscal"));
        assert!(comprobante
            .electronica_referencia
            .as_deref()
            .is_some_and(|valor| valor.starts_with("sim-")));

        let pdf = facturacion
            .pdf_de(
                &comprobante.id,
                "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                None,
                None,
            )
            .await
            .expect("pdf")
            .expect("pdf bytes");
        assert!(pdf.starts_with(b"%PDF-1.4"));
        let texto = String::from_utf8_lossy(&pdf);
        assert!(texto.contains("RUC-1"));
        assert!(texto.contains("SKU-60"));
        assert!(texto.contains("COMPROBANTE NO FISCAL"));
        let guardados: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM finance.comprobante_pdf WHERE comprobante_id = $1::uuid",
        )
        .bind(&comprobante.id)
        .fetch_one(db.pool())
        .await
        .expect("pdf guardado");
        assert_eq!(guardados, 1);
        let pdf_repetido = facturacion
            .pdf_de(
                &comprobante.id,
                "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                None,
                None,
            )
            .await
            .expect("pdf")
            .expect("pdf bytes");
        assert_eq!(pdf, pdf_repetido);
    })
    .await
}

#[tokio::test]
async fn debe_fallar_cerrado_si_el_piloto_no_acepta_facturacion_sin_certificar() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let tributacion = Tributacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
        );
        tributacion
            .guardar_configuracion_facturacion(
                "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                None,
                "NI",
                true,
                true,
                "simulado",
                "pruebas",
                false,
                true,
            )
            .await
            .expect("configuracion");
        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            true,
        )
        .con_certificacion(false, false);
        let error = facturacion
            .emitir(
                EmitirComprobante {
                    tipo: "FACTURA".into(),
                    orden_id: "22222222-2222-4222-8222-222222222222".into(),
                    parte_id: None,
                    razon_social: Some("Cliente".into()),
                    ruc: None,
                },
                None,
                None,
            )
            .await
            .expect_err("no debe emitir con simulador sin aceptacion");
        assert_eq!(error.codigo, "FACTURACION_NO_CERTIFICADA");
        let comprobantes: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM finance.comprobantes
              WHERE empresa_id = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa'::uuid",
        )
        .fetch_one(db.pool())
        .await
        .expect("comprobantes");
        assert_eq!(comprobantes, 0);
    })
    .await
}

#[tokio::test]
async fn debe_procesar_eventos_financieros_una_sola_vez() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let consumidor = Consumidor::nuevo(
            Arc::clone(&db),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            0.12,
        );
        let evento = json!({
            "event_id": "66666666-6666-4666-8666-666666666666",
            "tipo": "payment.procesado",
            "ocurrido_en": "2026-11-13T10:00:00.000Z",
            "data": {
                "order_id": "22222222-2222-4222-8222-222222222222",
                "monto_cents": 115000,
                "estado": "procesado",
                "metodo": "simulado"
            }
        });
        consumidor.manejar(&evento).await.expect("evento");
        consumidor.manejar(&evento).await.expect("idempotente");

        let asientos: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM finance.asientos")
            .fetch_one(db.pool())
            .await
            .expect("asientos");
        assert_eq!(asientos, 1);
        let gmv: i32 = sqlx::query_scalar(
            "SELECT monto_cents FROM finance.metricas_mensuales WHERE tipo = 'gmv'",
        )
        .fetch_one(db.pool())
        .await
        .expect("gmv");
        assert_eq!(gmv, 115_000);
        let pedidos: i32 = sqlx::query_scalar(
            "SELECT cantidad FROM finance.metricas_mensuales WHERE tipo = 'pedidos'",
        )
        .fetch_one(db.pool())
        .await
        .expect("pedidos");
        assert_eq!(pedidos, 1);

        let comision = json!({
            "event_id": "77777777-7777-4777-8777-777777777777",
            "tipo": "comision.acreditada",
            "ocurrido_en": "2026-11-13T10:05:00.000Z",
            "data": {
                "order_id": "22222222-2222-4222-8222-222222222222",
                "monto_cents": 13800,
                "monto_vendedor_cents": 100150,
                "monto_empresario_cents": 0,
                "participacion_empresa_cents": 1050,
                "vendedor_id": "11111111-1111-4111-8111-111111111111",
                "empresa_id": "44444444-4444-4444-8444-444444444444",
                "tienda_id": "88888888-8888-4888-8888-888888888888"
            }
        });
        consumidor.manejar(&comision).await.expect("comision");
        let total_asientos: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM finance.asientos")
            .fetch_one(db.pool())
            .await
            .expect("asientos");
        assert_eq!(total_asientos, 2);
        let participacion_asentada: i32 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(d.haber_cents), 0)::int
               FROM finance.asiento_detalles d
               JOIN finance.asientos a ON a.id = d.asiento_id
              WHERE a.referencia_id = $1
                AND d.concepto = 'Participacion empresarial (margen de reventa)'",
        )
        .bind("22222222-2222-4222-8222-222222222222")
        .fetch_one(db.pool())
        .await
        .expect("participacion empresarial contabilizada");
        assert_eq!(participacion_asentada, 1_050);
        let empresario_subledger: i32 = sqlx::query_scalar(
            "SELECT empresario_cents FROM finance.ventas_lineas
              WHERE order_id = $1::uuid AND linea_clave = $2",
        )
        .bind(uuid::Uuid::parse_str("22222222-2222-4222-8222-222222222222").expect("order uuid"))
        .bind("22222222-2222-4222-8222-222222222222")
        .fetch_one(db.pool())
        .await
        .expect("subledger empresario");
        assert_eq!(empresario_subledger, 1_050);
        let ventas: i32 =
            sqlx::query_scalar("SELECT ventas FROM finance.metricas_vendedores LIMIT 1")
                .fetch_one(db.pool())
                .await
                .expect("vendedor");
        assert_eq!(ventas, 1);
    })
    .await
}

#[tokio::test]
async fn debe_contabilizar_venta_directa_y_reembolso_rma_sin_ingreso_de_plataforma() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let consumidor = Consumidor::nuevo(
            Arc::clone(&db),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            0.12,
        );
        let order_id = "22222222-2222-4222-8222-222222222222";
        let empresa_id = "44444444-4444-4444-8444-444444444444";
        let vendedor_id = "11111111-1111-4111-8111-111111111111";

        consumidor
            .manejar(&json!({
                "event_id": "80000000-0000-4000-8000-000000000001",
                "tipo": "payment.procesado",
                "data": { "order_id": order_id, "monto_cents": 172_500 }
            }))
            .await
            .expect("pago");

        consumidor
            .manejar(&json!({
                "event_id": "80000000-0000-4000-8000-000000000002",
                "tipo": "comision.acreditada",
                "data": {
                    "order_id": order_id,
                    "linea_clave": "linea-comision",
                    "empresa_id": empresa_id,
                    "vendedor_id": vendedor_id,
                    "base_cents": 100_000,
                    "impuesto_cents": 15_000,
                    "cantidad": 2,
                    "monto_cents": 12_000,
                    "monto_vendedor_cents": 50_000,
                    "monto_empresario_cents": 38_000,
                }
            }))
            .await
            .expect("comision");

        consumidor
            .manejar(&json!({
                "event_id": "80000000-0000-4000-8000-000000000003",
                "tipo": "venta.directa.acreditada",
                "data": {
                    "order_id": order_id,
                    "linea_clave": "linea-directa",
                    "empresa_id": empresa_id,
                    "base_cents": 50_000,
                    "impuesto_cents": 7_500,
                    "cantidad": 1,
                }
            }))
            .await
            .expect("venta directa");

        // La venta directa no debe crear ingreso de comisiones.
        let ingresos: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(debe_cents - haber_cents), 0)::bigint
               FROM finance.asiento_detalles WHERE cuenta_codigo = '4.1'",
        )
        .fetch_one(db.pool())
        .await
        .expect("ingresos");
        assert_eq!(ingresos, -12_000);

        consumidor
            .manejar(&json!({
                "event_id": "80000000-0000-4000-8000-000000000004",
                "tipo": "devolucion.recibida",
                "data": {
                    "order_id": order_id,
                    "devolucion_id": "55555555-5555-4555-8555-555555555555",
                    "empresa_id": empresa_id,
                    "items": [{
                        "linea_clave": "linea-comision",
                        "cantidad": 1,
                        "base_cents": 50_000,
                        "impuesto_cents": 7_500,
                        "monto_cents": 57_500
                    }]
                }
            }))
            .await
            .expect("rma");

        // El RMA revierte la mitad de la comisión, vendedor y empresario; no toca Caja.
        let caja: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(debe_cents - haber_cents), 0)::bigint
               FROM finance.asiento_detalles WHERE cuenta_codigo = '1.1.1'",
        )
        .fetch_one(db.pool())
        .await
        .expect("caja");
        assert_eq!(caja, 172_500);
        let comision_revertida: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(debe_cents - haber_cents), 0)::bigint
               FROM finance.asiento_detalles WHERE cuenta_codigo = '4.1'",
        )
        .fetch_one(db.pool())
        .await
        .expect("comision reverso");
        assert_eq!(comision_revertida, -6_000);
        let revertido: i64 = sqlx::query_scalar(
            "SELECT revertido_cantidad::bigint FROM finance.ventas_lineas
              WHERE order_id = $1::uuid AND linea_clave = 'linea-comision'",
        )
        .bind(order_id)
        .fetch_one(db.pool())
        .await
        .expect("subledger");
        assert_eq!(revertido, 1);

        consumidor
            .manejar(&json!({
                "event_id": "80000000-0000-4000-8000-000000000005",
                "tipo": "devolucion.reembolsada",
                "data": {
                    "order_id": order_id,
                    "devolucion_id": "55555555-5555-4555-8555-555555555555",
                    "monto_cents": 57_500,
                    "reembolsado_cents": 57_500,
                }
            }))
            .await
            .expect("reembolso");
        // Reentrega con otro event_id y el mismo acumulado: no debe sacar caja otra vez.
        consumidor
            .manejar(&json!({
                "event_id": "80000000-0000-4000-8000-000000000006",
                "tipo": "devolucion.reembolsada",
                "data": {
                    "order_id": order_id,
                    "devolucion_id": "55555555-5555-4555-8555-555555555555",
                    "monto_cents": 57_500,
                    "reembolsado_cents": 57_500,
                }
            }))
            .await
            .expect("reembolso idempotente");

        let caja: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(debe_cents - haber_cents), 0)::bigint
               FROM finance.asiento_detalles WHERE cuenta_codigo = '1.1.1'",
        )
        .fetch_one(db.pool())
        .await
        .expect("caja final");
        assert_eq!(caja, 115_000);
        let asientos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM finance.asientos WHERE referencia_id = $1",
        )
        .bind(order_id)
        .fetch_one(db.pool())
        .await
        .expect("asientos");
        // pago + comisión + venta directa + reverso RMA + reembolso
        assert_eq!(asientos, 5);
    })
    .await
}

#[tokio::test]
async fn debe_guardar_y_releer_proyecciones() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let proyecciones = Proyecciones::nueva(Arc::clone(&db));
        let creada = proyecciones
            .crear("Plan base", SupuestosProyeccion::supuestos_informe())
            .await
            .expect("crear");
        assert_eq!(creada.filas.len(), 12);
        let listado = proyecciones.listar().await.expect("listar");
        assert_eq!(listado.len(), 1);
        assert_eq!(listado[0].nombre, "Plan base");
        let obtenida = proyecciones
            .obtener(&creada.id)
            .await
            .expect("obtener")
            .expect("proyeccion");
        assert_eq!(obtenida.totales.gmv_cents, creada.totales.gmv_cents);
        assert_eq!(obtenida.filas.len(), 12);
    })
    .await
}

#[tokio::test]
async fn debe_registrar_y_leer_tipos_de_cambio() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let comercio = Comercio::nuevo(Arc::clone(&db));
        let actor = usuario("super_admin", None);
        let fila = comercio
            .registrar_tipo_cambio("nio", "usd", "36.50000000", &actor)
            .await
            .expect("tipo de cambio");
        assert_eq!(fila["base"], "NIO");
        assert_eq!(fila["quote"], "USD");

        let vigente = comercio
            .tipo_cambio_vigente("NIO", "USD")
            .await
            .expect("vigente")
            .expect("existe");
        assert_eq!(vigente["base"], "NIO");

        let lista = comercio
            .listar_tipos_cambio(Some("NIO"), Some("USD"))
            .await
            .expect("lista");
        assert_eq!(lista.len(), 1);

        let error = comercio
            .registrar_tipo_cambio("NIO", "NIO", "1", &actor)
            .await
            .expect_err("misma moneda");
        assert_eq!(error.codigo, "VALIDACION");
    })
    .await
}

#[tokio::test]
async fn debe_purgar_los_datos_personales_del_tenant_en_finanzas() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            true,
        );
        let empresa = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let comprobante = facturacion
            .emitir(
                EmitirComprobante {
                    orden_id: "22222222-2222-4222-8222-222222222222".into(),
                    parte_id: None,
                    tipo: "FACTURA".into(),
                    razon_social: Some("Cliente PII".into()),
                    ruc: Some("RUC-PII".into()),
                },
                None,
                None,
            )
            .await
            .expect("comprobante");
        Tributacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
        )
        .guardar_configuracion_fiscal(empresa, None, "NI")
        .await
        .expect("config");

        facturacion
            .purgar_tenant(empresa, &[], &[])
            .await
            .expect("purga");

        let datos: serde_json::Value = sqlx::query_scalar(
            "SELECT datos_cliente FROM finance.comprobantes WHERE id = $1::uuid",
        )
        .bind(&comprobante.id)
        .fetch_one(db.pool())
        .await
        .expect("datos");
        assert_eq!(datos, json!({ "redactado": true }));
        let configuraciones: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM finance.configuracion_fiscal WHERE empresa_id = $1::uuid",
        )
        .bind(empresa)
        .fetch_one(db.pool())
        .await
        .expect("config");
        assert_eq!(configuraciones, 0);
    })
    .await
}

#[tokio::test]
async fn debe_exportar_los_datos_fiscales_del_tenant() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            true,
        );
        let empresa = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let comprobante = facturacion
            .emitir(
                EmitirComprobante {
                    orden_id: "22222222-2222-4222-8222-222222222222".into(),
                    parte_id: None,
                    tipo: "FACTURA".into(),
                    razon_social: Some("Cliente export".into()),
                    ruc: Some("RUC-EXPORT".into()),
                },
                None,
                None,
            )
            .await
            .expect("comprobante");
        let datos = facturacion
            .exportar_tenant(empresa, &[], &[])
            .await
            .expect("exportar");
        let comprobantes = datos["comprobantes"].as_array().expect("comprobantes");
        assert!(comprobantes
            .iter()
            .any(|valor| valor["id"] == comprobante.id));
        assert!(datos["asientos"].is_array());
    })
    .await
}

#[tokio::test]
async fn debe_guardar_el_pdf_en_storage_cuando_esta_configurado() {
    __core_engine_en_contexto(async {

        use axum::extract::State;
        use axum::http::header;
        use axum::response::IntoResponse;
        use axum::routing::{get, post};
        use axum::{Json, Router};
        use std::sync::Arc as StdArc;
        use tokio::sync::Mutex as TokioMutex;

        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));

        Tributacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
        )
        .guardar_configuracion_facturacion(
            "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
            None,
            "NI",
            false,
            true,
            "simulado",
            "pruebas",
            false,
            true,
        )
        .await
        .expect("configuracion pdf");

        let almacen = StdArc::new(TokioMutex::new(Vec::<u8>::new()));
        let app = Router::new()
            .route(
                "/internal/storage/objetos",
                post(
                    |State(bytes): State<StdArc<TokioMutex<Vec<u8>>>>,
                     Json(dto): Json<serde_json::Value>| async move {
                        use base64::Engine;
                        let contenido = dto
                            .get("contenido_base64")
                            .and_then(serde_json::Value::as_str)
                            .unwrap_or_default();
                        let decodificado = base64::engine::general_purpose::STANDARD
                            .decode(contenido)
                            .unwrap_or_default();
                        *bytes.lock().await = decodificado;
                        Json(json!({ "id": "77777777-7777-4777-8777-777777777777" }))
                    },
                ),
            )
            .route(
                "/internal/storage/objetos/{id}/contenido",
                get(
                    |State(bytes): State<StdArc<TokioMutex<Vec<u8>>>>| async move {
                        let bytes = bytes.lock().await.clone();
                        ([(header::CONTENT_TYPE, "application/pdf")], bytes).into_response()
                    },
                ),
            )
            .with_state(almacen);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let direccion = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let facturacion = Facturacion::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            true,
        )
        .con_pdf_almacen(finance_service::pdf_almacen::PdfAlmacen::nueva(
            format!("http://{direccion}"),
            Some("clave".into()),
            2000,
        ));
        let comprobante = facturacion
            .emitir(
                EmitirComprobante {
                    orden_id: "22222222-2222-4222-8222-222222222222".into(),
                    parte_id: None,
                    tipo: "FACTURA".into(),
                    razon_social: Some("Cliente storage".into()),
                    ruc: None,
                },
                None,
                None,
            )
            .await
            .expect("comprobante");
        let pdf = facturacion
            .pdf_de(
                &comprobante.id,
                "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                None,
                None,
            )
            .await
            .expect("pdf")
            .expect("bytes");
        assert!(pdf.starts_with(b"%PDF-1.4"));
        let guardado: (Option<Vec<u8>>, Option<String>) = sqlx::query_as(
            "SELECT contenido, objeto_id::text FROM finance.comprobante_pdf WHERE comprobante_id = $1::uuid",
        )
        .bind(&comprobante.id)
        .fetch_one(db.pool())
        .await
        .expect("fila");
        assert!(guardado.0.is_none());
        assert_eq!(
            guardado.1.as_deref(),
            Some("77777777-7777-4777-8777-777777777777")
        );
        let repetido = facturacion
            .pdf_de(
                &comprobante.id,
                "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa",
                None,
                None,
            )
            .await
            .expect("pdf")
            .expect("bytes");
        assert_eq!(pdf, repetido);

        })
        .await
}

fn __core_engine_contexto_pruebas() -> finance_service::logs::ContextoCorrelacion {
    finance_service::logs::ContextoCorrelacion {
        request_id: "pruebas".to_string(),
        servicio: "pruebas".to_string(),
        usuario_id: Some("00000000-0000-0000-0000-000000000000".to_string()),
        rol: Some("super_admin".to_string()),
        tenant_id: None,
        negocio_id: None,
        rol_empresa_id: None,
        tienda_id: None,
        permisos: Vec::new(),
    }
}

async fn __core_engine_en_contexto<F, T>(futuro: F) -> T
where
    F: std::future::Future<Output = T>,
{
    finance_service::logs::ejecutar_con_contexto(__core_engine_contexto_pruebas(), futuro).await
}

#[tokio::test]
async fn no_debe_duplicar_asientos_con_entregas_concurrentes_del_mismo_evento() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = Arc::new(Db::conectar(&url).await.expect("db"));
        let contabilidad = Arc::new(Contabilidad::nueva(
            Arc::clone(&db),
            Outbox::nueva("finance.outbox"),
        ));
        let consumidor = Arc::new(Consumidor::nuevo(
            Arc::clone(&db),
            Arc::clone(&contabilidad),
            Arc::new(OrdenesFijas),
            0.12,
        ));
        let evento = json!({
            "event_id": "99999999-9999-4999-8999-999999999999",
            "tipo": "payment.procesado",
            "ocurrido_en": "2026-11-13T10:00:00.000Z",
            "data": {
                "order_id": "22222222-2222-4222-8222-222222222222",
                "monto_cents": 115000,
                "estado": "procesado",
                "metodo": "simulado"
            }
        });
        let mut bloqueo = db.pool().begin().await.expect("bloqueo");
        sqlx::query("LOCK TABLE finance.metricas_mensuales IN ACCESS EXCLUSIVE MODE")
            .execute(&mut *bloqueo)
            .await
            .expect("lock metricas");
        let c1 = Arc::clone(&consumidor);
        let c2 = Arc::clone(&consumidor);
        let e1 = evento.clone();
        let e2 = evento;
        let t1 = tokio::spawn(async move { c1.manejar(&e1).await });
        let t2 = tokio::spawn(async move { c2.manejar(&e2).await });
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        bloqueo.rollback().await.expect("liberar lock");
        t1.await.expect("join 1").expect("primera entrega");
        t2.await
            .expect("join 2")
            .expect("segunda entrega idempotente");
        let asientos: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM finance.asientos")
            .fetch_one(db.pool())
            .await
            .expect("asientos");
        assert_eq!(
            asientos, 1,
            "el asiento contable debe registrarse una sola vez"
        );
        let gmv: i32 = sqlx::query_scalar(
            "SELECT monto_cents FROM finance.metricas_mensuales WHERE tipo = 'gmv'",
        )
        .fetch_one(db.pool())
        .await
        .expect("gmv");
        assert_eq!(gmv, 115_000);
    })
    .await
}
