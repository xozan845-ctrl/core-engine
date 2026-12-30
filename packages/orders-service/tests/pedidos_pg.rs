//! Pruebas de integración PostgreSQL del flujo de pedidos, carrito, consumer,
//! contratos, suscripciones y salón. Solo corren si `TEST_DATABASE_URL` está
//! definida; provisionan su propio esquema `orders`.

use async_trait::async_trait;
use orders_service::carrito::Carrito;
use orders_service::checkout::{Checkout, ComandoCrear, LineaEntrada};
use orders_service::clients::{
    Capacidad, ClientesPort, ConfiguracionExterna, ConfiguracionFiscal, ConfiguracionOperativa,
    CreditoEstado, CuponExterno, CuponValidado, ItemStock, OfertaExterna, PrecioLinea,
    PreciosExternos, PromocionLinea, StockUbicacion, TasaImpuestoExterna,
};
use orders_service::config::Config;
use orders_service::consumer::{PedidosConsumer, STOCK_FALLIDO, STOCK_RESERVADO};
use orders_service::contratos::{Contratos, CrearContratoInput, FinalizarContratoInput};
use orders_service::db::Db;
use orders_service::devoluciones::{CrearDevolucionInput, Devoluciones, ItemDevolucionInput};
use orders_service::entregas::EntregasDigitales;
use orders_service::expiracion::ExpiracionOrdenes;
use orders_service::fidelizacion::Fidelizacion;
use orders_service::fulfillments::Fulfillments;
use orders_service::outbox::Outbox;
use orders_service::pagos::{Pagos, ProveedorHttp, ProveedorPagos};
use orders_service::pasarelas::tilopay::Tilopay;
use orders_service::pedidos::Pedidos;
use orders_service::salon::{CrearComandaInput, CrearMesaInput, Salon};
use orders_service::suscripciones::{CrearSuscripcionInput, Suscripciones};
use orders_service::tipos_orden::TiposOrden;
use orders_service::views::OrderViewRepository;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::Mutex;
use uuid::Uuid;

static DB_LOCK: Mutex<()> = Mutex::const_new(());

const EMPRESA: &str = "11111111-1111-1111-1111-111111111111";
const VENDEDOR: &str = "22222222-2222-2222-2222-222222222222";
const COMPRADOR: &str = "33333333-3333-3333-3333-333333333333";
const OFERTA: &str = "44444444-4444-4444-4444-444444444444";
const TIENDA: &str = "55555555-5555-5555-5555-555555555555";

fn url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL").ok()
}

#[derive(Clone)]
struct ClientesFake {
    stock: i64,
    capacidades: Vec<Capacidad>,
    tasa: Option<f64>,
    directo: bool,
    promocion: Option<PromocionLinea>,
    cupon: Option<CuponValidado>,
    fiscal: Option<ConfiguracionFiscal>,
    nota_credito: Option<String>,
    participacion_empresa_porcentaje: Option<i64>,
}

#[async_trait]
impl ClientesPort for ClientesFake {
    async fn capacidades(
        &self,
        _empresas: &[String],
        _negocio_id: Option<&str>,
        _capacidades: &[String],
    ) -> Option<Vec<Capacidad>> {
        Some(self.capacidades.clone())
    }

    async fn configuracion_fiscal(
        &self,
        _empresa_id: &str,
        _negocio_id: Option<&str>,
    ) -> Option<ConfiguracionFiscal> {
        self.fiscal.clone()
    }

    async fn nota_credito(&self, _payload: &Value) -> Option<String> {
        self.nota_credito.clone()
    }

    async fn tipo_cambio(&self, _base: &str, _quote: &str) -> Option<f64> {
        self.tasa
    }

    async fn configuracion(&self, _empresa_id: &str) -> ConfiguracionExterna {
        if self.directo {
            ConfiguracionExterna::Ok(ConfiguracionOperativa {
                requiere_vendedor: false,
                comision: false,
                ..Default::default()
            })
        } else {
            ConfiguracionExterna::SinConfiguracion
        }
    }

    async fn ofertas(&self, ids: &[String]) -> Vec<OfertaExterna> {
        if ids.is_empty() {
            return Vec::new();
        }
        let oferta = OfertaExterna {
            id: OFERTA.to_string(),
            tienda_id: TIENDA.to_string(),
            vendedor_id: if self.directo {
                None
            } else {
                Some(VENDEDOR.to_string())
            },
            empresa_id: EMPRESA.to_string(),
            negocio_id: None,
            participacion_empresa_porcentaje: self.participacion_empresa_porcentaje,
            item_type: "producto".to_string(),
            item_id: "66666666-6666-6666-6666-666666666666".to_string(),
            sku: "SKU-1".to_string(),
            producto_nombre: "Producto".to_string(),
            atributos: None,
            precio_base: "86.00".to_string(),
            precio_venta: "100.00".to_string(),
            stock: Some(self.stock),
            estado: "activa".to_string(),
            moneda: Some("NIO".to_string()),
        };
        if ids.contains(&OFERTA.to_string()) {
            vec![oferta]
        } else {
            Vec::new()
        }
    }

    async fn precios(
        &self,
        _empresa_id: &str,
        _lineas: Vec<Value>,
        _lista_codigo: Option<&str>,
        _segmento_codigo: Option<&str>,
    ) -> PreciosExternos {
        match &self.promocion {
            Some(promocion) => PreciosExternos::Ok(vec![PrecioLinea {
                clave: OFERTA.to_string(),
                origen: "base".to_string(),
                precio_unitario_cents: 10_000,
                precio_total_cents: 10_000,
                promocion: Some(promocion.clone()),
            }]),
            None => PreciosExternos::Ok(Vec::new()),
        }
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
        Some(vec![ItemStock {
            empresa_id: EMPRESA.to_string(),
            sku: "SKU-1".to_string(),
            stock: self.stock,
            track_serial: false,
            seriales_disponibles: 0,
            estado: "activo".to_string(),
        }])
    }

    async fn stock_ubicacion(
        &self,
        _empresa_id: &str,
        _ubicacion_id: &str,
        _skus: &[String],
    ) -> Option<Vec<StockUbicacion>> {
        Some(vec![StockUbicacion {
            sku: "SKU-1".to_string(),
            stock: self.stock,
            seriales_disponibles: 0,
        }])
    }

    async fn cupon_validar(
        &self,
        _empresa_id: &str,
        _codigo: &str,
        _monto_cents: i64,
    ) -> CuponExterno {
        match &self.cupon {
            Some(cupon) => CuponExterno::Ok(cupon.clone()),
            None => CuponExterno::NoDisponible,
        }
    }

    async fn cupon_canjear(
        &self,
        _empresa_id: &str,
        _codigo: &str,
        _order_id: &str,
        _monto_cents: i64,
    ) -> Option<CuponValidado> {
        self.cupon.clone()
    }

    async fn devolver_stock(
        &self,
        _order_id: &str,
        _devolucion_id: &str,
        _items: &[Value],
    ) -> bool {
        true
    }
}

async fn provisionar(url: &str) {
    let pool = sqlx::PgPool::connect(url).await.expect("postgres");
    sqlx::raw_sql(
        r#"
        DROP SCHEMA IF EXISTS orders CASCADE;
        CREATE SCHEMA orders;

        -- Fixture mínimo de partes universales (en producción vive en identity).
        CREATE SCHEMA IF NOT EXISTS identity;
        CREATE TABLE IF NOT EXISTS identity.partes (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          nombre text NOT NULL DEFAULT '',
          eliminado_en timestamptz
        );

        CREATE TABLE orders.eventos (
          event_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          aggregate_id uuid NOT NULL,
          aggregate_type text NOT NULL DEFAULT 'Order',
          tipo text NOT NULL,
          payload jsonb NOT NULL,
          metadata jsonb DEFAULT '{}'::jsonb,
          version int NOT NULL,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE UNIQUE INDEX uq_eventos_version ON orders.eventos (aggregate_id, version);

        CREATE TABLE orders.orden_vista (
          id uuid PRIMARY KEY,
          vendedor_id uuid,
          comprador_id uuid NOT NULL,
          parte_id uuid,
          tienda_id uuid NOT NULL,
          negocio_id uuid,
          estado text NOT NULL,
          total_cents integer NOT NULL DEFAULT 0,
          impuesto_cents integer NOT NULL DEFAULT 0,
          comision_cents integer NOT NULL DEFAULT 0,
          descuento_cupon_cents integer NOT NULL DEFAULT 0,
          cupon_codigo text,
          moneda text NOT NULL DEFAULT 'NIO',
          items_json jsonb NOT NULL DEFAULT '[]'::jsonb,
          direccion_envio jsonb,
          creado_en timestamptz NOT NULL,
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          pagada_en timestamptz,
          enviada_en timestamptz,
          entregada_en timestamptz,
          cancelada_en timestamptz,
          devuelta_en timestamptz,
          tipo_orden text NOT NULL DEFAULT 'compra',
          fulfillment_config jsonb NOT NULL DEFAULT '{}'::jsonb,
          metodo_pago text NOT NULL DEFAULT 'simulado',
          notas text NOT NULL DEFAULT '',
          fecha_venta date
        );

        CREATE TABLE orders.orden_timeline (
          id bigserial PRIMARY KEY,
          order_id uuid NOT NULL,
          tipo text NOT NULL,
          payload jsonb NOT NULL,
          version int NOT NULL,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );

        CREATE TABLE orders.comisiones_vista (
          vendedor_id uuid NOT NULL,
          periodo date NOT NULL,
          ordenes integer NOT NULL DEFAULT 0,
          total_ventas_cents integer NOT NULL DEFAULT 0,
          total_comision_cents integer NOT NULL DEFAULT 0,
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          PRIMARY KEY (vendedor_id, periodo)
        );

        CREATE OR REPLACE FUNCTION orders.fn_test_evento() RETURNS trigger
        LANGUAGE plpgsql AS $$
        DECLARE v_estado text;
        BEGIN
          IF NEW.tipo = 'OrderCreatedEvent' THEN
            INSERT INTO orders.orden_vista
              (id, vendedor_id, comprador_id, parte_id, tienda_id, estado,
               total_cents, impuesto_cents, comision_cents, descuento_cupon_cents, cupon_codigo,
               moneda, items_json, creado_en,
               actualizado_en, tipo_orden, fulfillment_config, metodo_pago, notas, fecha_venta)
            VALUES (
              NEW.aggregate_id,
              (NEW.payload->'items'->0->>'vendedor_id')::uuid,
              (NEW.payload->>'comprador_id')::uuid,
              (NEW.payload->>'cliente_parte_id')::uuid,
              (NEW.payload->'items'->0->>'tienda_id')::uuid,
              'creada',
              (NEW.payload->>'total_cents')::int,
              COALESCE((NEW.payload->>'impuesto_cents')::int, 0),
              COALESCE((NEW.payload->>'comision_cents')::int, 0),
              COALESCE((NEW.payload->>'descuento_cupon_cents')::int, 0),
              NULLIF(NEW.payload->>'cupon_codigo', ''),
              'NIO',
              NEW.payload->'items',
              NEW.creado_en,
              NEW.creado_en,
              COALESCE(NEW.payload->>'tipo_orden', 'compra'),
              COALESCE(NEW.payload->'fulfillment_config', '{}'::jsonb),
              COALESCE(NEW.payload->>'metodo_pago', 'simulado'),
              COALESCE(NEW.payload->>'notas', ''),
              NULLIF(NEW.payload->>'fecha_venta', '')::date
            )
            ON CONFLICT (id) DO NOTHING;
          ELSIF NEW.tipo = 'OrderStatusUpdatedEvent' THEN
            v_estado := NEW.payload->>'estado';
            UPDATE orders.orden_vista SET
              estado = v_estado,
              actualizado_en = NEW.creado_en,
              pagada_en = CASE WHEN v_estado = 'pagada' THEN NEW.creado_en ELSE pagada_en END,
              enviada_en = CASE WHEN v_estado = 'enviada' THEN NEW.creado_en ELSE enviada_en END,
              entregada_en = CASE WHEN v_estado = 'entregada' THEN NEW.creado_en ELSE entregada_en END,
              cancelada_en = CASE WHEN v_estado = 'cancelada' THEN NEW.creado_en ELSE cancelada_en END,
              devuelta_en = CASE WHEN v_estado = 'devuelta' THEN NEW.creado_en ELSE devuelta_en END
            WHERE id = NEW.aggregate_id;
          END IF;
          INSERT INTO orders.orden_timeline (order_id, tipo, payload, version, creado_en)
          VALUES (NEW.aggregate_id, NEW.tipo, NEW.payload, NEW.version, NEW.creado_en);
          RETURN NEW;
        END;
        $$;
        CREATE TRIGGER eventos_proyeccion_trigger
          AFTER INSERT ON orders.eventos
          FOR EACH ROW EXECUTE FUNCTION orders.fn_test_evento();

        CREATE TABLE orders.carritos (
          comprador_id uuid PRIMARY KEY,
          items_json jsonb NOT NULL DEFAULT '[]'::jsonb,
          total_cents integer NOT NULL DEFAULT 0,
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE orders.outbox (
          event_id uuid PRIMARY KEY,
          tipo text NOT NULL,
          payload jsonb NOT NULL,
          estado text NOT NULL DEFAULT 'pendiente',
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          publicado_en timestamptz
        );
        CREATE TABLE orders.idempotencia_http (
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
        CREATE TABLE orders.metodos_pago (
          codigo text PRIMARY KEY,
          nombre text NOT NULL,
          requiere_confirmacion boolean NOT NULL DEFAULT true,
          activo boolean NOT NULL DEFAULT true,
          config jsonb NOT NULL DEFAULT '{}'::jsonb,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        INSERT INTO orders.metodos_pago (codigo, nombre, requiere_confirmacion) VALUES
          ('simulado', 'Simulado', false),
          ('credito', 'Crédito', false),
          ('efectivo', 'Efectivo', true),
          ('transferencia', 'Transferencia', true);

        CREATE TABLE orders.pagos (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          order_id uuid NOT NULL,
          empresa_id uuid,
          metodo_codigo text NOT NULL,
          estado text NOT NULL,
          monto_cents integer NOT NULL,
          moneda text NOT NULL DEFAULT 'NIO',
          referencia text NOT NULL DEFAULT '',
          referencia_proveedor text NOT NULL DEFAULT '',
          proveedor text NOT NULL DEFAULT 'simulado',
          proveedor_liquidacion text NOT NULL DEFAULT '',
          comision_pasarela_cents integer NOT NULL DEFAULT 0,
          impuesto_pasarela_cents integer NOT NULL DEFAULT 0,
          retencion_cents integer NOT NULL DEFAULT 0,
          monto_liquidado_cents integer NOT NULL DEFAULT 0,
          moneda_liquidacion text NOT NULL DEFAULT '',
          detalle_pasarela jsonb NOT NULL DEFAULT '{}'::jsonb,
          monto_reembolsado_cents integer NOT NULL DEFAULT 0,
          motivo_rechazo text NOT NULL DEFAULT '',
          confirmado_por uuid,
          conciliado_en timestamptz,
          confirmado_en timestamptz,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE orders.pagos_eventos (
          id bigserial PRIMARY KEY,
          pago_id uuid NOT NULL,
          tipo text NOT NULL,
          monto_cents integer NOT NULL DEFAULT 0,
          motivo text NOT NULL DEFAULT '',
          actor_id uuid,
          payload jsonb NOT NULL DEFAULT '{}'::jsonb,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE orders.proveedores_pago (
          codigo text PRIMARY KEY,
          nombre text NOT NULL,
          tipo text NOT NULL,
          activo boolean NOT NULL DEFAULT true,
          config jsonb NOT NULL DEFAULT '{}'::jsonb,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        INSERT INTO orders.proveedores_pago (codigo, nombre, tipo, activo, config) VALUES
          ('simulado', 'Simulado', 'simulado', true, '{}'::jsonb),
          ('http', 'HTTP', 'http', false, '{}'::jsonb),
          ('manual', 'Manual', 'manual', true, '{}'::jsonb);
        CREATE TABLE orders.configuracion_pagos (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          negocio_id uuid,
          proveedor_codigo text NOT NULL,
          activo boolean NOT NULL DEFAULT true,
          config jsonb NOT NULL DEFAULT '{}'::jsonb,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE UNIQUE INDEX ux_configuracion_pagos_empresa
          ON orders.configuracion_pagos (empresa_id) WHERE negocio_id IS NULL;
        CREATE UNIQUE INDEX ux_configuracion_pagos_negocio
          ON orders.configuracion_pagos (empresa_id, negocio_id) WHERE negocio_id IS NOT NULL;
        CREATE TABLE orders.devoluciones (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          order_id uuid NOT NULL,
          empresa_id uuid NOT NULL,
          negocio_id uuid,
          motivo text NOT NULL DEFAULT '',
          estado text NOT NULL DEFAULT 'solicitada',
          base_cents integer NOT NULL DEFAULT 0,
          impuesto_cents integer NOT NULL DEFAULT 0,
          total_cents integer NOT NULL DEFAULT 0,
          moneda text NOT NULL DEFAULT 'NIO',
          reembolso_estado text NOT NULL DEFAULT 'pendiente',
          reembolsado_cents integer NOT NULL DEFAULT 0,
          reembolso_error text NOT NULL DEFAULT '',
          nota_credito_id uuid,
          nota_credito_estado text NOT NULL DEFAULT 'pendiente',
          nota_credito_error text NOT NULL DEFAULT '',
          creado_por uuid NOT NULL,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE orders.devolucion_lineas (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          devolucion_id uuid NOT NULL,
          oferta_id uuid NOT NULL,
          sku text NOT NULL,
          cantidad integer NOT NULL,
          precio_unitario_cents integer NOT NULL,
          descuento_cents integer NOT NULL DEFAULT 0,
          base_cents integer NOT NULL DEFAULT 0,
          impuesto_cents integer NOT NULL DEFAULT 0,
          tasa_impuesto_bps integer NOT NULL DEFAULT 0,
          total_cents integer NOT NULL,
          restock boolean NOT NULL DEFAULT true,
          ubicacion_id uuid
        );

        CREATE TABLE orders.eventos_procesados (
          event_id uuid PRIMARY KEY,
          tipo text NOT NULL,
          procesado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE orders.reservas_stock (
          order_id uuid PRIMARY KEY,
          reservado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE orders.entregas_digitales (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          order_id uuid NOT NULL,
          item_id uuid NOT NULL,
          sku text NOT NULL,
          comprador_id uuid NOT NULL,
          cliente_parte_id uuid,
          token uuid NOT NULL DEFAULT gen_random_uuid(),
          recurso_url text NOT NULL,
          estado text NOT NULL DEFAULT 'activo',
          descargas integer NOT NULL DEFAULT 0,
          max_descargas integer,
          primera_descarga_en timestamptz,
          ultima_descarga_en timestamptz,
          expira_en timestamptz,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          UNIQUE (order_id, item_id)
        );

        CREATE TABLE orders.contratos (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          order_id uuid REFERENCES orders.orden_vista(id) ON DELETE SET NULL,
          parte_id uuid,
          item_id uuid,
          tipo text NOT NULL DEFAULT 'otro',
          titulo text NOT NULL,
          descripcion text NOT NULL DEFAULT '',
          estado text NOT NULL DEFAULT 'borrador',
          inicia_en date,
          termina_en date,
          deposito_cents integer NOT NULL DEFAULT 0,
          garantia_cents integer NOT NULL DEFAULT 0,
          retenido_cents integer NOT NULL DEFAULT 0,
          moneda text NOT NULL DEFAULT 'NIO',
          metadata jsonb NOT NULL DEFAULT '{}'::jsonb,
          creado_por uuid NOT NULL,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          finalizado_en timestamptz,
          CONSTRAINT contratos_retenido_check CHECK (retenido_cents <= deposito_cents)
        );
        CREATE UNIQUE INDEX ux_contratos_order ON orders.contratos (order_id) WHERE order_id IS NOT NULL;
        CREATE TABLE orders.contrato_eventos (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          contrato_id uuid NOT NULL REFERENCES orders.contratos(id) ON DELETE CASCADE,
          tipo text NOT NULL,
          monto_cents integer NOT NULL DEFAULT 0,
          motivo text NOT NULL DEFAULT '',
          creado_por uuid NOT NULL,
          creado_en timestamptz NOT NULL DEFAULT NOW()
        );

        CREATE TABLE orders.suscripciones (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          oferta_id uuid NOT NULL,
          item_id uuid,
          cantidad integer NOT NULL DEFAULT 1,
          comprador_id uuid NOT NULL,
          cliente_parte_id uuid,
          tipo_orden text NOT NULL DEFAULT 'compra',
          metodo_pago text NOT NULL DEFAULT 'simulado',
          fulfillment text NOT NULL DEFAULT 'none',
          intervalo text NOT NULL,
          estado text NOT NULL DEFAULT 'activa',
          proxima_ejecucion date NOT NULL,
          ultima_ejecucion date,
          fin_en date,
          metadata jsonb NOT NULL DEFAULT '{}'::jsonb,
          creado_por uuid NOT NULL,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW()
        );
        CREATE TABLE orders.suscripcion_ejecuciones (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          suscripcion_id uuid NOT NULL REFERENCES orders.suscripciones(id) ON DELETE CASCADE,
          order_id uuid,
          estado text NOT NULL,
          error text NOT NULL DEFAULT '',
          ejecutada_en timestamptz NOT NULL DEFAULT NOW()
        );

        CREATE TABLE orders.mesas (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          codigo text NOT NULL,
          nombre text NOT NULL,
          capacidad integer NOT NULL DEFAULT 1,
          zona text NOT NULL DEFAULT '',
          estado text NOT NULL DEFAULT 'libre',
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          UNIQUE (empresa_id, codigo)
        );
        CREATE TABLE orders.comandas (
          id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
          empresa_id uuid NOT NULL,
          order_id uuid REFERENCES orders.orden_vista(id) ON DELETE SET NULL,
          mesa_id uuid REFERENCES orders.mesas(id) ON DELETE SET NULL,
          estacion text NOT NULL,
          estado text NOT NULL DEFAULT 'pendiente',
          notas text NOT NULL DEFAULT '',
          items_json jsonb NOT NULL DEFAULT '[]'::jsonb,
          creado_en timestamptz NOT NULL DEFAULT NOW(),
          actualizado_en timestamptz NOT NULL DEFAULT NOW(),
          listo_en timestamptz,
          entregado_en timestamptz
        );
        "#,
    )
    .execute(&pool)
    .await
    .expect("migracion orders");
    sqlx::raw_sql(include_str!("../../../infra/db/init/80_tipos_orden.sql"))
        .execute(&pool)
        .await
        .expect("tipos de orden");
    sqlx::raw_sql(include_str!("../../../infra/db/init/81_fulfillments.sql"))
        .execute(&pool)
        .await
        .expect("fulfillments");
    sqlx::raw_sql(include_str!("../../../infra/db/init/87_fidelizacion.sql"))
        .execute(&pool)
        .await
        .expect("fidelizacion");
    sqlx::raw_sql(include_str!(
        "../../../infra/db/init/94_fidelizacion_expiracion.sql"
    ))
    .execute(&pool)
    .await
    .expect("expiracion fidelizacion");
    pool.close().await;
}

async fn con_bd() -> Option<Arc<Db>> {
    let url = url()?;
    provisionar(&url).await;
    Some(Arc::new(Db::conectar(&url).await.expect("db")))
}

fn compra(cantidad: i64) -> ComandoCrear {
    ComandoCrear {
        tipo_orden: "compra".to_string(),
        items: Some(vec![LineaEntrada {
            oferta_id: OFERTA.to_string(),
            cantidad,
            fulfillment: Some("none".to_string()),
            fulfillment_config: None,
            ubicacion_id: None,
            impuesto_codigo: None,
        }]),
        ..Default::default()
    }
}

fn infra(db: Arc<Db>, stock: i64) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    infra_con(db, stock, None)
}

fn infra_directo(db: Arc<Db>, stock: i64) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    infra_con_directo(db, stock, None, true, None, None, None)
}

fn infra_promocion(
    db: Arc<Db>,
    stock: i64,
    promocion: PromocionLinea,
) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    infra_con_directo(db, stock, None, false, Some(promocion), None, None)
}

fn infra_cupon(
    db: Arc<Db>,
    stock: i64,
    cupon: CuponValidado,
) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    infra_con_directo(db, stock, None, false, None, Some(cupon), None)
}

fn infra_con(
    db: Arc<Db>,
    stock: i64,
    tasa: Option<f64>,
) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    infra_con_directo(db, stock, tasa, false, None, None, None)
}

fn infra_fiscal(
    db: Arc<Db>,
    stock: i64,
    fiscal: ConfiguracionFiscal,
) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    infra_con_directo(db, stock, None, false, None, None, Some(fiscal))
}

fn infra_con_directo(
    db: Arc<Db>,
    stock: i64,
    tasa: Option<f64>,
    directo: bool,
    promocion: Option<PromocionLinea>,
    cupon: Option<CuponValidado>,
    fiscal: Option<ConfiguracionFiscal>,
) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    infra_con_base(
        db, stock, tasa, directo, promocion, cupon, fiscal, None, None,
    )
}

fn infra_con_proveedor(
    db: Arc<Db>,
    stock: i64,
    proveedor: Arc<dyn ProveedorPagos>,
) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    infra_con_base(
        db,
        stock,
        None,
        false,
        None,
        None,
        None,
        Some(proveedor),
        None,
    )
}

fn infra_con_participacion(
    db: Arc<Db>,
    stock: i64,
    participacion_empresa_porcentaje: Option<i64>,
) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    infra_con_base(
        db,
        stock,
        None,
        false,
        None,
        None,
        None,
        None,
        participacion_empresa_porcentaje,
    )
}

#[allow(clippy::too_many_arguments)]
fn infra_con_base(
    db: Arc<Db>,
    stock: i64,
    tasa: Option<f64>,
    directo: bool,
    promocion: Option<PromocionLinea>,
    cupon: Option<CuponValidado>,
    fiscal: Option<ConfiguracionFiscal>,
    proveedor: Option<Arc<dyn ProveedorPagos>>,
    participacion_empresa_porcentaje: Option<i64>,
) -> (Arc<Checkout>, Arc<Carrito>, Arc<Pedidos>) {
    let clientes: Arc<dyn ClientesPort> = Arc::new(ClientesFake {
        stock,
        tasa,
        directo,
        promocion,
        cupon,
        fiscal,
        nota_credito: Some("99999999-9999-4999-8999-999999999999".to_string()),
        participacion_empresa_porcentaje,
        capacidades: vec![
            Capacidad {
                empresa_id: EMPRESA.to_string(),
                capacidad_codigo: "contratos".to_string(),
                activo: true,
            },
            Capacidad {
                empresa_id: EMPRESA.to_string(),
                capacidad_codigo: "suscripciones".to_string(),
                activo: true,
            },
            Capacidad {
                empresa_id: EMPRESA.to_string(),
                capacidad_codigo: "mesas".to_string(),
                activo: true,
            },
            Capacidad {
                empresa_id: EMPRESA.to_string(),
                capacidad_codigo: "fidelizacion".to_string(),
                activo: true,
            },
        ],
    });
    let carrito = Arc::new(Carrito::nueva(Arc::clone(&db), Arc::clone(&clientes)));
    let vistas = Arc::new(OrderViewRepository);
    let pedidos = Arc::new(Pedidos {
        tasa_comision: 0.12,
    });
    let pagos = match proveedor {
        Some(proveedor) => Pagos::con_proveedor(Arc::clone(&db), proveedor),
        None => Pagos::nueva(Arc::clone(&db)),
    };
    let checkout = Arc::new(Checkout {
        db: Arc::clone(&db),
        clientes: Arc::clone(&clientes),
        carrito: Arc::clone(&carrito),
        vistas,
        pedidos: Arc::clone(&pedidos),
        outbox: Outbox::nueva("orders.outbox"),
        pagos: Arc::new(pagos),
        tipos: Arc::new(TiposOrden::nueva(Arc::clone(&db))),
        fulfillments: Arc::new(Fulfillments::nueva(Arc::clone(&db))),
        tasa_comision: 0.12,
    });
    (checkout, carrito, pedidos)
}

#[tokio::test]
async fn debe_aplicar_el_descuento_manual_global() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(db, 10);
        let mut comando = compra(2);
        comando.descuento_porcentaje = Some(10);
        let orden = checkout
            .ejecutar(&comando, COMPRADOR)
            .await
            .expect("venta con descuento");
        assert_eq!(orden.total_cents, 18_000);
        assert_eq!(orden.items[0].descuento_cents, 2_000);
    })
    .await
}

#[tokio::test]
async fn debe_proyectar_notas_y_fecha_de_venta() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let mut comando = compra(1);
        comando.notas = Some("  Entregar mañana  ".into());
        comando.fecha_venta = Some("2026-12-15".into());
        let orden = checkout.ejecutar(&comando, COMPRADOR).await.expect("orden");
        assert_eq!(orden.notas, "Entregar mañana");
        assert_eq!(orden.fecha_venta.as_deref(), Some("2026-12-15"));

        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.notas, "Entregar mañana");
        assert_eq!(vista.fecha_venta.as_deref(), Some("2026-12-15"));

        let payload: Value = sqlx::query_scalar(
            "SELECT payload FROM orders.outbox WHERE tipo = 'order.created' LIMIT 1",
        )
        .fetch_one(db.pool())
        .await
        .expect("outbox");
        assert_eq!(payload["data"]["notas"], "Entregar mañana");
        assert_eq!(payload["data"]["fecha_venta"], "2026-12-15");
    })
    .await
}

#[tokio::test]
async fn debe_crear_orden_con_evento_y_outbox() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden");
        assert_eq!(orden.estado, "creada");
        assert_eq!(orden.total_cents, 20_000);
        assert_eq!(orden.items.len(), 1);
        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "creada");
        assert_eq!(vista.items.len(), 1);
        let outbox: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM orders.outbox")
            .fetch_one(db.pool())
            .await
            .expect("count");
        assert_eq!(outbox, 1);
        let eventos: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM orders.eventos")
            .fetch_one(db.pool())
            .await
            .expect("eventos");
        assert_eq!(eventos, 1);
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_una_venta_de_vendedor_sobre_ofertas_de_otra_empresa() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(db, 10);
        let mut comando = compra(1);
        comando.empresa_esperada = Some("99999999-9999-4999-8999-999999999999".to_string());
        let error = checkout
            .ejecutar(&comando, VENDEDOR)
            .await
            .expect_err("otra empresa");
        assert_eq!(error.codigo, "ACCESO_DENEGADO");
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_una_venta_de_vendedor_sobre_ofertas_ajenas() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(db, 10);
        let mut comando = compra(1);
        comando.vendedor_esperado = Some("99999999-9999-4999-8999-999999999999".to_string());
        let error = checkout
            .ejecutar(&comando, VENDEDOR)
            .await
            .expect_err("otro vendedor");
        assert_eq!(error.codigo, "ACCESO_DENEGADO");
    })
    .await
}

#[tokio::test]
async fn debe_usar_el_comprador_indicado_en_la_venta_del_vendedor() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(db, 10);
        let mut comando = compra(1);
        comando.comprador_id = Some(COMPRADOR.to_string());
        let orden = checkout.ejecutar(&comando, VENDEDOR).await.expect("venta");
        assert_eq!(orden.comprador_id, COMPRADOR);
        assert_eq!(orden.vendedor_id.as_deref(), Some(VENDEDOR));
    })
    .await
}

#[tokio::test]
async fn debe_calcular_iva_por_linea_con_precios_incluidos() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra_fiscal(
            Arc::clone(&db),
            10,
            ConfiguracionFiscal {
                tasa_iva: 0.15,
                impuesto_activo: true,
                precios_con_impuesto: true,
                moneda: "NIO".into(),
                moneda_iso: "NIO".into(),
                tasas: Vec::new(),
                tasa_default_codigo: "GENERAL".into(),
                retencion_activa: false,
                tasa_retencion: 0.0,
                retencion_codigo: "IR".into(),
            },
        );
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden con iva incluido");
        assert_eq!(orden.total_cents, 20_000);
        assert_eq!(orden.impuesto_cents, 2_609);
        assert_eq!(orden.items[0].impuesto_cents, 2_609);
        assert_eq!(orden.items[0].tasa_impuesto_bps, 1_500);
        assert_eq!(orden.items[0].total_linea_cents, 20_000);

        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.impuesto_cents, 2_609);
        assert_eq!(vista.total_cents, 20_000);
    })
    .await
}

#[tokio::test]
async fn debe_calcular_iva_por_linea_con_precios_sin_impuesto() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra_fiscal(
            Arc::clone(&db),
            10,
            ConfiguracionFiscal {
                tasa_iva: 0.15,
                impuesto_activo: true,
                precios_con_impuesto: false,
                moneda: "NIO".into(),
                moneda_iso: "NIO".into(),
                tasas: Vec::new(),
                tasa_default_codigo: "GENERAL".into(),
                retencion_activa: false,
                tasa_retencion: 0.0,
                retencion_codigo: "IR".into(),
            },
        );
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden con iva sumado");
        assert_eq!(orden.total_cents, 23_000);
        assert_eq!(orden.impuesto_cents, 3_000);
        assert_eq!(orden.items[0].impuesto_cents, 3_000);
        assert_eq!(orden.items[0].total_linea_cents, 23_000);
    })
    .await
}

#[tokio::test]
async fn debe_aplicar_exencion_y_fallar_con_tasa_desconocida_por_linea() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let fiscal = ConfiguracionFiscal {
            tasa_iva: 0.15,
            impuesto_activo: true,
            precios_con_impuesto: false,
            moneda: "NIO".into(),
            moneda_iso: "NIO".into(),
            tasas: vec![
                TasaImpuestoExterna {
                    codigo: "GENERAL".into(),
                    nombre: "General".into(),
                    tasa: 0.15,
                    exenta: false,
                },
                TasaImpuestoExterna {
                    codigo: "EXENTA".into(),
                    nombre: "Exento".into(),
                    tasa: 0.0,
                    exenta: true,
                },
            ],
            tasa_default_codigo: "GENERAL".into(),
            retencion_activa: false,
            tasa_retencion: 0.0,
            retencion_codigo: "IR".into(),
        };
        let (checkout, _, _) = infra_fiscal(Arc::clone(&db), 10, fiscal);
        let exenta = checkout
            .ejecutar(
                &ComandoCrear {
                    items: Some(vec![LineaEntrada {
                        oferta_id: OFERTA.to_string(),
                        cantidad: 2,
                        fulfillment: Some("none".to_string()),
                        fulfillment_config: None,
                        ubicacion_id: None,
                        impuesto_codigo: Some("EXENTA".into()),
                    }]),
                    ..compra(2)
                },
                COMPRADOR,
            )
            .await
            .expect("orden exenta");
        assert_eq!(exenta.impuesto_cents, 0);
        assert_eq!(exenta.items[0].tasa_impuesto_bps, 0);
        assert_eq!(exenta.items[0].impuesto_codigo.as_deref(), Some("EXENTA"));
        assert_eq!(exenta.items[0].total_linea_cents, 20_000);

        let error = checkout
            .ejecutar(
                &ComandoCrear {
                    items: Some(vec![LineaEntrada {
                        oferta_id: OFERTA.to_string(),
                        cantidad: 1,
                        fulfillment: Some("none".to_string()),
                        fulfillment_config: None,
                        ubicacion_id: None,
                        impuesto_codigo: Some("NO_EXISTE".into()),
                    }]),
                    ..compra(1)
                },
                COMPRADOR,
            )
            .await
            .expect_err("tasa desconocida");
        assert_eq!(error.codigo, "IMPUESTO_NO_DISPONIBLE");
    })
    .await
}

#[tokio::test]
async fn debe_expirar_ordenes_impagas_y_emitir_liberacion_de_stock() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let mut comando = compra(2);
        comando.metodo_pago = Some("efectivo".into());
        let orden = checkout
            .ejecutar(&comando, COMPRADOR)
            .await
            .expect("orden impaga");
        assert_eq!(orden.estado, "creada");

        // Simula que la orden lleva más tiempo que el TTL en la proyección.
        sqlx::query(
            "UPDATE orders.orden_vista
                SET creado_en = NOW() - INTERVAL '2 hours'
              WHERE id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .execute(db.pool())
        .await
        .expect("antiguedad");

        let expiracion = ExpiracionOrdenes::nueva(Arc::clone(&db), Arc::clone(&checkout), 30);
        assert_eq!(expiracion.expirar().await.expect("expirar"), 1);

        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "cancelada");

        let tipos: Vec<String> = sqlx::query_scalar(
            "SELECT tipo FROM orders.outbox
              WHERE payload->'data'->>'order_id' = $1
              ORDER BY creado_en",
        )
        .bind(&orden.id)
        .fetch_all(db.pool())
        .await
        .expect("outbox");
        assert!(tipos.contains(&"order.cancelled".to_string()));
        // Una orden impaga no debe generar un asiento de devolución.
        assert!(!tipos.contains(&"devolucion.solicitada".to_string()));
        let estado_pago: String =
            sqlx::query_scalar("SELECT estado FROM orders.pagos WHERE order_id = $1::uuid")
                .bind(&orden.id)
                .fetch_one(db.pool())
                .await
                .expect("pago");
        assert_eq!(estado_pago, "rechazado");

        // El segundo barrido no vuelve a cancelar ni a emitir eventos.
        assert_eq!(expiracion.expirar().await.expect("segundo barrido"), 0);
        let liberaciones: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM orders.outbox
              WHERE tipo = 'order.cancelled'
                AND payload->'data'->>'order_id' = $1",
        )
        .bind(&orden.id)
        .fetch_one(db.pool())
        .await
        .expect("liberaciones");
        assert_eq!(liberaciones, 1);
    })
    .await
}

#[tokio::test]
async fn no_debe_expirar_una_orden_con_pago_confirmado() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden pagada");
        assert_eq!(orden.estado, "creada");
        sqlx::query(
            "UPDATE orders.orden_vista
                SET creado_en = NOW() - INTERVAL '2 hours'
              WHERE id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .execute(db.pool())
        .await
        .expect("antiguedad");

        let expiracion = ExpiracionOrdenes::nueva(Arc::clone(&db), Arc::clone(&checkout), 30);
        assert_eq!(expiracion.expirar().await.expect("expirar"), 0);
        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "creada");
    })
    .await
}

#[tokio::test]
async fn una_expiracion_con_candidato_obsoleto_no_cancela_orden_pagada() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra_con_metodo(1, "efectivo"), COMPRADOR)
            .await
            .expect("orden pendiente");
        sqlx::query(
            "UPDATE orders.orden_vista
                SET creado_en = NOW() - INTERVAL '2 hours'
              WHERE id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .execute(db.pool())
        .await
        .expect("antiguedad");

        // Congela la vista del poller: la fila sí era candidata antes del pago.
        let candidato: Option<Uuid> = sqlx::query_scalar(
            "SELECT v.id FROM orders.orden_vista v
              WHERE v.id = $1::uuid AND v.estado = 'creada'
                AND v.creado_en < NOW() - INTERVAL '30 minutes'
                AND NOT EXISTS (
                      SELECT 1 FROM orders.pagos p WHERE p.order_id = v.id
                        AND p.estado IN ('confirmado', 'reembolsado_parcial', 'reembolsado')
                )",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_optional(db.pool())
        .await
        .expect("candidato");
        assert!(candidato.is_some());

        checkout
            .transicionar(
                &orden.id,
                "pagada",
                Some("pago_confirmado"),
                Some("sistema"),
                Some((
                    orders_service::checkout::PAYMENT_PROCESADO,
                    json!({"order_id": orden.id, "monto_cents": orden.total_cents}),
                )),
            )
            .await
            .expect("el pago gana la carrera");

        // Simula que el poller conserva el ID ya seleccionado. La transición vuelve
        // a leer bajo el lock y no ejecuta la cancelación obsoleta.
        let error = checkout
            .transicionar(
                &orden.id,
                "cancelada",
                Some("expirada_por_ttl"),
                Some("sistema"),
                None,
            )
            .await
            .expect_err("la expiración obsoleta debe rechazarse");
        assert_eq!(error.codigo, "TRANSICION_INVALIDA");

        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("orden");
        assert_eq!(vista.estado, "pagada");
    })
    .await
}

#[tokio::test]
async fn una_expiracion_que_selecciono_antes_no_cancela_si_el_pago_gana_la_carrera() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra_con_metodo(1, "efectivo"), COMPRADOR)
            .await
            .expect("orden pendiente");
        sqlx::query(
            "UPDATE orders.orden_vista
                SET creado_en = NOW() - INTERVAL '2 hours'
              WHERE id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .execute(db.pool())
        .await
        .expect("antiguedad");

        // Simula el candidato que el poller leyó antes de que terminara el pago.
        let candidato: Option<Uuid> = sqlx::query_scalar(
            "SELECT v.id FROM orders.orden_vista v
              WHERE v.id = $1::uuid AND v.estado = 'creada'
                AND v.creado_en < NOW() - INTERVAL '30 minutes'
                AND NOT EXISTS (
                      SELECT 1 FROM orders.pagos p WHERE p.order_id = v.id
                        AND p.estado IN ('confirmado', 'reembolsado_parcial', 'reembolsado')
                )",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_optional(db.pool())
        .await
        .expect("seleccionar candidato");
        assert!(candidato.is_some(), "la orden era candidata antes del pago");

        checkout
            .transicionar(
                &orden.id,
                "pagada",
                Some("pago_confirmado"),
                Some("sistema"),
                Some((
                    orders_service::checkout::PAYMENT_PROCESADO,
                    json!({"order_id": orden.id, "monto_cents": orden.total_cents}),
                )),
            )
            .await
            .expect("el pago gana la carrera");

        // El poller conserva un ID leído antes del pago; el cambio de estado vuelve
        // a validar la historia bajo el lock y rechaza la expiración obsoleta.
        let error = checkout
            .transicionar(
                &orden.id,
                "cancelada",
                Some("expirada_por_ttl"),
                Some("sistema"),
                None,
            )
            .await
            .expect_err("no cancelar orden ya pagada");
        assert_eq!(error.codigo, "TRANSICION_INVALIDA");

        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "pagada");
        let expiracion = ExpiracionOrdenes::nueva(Arc::clone(&db), Arc::clone(&checkout), 30);
        assert_eq!(expiracion.expirar().await.expect("siguiente barrido"), 0);
    })
    .await
}

#[tokio::test]
async fn debe_emitir_devolucion_al_cancelar_una_orden_pagada() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden");
        checkout
            .transicionar(
                &orden.id,
                "pagada",
                Some("pago_confirmado"),
                Some(COMPRADOR),
                None,
            )
            .await
            .expect("pagar");
        checkout
            .transicionar(
                &orden.id,
                "cancelada",
                Some("cancelacion_manual"),
                Some(COMPRADOR),
                None,
            )
            .await
            .expect("cancelar");

        let tipos: Vec<String> = sqlx::query_scalar(
            "SELECT tipo FROM orders.outbox
              WHERE payload->'data'->>'order_id' = $1
              ORDER BY creado_en",
        )
        .bind(&orden.id)
        .fetch_all(db.pool())
        .await
        .expect("outbox");
        assert!(tipos.contains(&"order.cancelled".to_string()));
        assert!(tipos.contains(&"devolucion.solicitada".to_string()));
    })
    .await
}

#[tokio::test]
async fn debe_emitir_devolucion_al_transicionar_una_orden_a_devuelta() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden");
        for estado in [
            "pagada",
            "en_preparacion",
            "enviada",
            "entregada",
            "devuelta",
        ] {
            checkout
                .transicionar(
                    &orden.id,
                    estado,
                    Some("flujo_prueba"),
                    Some(COMPRADOR),
                    None,
                )
                .await
                .expect(estado);
        }

        let devoluciones: Vec<serde_json::Value> = sqlx::query_scalar(
            "SELECT payload
               FROM orders.outbox
              WHERE tipo = 'devolucion.solicitada'
                AND payload->'data'->>'order_id' = $1",
        )
        .bind(&orden.id)
        .fetch_all(db.pool())
        .await
        .expect("outbox devolucion");
        assert_eq!(devoluciones.len(), 1);
        assert_eq!(devoluciones[0]["data"]["motivo"], "flujo_prueba");
        assert!(devoluciones[0]["data"]["items"].is_array());
    })
    .await
}

#[tokio::test]
async fn debe_crear_una_orden_de_venta_directa_sin_vendedor_ni_comision() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra_directo(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden directa");
        assert!(orden.vendedor_id.is_none());
        assert_eq!(orden.comision_cents, 0);
        assert!(!orden.items[0].comision);

        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert!(vista.vendedor_id.is_none());
        assert_eq!(vista.comision_cents, 0);
    })
    .await
}

#[tokio::test]
async fn debe_confirmar_pago_inmediato_de_venta_directa_al_reservar_stock() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra_directo(Arc::clone(&db), 10);
        let mut comando = compra_con_metodo(1, "efectivo");
        comando.pago_inmediato = true;
        let orden = checkout
            .ejecutar(&comando, COMPRADOR)
            .await
            .expect("venta directa con cobro inmediato");
        let estado_pago: String = sqlx::query_scalar(
            "SELECT estado FROM orders.pagos WHERE order_id = $1::uuid ORDER BY creado_en DESC LIMIT 1",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("pago");
        assert_eq!(estado_pago, "confirmado");

        let consumer = PedidosConsumer::nuevo(Arc::clone(&db), Arc::clone(&checkout));
        consumer
            .manejar(json!({
                "event_id": Uuid::new_v4().to_string(),
                "tipo": STOCK_RESERVADO,
                "data": {"order_id": orden.id}
            }))
            .await
            .expect("consumir reserva");
        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "pagada");
        let pagos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM orders.outbox WHERE tipo = 'payment.procesado'",
        )
        .fetch_one(db.pool())
        .await
        .expect("pagos");
        assert_eq!(pagos, 1);
    })
    .await;
}

#[tokio::test]
async fn debe_resumir_el_inicio_de_empresa_por_http() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden");
        let router = router_completo(Arc::clone(&db), 10).await;
        let mut request = Request::get("/api/v2/orders/empresa/resumen?formato=inicio");
        for (clave, valor) in headers_empresario() {
            request = request.header(clave, valor);
        }
        let response = router
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let valor = json_de(response).await;
        assert_eq!(valor["data"]["totales"]["pedidos"], 1);
        assert_eq!(valor["data"]["totales"]["clientes_unicos"], 1);
        assert_eq!(
            valor["data"]["por_estado"].as_array().map(Vec::len),
            Some(1)
        );
        assert_eq!(
            valor["data"]["serie_diaria"].as_array().map(Vec::len),
            Some(1)
        );
        assert_eq!(
            valor["data"]["totales"]["ventas_creadas_cents"],
            orden.total_cents
        );
    })
    .await;
}

#[tokio::test]
async fn debe_aplicar_la_promocion_al_total_de_la_orden() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra_promocion(
            Arc::clone(&db),
            10,
            PromocionLinea {
                id: "promo-1".into(),
                nombre: "25%".into(),
                tipo: "descuento_porcentaje".into(),
                cantidad_requerida: None,
                cantidad_gratis: None,
                descuento_porcentaje: Some(25),
            },
        );
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden con promocion");
        assert_eq!(orden.items[0].descuento_cents, 5_000);
        assert_eq!(orden.items[0].promocion_id.as_deref(), Some("promo-1"));
        assert_eq!(orden.total_cents, 15_000);

        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.total_cents, 15_000);
        assert_eq!(vista.items[0].descuento_cents, 5_000);
    })
    .await
}

#[tokio::test]
async fn debe_reembolsar_conciliar_y_contracargar_un_pago() {
    __core_engine_en_contexto(async {

        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let pagos = Pagos::nueva(Arc::clone(&db));
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden");
        let (pago_id, proveedor, referencia, estado): (Uuid, String, String, String) = sqlx::query_as(
            "SELECT id, proveedor, referencia, estado FROM orders.pagos WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("pago");
        assert_eq!(estado, "confirmado");
        assert_eq!(proveedor, "simulado");
        assert!(!referencia.is_empty());

        let parcial = pagos
            .reembolsar(&pago_id.to_string(), 5_000, "prueba", COMPRADOR)
            .await
            .expect("reembolso parcial");
        assert_eq!(parcial.estado, "reembolsado_parcial");
        assert_eq!(parcial.monto_reembolsado_cents, 5_000);

        let total = pagos
            .reembolsar(&pago_id.to_string(), 15_000, "resto", COMPRADOR)
            .await
            .expect("reembolso total");
        assert_eq!(total.estado, "reembolsado");
        assert_eq!(total.monto_reembolsado_cents, 20_000);

        let conciliado = pagos
            .conciliar(&pago_id.to_string(), COMPRADOR)
            .await
            .expect("conciliar");
        assert!(conciliado.conciliado_en.is_some());

        let eventos: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM orders.pagos_eventos WHERE pago_id = $1")
                .bind(pago_id)
                .fetch_one(db.pool())
                .await
                .expect("eventos");
        assert_eq!(eventos, 3);

        })
        .await
}

#[tokio::test]
async fn debe_dejar_pendiente_un_cargo_de_pasarela_real() {
    __core_engine_en_contexto(async {
        use axum::extract::Json as AxumJson;
        use axum::routing::post;
        use axum::Router;

        async fn cargos(AxumJson(cuerpo): AxumJson<Value>) -> AxumJson<Value> {
            let id = cuerpo["orden_id"].as_str().unwrap_or("sin-orden");
            AxumJson(json!({ "referencia": format!("ext-{id}") }))
        }

        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let app = Router::new().route("/cargos", post(cargos));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("puerto mock");
        let base = format!("http://{}", listener.local_addr().expect("direccion mock"));
        let servidor = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("servidor mock");
        });

        sqlx::query(
            "INSERT INTO orders.metodos_pago
               (codigo, nombre, requiere_confirmacion, activo, config)
             VALUES ('tarjeta', 'Tarjeta', false, true, '{\"cargo_externo\":true}'::jsonb)",
        )
        .execute(db.pool())
        .await
        .expect("metodo tarjeta");

        let (checkout, _, _) = infra_con_proveedor(
            Arc::clone(&db),
            10,
            Arc::new(ProveedorHttp::nuevo(base, None)),
        );
        let orden = checkout
            .ejecutar(&compra_con_metodo(1, "tarjeta"), COMPRADOR)
            .await
            .expect("orden");
        assert_eq!(orden.estado, "creada");
        assert!(orden.pago_url.is_none());

        let (estado, proveedor, referencia): (String, String, String) = sqlx::query_as(
            "SELECT estado, proveedor, referencia FROM orders.pagos
              WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("pago");
        assert_eq!(estado, "pendiente");
        assert_eq!(proveedor, "http");
        assert!(!referencia.is_empty());

        // Sin pasarela real en la plataforma no se puede cobrar con tarjeta.
        let (checkout_simulado, _, _) = infra(Arc::clone(&db), 10);
        let error = checkout_simulado
            .ejecutar(&compra_con_metodo(1, "tarjeta"), COMPRADOR)
            .await
            .expect_err("no debe cobrar sin pasarela");
        assert_eq!(error.codigo, "PAGO_SIMULADO_NO_PERMITIDO");

        servidor.abort();
    })
    .await
}

#[tokio::test]
async fn debe_conciliar_un_pago_de_tilopay_aprobado() {
    __core_engine_en_contexto(async {
        use axum::extract::Json as AxumJson;
        use axum::routing::post;
        use axum::Router;
        use orders_service::conciliacion::ConciliacionPagos;
        use orders_service::pagos_flujo::FlujoPagos;

        async fn login() -> AxumJson<Value> {
            AxumJson(json!({ "access_token": "tok", "expires_in": 3600 }))
        }
        async fn link() -> AxumJson<Value> {
            AxumJson(json!({ "type": "200", "url": "https://pago.example/1" }))
        }
        async fn consult() -> AxumJson<Value> {
            AxumJson(json!({
                "type": "200",
                "response": [{
                    "code": "1",
                    "comision": 3.5,
                    "impuesto": 0.5,
                    "retencion": 0.1,
                    "monto_liquidado": 96.0,
                    "moneda_liquidacion": "USD"
                }]
            }))
        }

        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let app = Router::new()
            .route("/api/v1/login", post(login))
            .route("/api/v1/createLinkPayment", post(link))
            .route("/api/v1/consult", post(consult));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("puerto mock");
        let base = format!("http://{}", listener.local_addr().expect("direccion mock"));
        let servidor = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("servidor mock");
        });

        std::env::set_var("TILOPAY_TEST_RECON_USER", "usuario");
        std::env::set_var("TILOPAY_TEST_RECON_PASSWORD", "secreto");
        std::env::set_var("TILOPAY_TEST_RECON_KEY", "llave");
        let configuracion = json!({
            "base_url": base,
            "apiuser_env": "TILOPAY_TEST_RECON_USER",
            "password_env": "TILOPAY_TEST_RECON_PASSWORD",
            "key_env": "TILOPAY_TEST_RECON_KEY",
        });
        sqlx::query(
            "INSERT INTO orders.metodos_pago
               (codigo, nombre, requiere_confirmacion, activo, config)
             VALUES ('tarjeta', 'Tarjeta', false, true, '{\"cargo_externo\":true}'::jsonb)",
        )
        .execute(db.pool())
        .await
        .expect("metodo tarjeta");

        let proveedor = Arc::new(Tilopay::nuevo(&configuracion).expect("proveedor tilopay"));
        let (checkout, _, _) = infra_con_proveedor(Arc::clone(&db), 10, proveedor.clone());
        let orden = checkout
            .ejecutar(&compra_con_metodo(1, "tarjeta"), COMPRADOR)
            .await
            .expect("orden");
        assert_eq!(orden.estado, "creada");
        assert!(orden.pago_url.is_some());
        // Simula `stock.reservado` de inventory antes de la confirmación de la
        // pasarela (la orden sigue `creada` hasta que el pago se aprueba).
        sqlx::query(
            "INSERT INTO orders.reservas_stock (order_id)
             VALUES ($1::uuid) ON CONFLICT (order_id) DO NOTHING",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .execute(db.pool())
        .await
        .expect("marcador reserva stock");

        let pagos_conciliacion = Arc::new(Pagos::con_proveedor(Arc::clone(&db), proveedor));
        let conciliacion = ConciliacionPagos::nueva(
            Arc::clone(&pagos_conciliacion),
            Arc::new(FlujoPagos::nuevo(Arc::clone(&checkout))),
            0,
            200,
        );
        let resumen = conciliacion.ejecutar().await.expect("conciliacion");
        assert_eq!(resumen.confirmados, 1);

        let estado: String =
            sqlx::query_scalar("SELECT estado FROM orders.pagos WHERE order_id = $1::uuid")
                .bind(Uuid::parse_str(&orden.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("pago");
        assert_eq!(estado, "confirmado");
        let liquidacion: (i32, i32, i32, i32, String, String) = sqlx::query_as(
            "SELECT comision_pasarela_cents, impuesto_pasarela_cents, retencion_cents,
                    monto_liquidado_cents, moneda_liquidacion, proveedor_liquidacion
               FROM orders.pagos WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("liquidacion");
        assert_eq!(liquidacion.0, 350);
        assert_eq!(liquidacion.1, 50);
        assert_eq!(liquidacion.2, 10);
        assert_eq!(liquidacion.3, 9_600);
        assert_eq!(liquidacion.4, "USD");
        assert_eq!(liquidacion.5, "tilopay");
        let orden_estado: String =
            sqlx::query_scalar("SELECT estado FROM orders.orden_vista WHERE id = $1::uuid")
                .bind(Uuid::parse_str(&orden.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("orden vista");
        assert_eq!(orden_estado, "pagada");

        // Carrera de expiración: la orden se cancela antes de que llegue el pago.
        let orden_tardia = checkout
            .ejecutar(&compra_con_metodo(1, "tarjeta"), COMPRADOR)
            .await
            .expect("orden tardia");
        checkout
            .transicionar(
                &orden_tardia.id,
                "cancelada",
                Some("expirada_por_ttl"),
                Some("sistema"),
                None,
            )
            .await
            .expect("cancelar orden");
        let resumen_tardio = conciliacion.ejecutar().await.expect("conciliacion tardia");
        assert_eq!(
            (
                resumen_tardio.revisados,
                resumen_tardio.confirmados,
                resumen_tardio.rechazados,
                resumen_tardio.errores
            ),
            (1, 1, 0, 0),
            "resumen tardio"
        );

        let estado_tardio: String =
            sqlx::query_scalar("SELECT estado FROM orders.pagos WHERE order_id = $1::uuid")
                .bind(Uuid::parse_str(&orden_tardia.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("pago tardio");
        assert_eq!(estado_tardio, "confirmado");
        let orden_tardia_estado: String =
            sqlx::query_scalar("SELECT estado FROM orders.orden_vista WHERE id = $1::uuid")
                .bind(Uuid::parse_str(&orden_tardia.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("orden tardia vista");
        assert_eq!(orden_tardia_estado, "cancelada");
        let incidentes: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)
               FROM orders.pagos_eventos e
               JOIN orders.pagos p ON p.id = e.pago_id
              WHERE p.order_id = $1::uuid AND e.tipo = 'pago.tardio'",
        )
        .bind(Uuid::parse_str(&orden_tardia.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("incidencias");
        assert_eq!(incidentes, 1);

        servidor.abort();
    })
    .await
}

#[tokio::test]
async fn debe_registrar_un_contracargo_sin_mover_la_orden() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let pagos = Pagos::nueva(Arc::clone(&db));
        let orden = checkout
            .ejecutar(&compra(1), COMPRADOR)
            .await
            .expect("orden");
        let pago_id: Uuid =
            sqlx::query_scalar("SELECT id FROM orders.pagos WHERE order_id = $1::uuid")
                .bind(Uuid::parse_str(&orden.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("pago");
        let pago = pagos
            .contracargar(&pago_id.to_string(), 10_000, "fraude", COMPRADOR)
            .await
            .expect("contracargo");
        assert_eq!(pago.estado, "contracargo");
        assert_eq!(pago.monto_reembolsado_cents, 10_000);
        let estado_orden: String =
            sqlx::query_scalar("SELECT estado FROM orders.orden_vista WHERE id = $1::uuid")
                .bind(Uuid::parse_str(&orden.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("orden");
        assert_eq!(estado_orden, "creada");
    })
    .await
}

fn compra_con_metodo(cantidad: i64, metodo: &str) -> ComandoCrear {
    ComandoCrear {
        metodo_pago: Some(metodo.to_string()),
        ..compra(cantidad)
    }
}

fn compra_en_ubicacion(cantidad: i64, ubicacion_id: &str) -> ComandoCrear {
    let mut comando = compra(cantidad);
    if let Some(items) = comando.items.as_mut() {
        if let Some(item) = items.first_mut() {
            item.ubicacion_id = Some(ubicacion_id.to_string());
        }
    }
    comando
}

fn compra_con_cupon(cantidad: i64, codigo: &str) -> ComandoCrear {
    ComandoCrear {
        cupon_codigo: Some(codigo.to_string()),
        ..compra(cantidad)
    }
}

#[tokio::test]
async fn debe_aplicar_un_cupon_al_total_y_a_la_vista() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra_cupon(
            Arc::clone(&db),
            10,
            CuponValidado {
                cupon_id: "cupon-1".into(),
                codigo: "VERANO-25".into(),
                descuento_cents: 5_000,
            },
        );
        let orden = checkout
            .ejecutar(&compra_con_cupon(2, "VERANO-25"), COMPRADOR)
            .await
            .expect("orden con cupon");
        assert_eq!(orden.descuento_cupon_cents, 5_000);
        assert_eq!(orden.cupon_codigo.as_deref(), Some("VERANO-25"));
        assert_eq!(orden.total_cents, 15_000);

        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.total_cents, 15_000);
        assert_eq!(vista.descuento_cupon_cents, 5_000);
        assert_eq!(vista.cupon_codigo.as_deref(), Some("VERANO-25"));
    })
    .await
}

#[tokio::test]
async fn debe_conservar_la_ubicacion_elegida_en_la_linea_de_la_orden() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let ubicacion = Uuid::new_v4().to_string();
        let orden = checkout
            .ejecutar(&compra_en_ubicacion(1, &ubicacion), COMPRADOR)
            .await
            .expect("orden con ubicacion");
        assert_eq!(
            orden.items[0].ubicacion_id.as_deref(),
            Some(ubicacion.as_str())
        );

        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(
            vista.items[0].ubicacion_id.as_deref(),
            Some(ubicacion.as_str())
        );
    })
    .await
}

#[tokio::test]
async fn debe_dejar_pendiente_el_pago_manual_hasta_confirmacion() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra_con_metodo(1, "efectivo"), COMPRADOR)
            .await
            .expect("orden");
        assert_eq!(orden.estado, "creada");
        assert_eq!(orden.metodo_pago, "efectivo");
        let (estado, metodo): (String, String) = sqlx::query_as(
            "SELECT estado, metodo_codigo FROM orders.pagos WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("pago");
        assert_eq!(estado, "pendiente");
        assert_eq!(metodo, "efectivo");

        let consumer = PedidosConsumer::nuevo(Arc::clone(&db), Arc::clone(&checkout));
        consumer
            .manejar(json!({
                "event_id": Uuid::new_v4().to_string(),
                "tipo": STOCK_RESERVADO,
                "data": {"order_id": orden.id}
            }))
            .await
            .expect("consumir");
        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "creada");
        let reservas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM orders.reservas_stock WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("reserva");
        assert_eq!(reservas, 1);
    })
    .await
}

#[tokio::test]
async fn no_debe_confirmar_pago_sin_reserva_de_stock() {
    __core_engine_en_contexto(async {
        use orders_service::pagos_flujo::FlujoPagos;

        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra_con_metodo(1, "efectivo"), COMPRADOR)
            .await
            .expect("orden");
        let pagos = Arc::new(Pagos::nueva(Arc::clone(&db)));
        let pago_id: Uuid =
            sqlx::query_scalar("SELECT id FROM orders.pagos WHERE order_id = $1::uuid")
                .bind(Uuid::parse_str(&orden.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("pago id");
        let pago = pagos
            .obtener(&pago_id.to_string())
            .await
            .expect("obtener pago")
            .expect("pago");
        let flujo = FlujoPagos::nuevo(Arc::clone(&checkout));

        let error = pagos
            .confirmar(&pago_id.to_string(), COMPRADOR)
            .await
            .expect_err("confirmar pago sin stock");
        assert_eq!(error.codigo, "STOCK_NO_RESERVADO");
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);
        let estado_pago: String =
            sqlx::query_scalar("SELECT estado FROM orders.pagos WHERE id = $1::uuid")
                .bind(pago_id)
                .fetch_one(db.pool())
                .await
                .expect("estado pago");
        assert_eq!(estado_pago, "pendiente");
        let error_flujo = flujo
            .confirmar(&pago, COMPRADOR)
            .await
            .expect_err("avanzar orden sin stock");
        assert_eq!(error_flujo.codigo, "STOCK_NO_RESERVADO");
        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "creada");

        let consumer = PedidosConsumer::nuevo(Arc::clone(&db), Arc::clone(&checkout));
        consumer
            .manejar(json!({
                "event_id": Uuid::new_v4().to_string(),
                "tipo": STOCK_RESERVADO,
                "data": {"order_id": orden.id}
            }))
            .await
            .expect("stock reservado");
        pagos
            .confirmar(&pago_id.to_string(), COMPRADOR)
            .await
            .expect("confirmar pago con reserva");
        flujo
            .confirmar(&pago, COMPRADOR)
            .await
            .expect("avanzar orden con reserva");
        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "pagada");
    })
    .await
}

#[tokio::test]
async fn debe_resolver_concurrencia_entre_confirmacion_y_reserva_de_stock() {
    __core_engine_en_contexto(async {
        use orders_service::pagos_flujo::FlujoPagos;

        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra_con_metodo(1, "efectivo"), COMPRADOR)
            .await
            .expect("orden");
        let pagos = Arc::new(Pagos::nueva(Arc::clone(&db)));
        let pago_id: Uuid =
            sqlx::query_scalar("SELECT id FROM orders.pagos WHERE order_id = $1::uuid")
                .bind(Uuid::parse_str(&orden.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("pago id");
        let pago = pagos
            .obtener(&pago_id.to_string())
            .await
            .expect("obtener pago")
            .expect("pago");
        let consumer = PedidosConsumer::nuevo(Arc::clone(&db), Arc::clone(&checkout));
        let flujo = FlujoPagos::nuevo(Arc::clone(&checkout));
        let evento = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": STOCK_RESERVADO,
            "data": {"order_id": orden.id}
        });

        let (consumo, confirmacion) =
            tokio::join!(consumer.manejar(evento), flujo.confirmar(&pago, COMPRADOR),);
        consumo.expect("consumidor de stock");
        if let Err(error) = confirmacion {
            assert_eq!(error.codigo, "STOCK_NO_RESERVADO");
            flujo
                .confirmar(&pago, COMPRADOR)
                .await
                .expect("reintento de confirmacion tras reserva");
        }
        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "pagada");
        let reservas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM orders.reservas_stock WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("reserva");
        assert_eq!(reservas, 1);
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_un_metodo_de_pago_desconocido() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let error = checkout
            .ejecutar(&compra_con_metodo(1, "no_existe"), COMPRADOR)
            .await
            .expect_err("metodo invalido");
        assert_eq!(error.codigo, "METODO_PAGO_INVALIDO");
    })
    .await
}

#[tokio::test]
async fn debe_procesar_stock_reservado_y_ser_idempotente() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(1), COMPRADOR)
            .await
            .expect("orden");
        let consumer = PedidosConsumer::nuevo(Arc::clone(&db), Arc::clone(&checkout));
        let evento = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": STOCK_RESERVADO,
            "data": {"order_id": orden.id}
        });
        consumer.manejar(evento.clone()).await.expect("consumir");
        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "pagada");
        let pagos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM orders.outbox WHERE tipo = 'payment.procesado'",
        )
        .fetch_one(db.pool())
        .await
        .expect("pagos");
        assert_eq!(pagos, 1);
        consumer.manejar(evento).await.expect("reintento");
        let pagos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM orders.outbox WHERE tipo = 'payment.procesado'",
        )
        .fetch_one(db.pool())
        .await
        .expect("pagos");
        assert_eq!(pagos, 1);
    })
    .await
}

#[tokio::test]
async fn debe_cancelar_la_orden_cuando_falla_el_stock() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(1), COMPRADOR)
            .await
            .expect("orden");
        let consumer = PedidosConsumer::nuevo(Arc::clone(&db), Arc::clone(&checkout));
        consumer
            .manejar(json!({
                "event_id": Uuid::new_v4().to_string(),
                "tipo": STOCK_FALLIDO,
                "data": {"order_id": orden.id, "items": [{"sku": "SKU-1"}]}
            }))
            .await
            .expect("consumir");
        let vista = OrderViewRepository
            .encontrar(&db, &orden.id)
            .await
            .expect("vista")
            .expect("existe");
        assert_eq!(vista.estado, "cancelada");
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_el_carrito_y_vaciarlo_en_el_checkout() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, carrito, _) = infra(Arc::clone(&db), 10);
        let vista = carrito
            .agregar(COMPRADOR, OFERTA, 2)
            .await
            .expect("carrito");
        assert_eq!(vista.total, "200.00");
        assert_eq!(vista.items[0].cantidad, 2);
        let comando = ComandoCrear {
            tipo_orden: "compra".to_string(),
            usar_carrito: true,
            ..Default::default()
        };
        let orden = checkout
            .ejecutar(&comando, COMPRADOR)
            .await
            .expect("checkout");
        assert_eq!(orden.items[0].cantidad, 2);
        let vacio = carrito.obtener(COMPRADOR).await.expect("carrito");
        assert!(vacio.items.is_empty());
    })
    .await
}

#[tokio::test]
async fn debe_crear_y_finalizar_un_contrato() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let contratos = Contratos::nueva(Arc::clone(&db));
        let contrato = contratos
            .crear(
                EMPRESA,
                VENDEDOR,
                CrearContratoInput {
                    titulo: "Alquiler de equipo".to_string(),
                    deposito: Some("500.00".to_string()),
                    garantia: Some("200.00".to_string()),
                    tipo: Some("alquiler".to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("contrato");
        assert_eq!(contrato.estado, "borrador");
        assert_eq!(contrato.deposito, "500.00");
        let activo = contratos
            .actualizar(
                EMPRESA,
                &contrato.id,
                orders_service::contratos::ActualizarContratoInput {
                    estado: Some("activo".to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("activar");
        assert_eq!(activo.estado, "activo");
        let finalizado = contratos
            .finalizar(
                EMPRESA,
                &contrato.id,
                VENDEDOR,
                FinalizarContratoInput {
                    retenido: Some("50.00".to_string()),
                    motivo: Some("desgaste".to_string()),
                },
            )
            .await
            .expect("finalizar");
        assert_eq!(finalizado.estado, "finalizado");
        assert_eq!(finalizado.retenido, "50.00");
        let movimientos = contratos
            .listar_eventos(EMPRESA, &contrato.id)
            .await
            .expect("movimientos");
        assert!(movimientos.iter().any(|m| m.tipo == "retencion"));
    })
    .await
}

#[tokio::test]
async fn debe_renovar_una_suscripcion_creando_la_orden() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let suscripciones = Suscripciones::nueva(Arc::clone(&db), Arc::clone(&checkout));
        let suscripcion = suscripciones
            .crear(
                EMPRESA,
                VENDEDOR,
                CrearSuscripcionInput {
                    oferta_id: OFERTA.to_string(),
                    intervalo: "mensual".to_string(),
                    comprador_id: Some(COMPRADOR.to_string()),
                    ..Default::default()
                },
            )
            .await
            .expect("suscripcion");
        let resultado = suscripciones
            .renovar(EMPRESA, &suscripcion.id, true)
            .await
            .expect("renovar");
        assert!(!resultado.order_id.is_empty());
        let ejecuciones = suscripciones
            .listar_ejecuciones(EMPRESA, &suscripcion.id)
            .await
            .expect("ejecuciones");
        assert_eq!(ejecuciones.len(), 1);
        assert_eq!(ejecuciones[0].estado, "creada");
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_mesas_y_comandas() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let salon = Salon::nueva(Arc::clone(&db));
        let mesa = salon
            .crear_mesa(
                EMPRESA,
                CrearMesaInput {
                    codigo: "M-01".to_string(),
                    nombre: "Mesa 1".to_string(),
                    capacidad: Some(4),
                    zona: Some("salon".to_string()),
                    estado: None,
                },
            )
            .await
            .expect("mesa");
        assert_eq!(mesa.estado, "libre");
        let comanda = salon
            .crear_comanda(
                EMPRESA,
                CrearComandaInput {
                    order_id: None,
                    mesa_id: Some(mesa.id.clone()),
                    estacion: "cocina".to_string(),
                    notas: None,
                    items: Some(vec![orders_service::salon::ComandaItem {
                        sku: "SKU-1".to_string(),
                        nombre: "Producto".to_string(),
                        cantidad: 1,
                        notas: None,
                    }]),
                },
            )
            .await
            .expect("comanda");
        assert_eq!(comanda.estado, "pendiente");
        let preparando = salon
            .actualizar_comanda(
                EMPRESA,
                &comanda.id,
                orders_service::salon::ActualizarComandaInput {
                    estado: Some("en_preparacion".to_string()),
                    notas: None,
                },
            )
            .await
            .expect("avanzar");
        assert_eq!(preparando.estado, "en_preparacion");
    })
    .await
}

#[tokio::test]
async fn debe_crear_aprobar_y_recibir_una_devolucion_parcial() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden");
        let devoluciones = Devoluciones::nueva(
            Arc::clone(&db),
            Arc::clone(&checkout.vistas),
            Arc::clone(&checkout.clientes),
            Arc::clone(&checkout.pagos),
            Outbox::nueva("orders.outbox"),
        );
        let admin = orders_service::auth::UsuarioContexto {
            user_id: Uuid::new_v4().to_string(),
            rol: "platform_admin".to_string(),
            ..Default::default()
        };
        let creada = devoluciones
            .crear(
                &orden.id,
                &admin,
                CrearDevolucionInput {
                    motivo: "producto dañado".into(),
                    items: vec![ItemDevolucionInput {
                        oferta_id: OFERTA.to_string(),
                        cantidad: 1,
                        restock: true,
                    }],
                },
            )
            .await
            .expect("crear devolucion");
        assert_eq!(creada.estado, "solicitada");
        assert_eq!(creada.total_cents, 10_000);
        assert_eq!(creada.lineas.len(), 1);

        let aprobada = devoluciones
            .aprobar(&creada.id, &admin)
            .await
            .expect("aprobar");
        assert_eq!(aprobada.estado, "aprobada");
        let recibida = devoluciones
            .recibir(&creada.id, &admin)
            .await
            .expect("recibir");
        assert_eq!(recibida.estado, "recibida");
        assert_eq!(recibida.reembolso_estado, "reembolsado");
        assert_eq!(recibida.reembolsado_cents, 10_000);
        assert_eq!(recibida.nota_credito_estado, "emitida");
        assert_eq!(
            recibida.nota_credito_id.as_deref(),
            Some("99999999-9999-4999-8999-999999999999")
        );

        let pago: (String, i32) = sqlx::query_as(
            "SELECT estado, monto_reembolsado_cents FROM orders.pagos
              WHERE order_id = $1::uuid ORDER BY creado_en DESC LIMIT 1",
        )
        .bind(&orden.id)
        .fetch_one(db.pool())
        .await
        .expect("pago");
        assert_eq!(pago.0, "reembolsado_parcial");
        assert_eq!(pago.1, 10_000);

        let eventos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM orders.outbox WHERE tipo = 'devolucion.recibida'",
        )
        .fetch_one(db.pool())
        .await
        .expect("eventos");
        assert_eq!(eventos, 1);
        let reembolsos: (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*)::bigint,
                    COALESCE(MAX((payload->'data'->>'monto_cents')::int), 0)::bigint
               FROM orders.outbox WHERE tipo = 'devolucion.reembolsada'",
        )
        .fetch_one(db.pool())
        .await
        .expect("eventos reembolso");
        assert_eq!(reembolsos, (1, 10_000));

        // Reintentos idempotentes: cubren las rutas administrativas de recuperación.
        let reembolso_retry = devoluciones
            .reembolsar_devolucion(&creada.id, &admin)
            .await
            .expect("reintento reembolso");
        assert_eq!(reembolso_retry.reembolso_estado, "reembolsado");
        let nota_retry = devoluciones
            .emitir_nota_credito(&creada.id, &admin)
            .await
            .expect("reintento nota");
        assert_eq!(nota_retry.nota_credito_estado, "emitida");
    })
    .await
}

#[tokio::test]
async fn debe_limpiar_la_idempotencia_vencida() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let idempotencia =
            idempotencia_http::Idempotencia::nueva(Arc::clone(&db), "orders-service");
        let eliminadas = idempotencia.limpiar().await.expect("limpiar");
        assert_eq!(eliminadas, 0);
    })
    .await
}

#[tokio::test]
async fn debe_impedir_devolver_mas_cantidad_que_la_comprada() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(1), COMPRADOR)
            .await
            .expect("orden");
        let devoluciones = Devoluciones::nueva(
            Arc::clone(&db),
            Arc::clone(&checkout.vistas),
            Arc::clone(&checkout.clientes),
            Arc::clone(&checkout.pagos),
            Outbox::nueva("orders.outbox"),
        );
        let admin = orders_service::auth::UsuarioContexto {
            user_id: Uuid::new_v4().to_string(),
            rol: "platform_admin".to_string(),
            ..Default::default()
        };
        let error = devoluciones
            .crear(
                &orden.id,
                &admin,
                CrearDevolucionInput {
                    motivo: "".into(),
                    items: vec![ItemDevolucionInput {
                        oferta_id: OFERTA.to_string(),
                        cantidad: 2,
                        restock: true,
                    }],
                },
            )
            .await
            .expect_err("excede");
        assert_eq!(error.codigo, "CANTIDAD_EXCEDIDA");
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_y_negar_permisos_en_una_devolucion() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(2), COMPRADOR)
            .await
            .expect("orden");
        let devoluciones = Devoluciones::nueva(
            Arc::clone(&db),
            Arc::clone(&checkout.vistas),
            Arc::clone(&checkout.clientes),
            Arc::clone(&checkout.pagos),
            Outbox::nueva("orders.outbox"),
        );
        let admin = orders_service::auth::UsuarioContexto {
            user_id: Uuid::new_v4().to_string(),
            rol: "platform_admin".to_string(),
            ..Default::default()
        };
        let comprador = orders_service::auth::UsuarioContexto {
            user_id: COMPRADOR.to_string(),
            rol: "comprador".to_string(),
            ..Default::default()
        };
        assert!(devoluciones
            .obtener("no-uuid")
            .await
            .expect("none")
            .is_none());
        let creada = devoluciones
            .crear(
                &orden.id,
                &comprador,
                CrearDevolucionInput {
                    motivo: "prueba".into(),
                    items: vec![ItemDevolucionInput {
                        oferta_id: OFERTA.to_string(),
                        cantidad: 1,
                        restock: true,
                    }],
                },
            )
            .await
            .expect("crear");
        assert_eq!(
            devoluciones
                .aprobar(&creada.id, &comprador)
                .await
                .expect_err("403")
                .codigo,
            "ACCESO_DENEGADO"
        );
        let rechazada = devoluciones
            .rechazar(&creada.id, &admin)
            .await
            .expect("rechazar");
        assert_eq!(rechazada.estado, "rechazada");
        assert_eq!(
            devoluciones
                .recibir(&creada.id, &admin)
                .await
                .expect_err("conflicto")
                .codigo,
            "CONFLICTO"
        );
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_devoluciones_parciales_por_http() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let mut request = Request::post("/api/v2/orders")
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"tipo_orden":"compra","items":[{"oferta_id":OFERTA,"cantidad":2}]})
                            .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let orden = json_de(response).await;
        let order_id = orden["data"]["id"].as_str().expect("order_id");

        let mut request = Request::post(format!("/api/v2/orders/{order_id}/devoluciones"))
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(format!(
                        r#"{{"motivo":"dañado","items":[{{"oferta_id":"{OFERTA}","cantidad":1}}]}}"#
                    )))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let devolucion = json_de(response).await;
        let devolucion_id = devolucion["data"]["id"].as_str().expect("devolucion");
        assert_eq!(devolucion["data"]["estado"], "solicitada");

        let mut request = Request::get(format!("/api/v2/orders/{order_id}/devoluciones"));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let lista = json_de(response).await;
        assert_eq!(lista["data"].as_array().expect("lista").len(), 1);

        for accion in ["aprobar", "recibir"] {
            let mut request = Request::post(format!(
                "/api/v2/admin/devoluciones/{devolucion_id}/{accion}"
            ))
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
            for (clave, valor) in headers_admin() {
                request = request.header(clave, valor);
            }
            let response = router
                .clone()
                .oneshot(request.body(Body::empty()).expect("request"))
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::OK);
        }
        let recibida = sqlx::query_scalar::<_, String>(
            "SELECT estado FROM orders.devoluciones WHERE id = $1::uuid",
        )
        .bind(Uuid::parse_str(devolucion_id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("estado");
        assert_eq!(recibida, "recibida");

        for accion in ["reembolsar", "nota-credito"] {
            let mut request = Request::post(format!(
                "/api/v2/admin/devoluciones/{devolucion_id}/{accion}"
            ))
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
            for (clave, valor) in headers_admin() {
                request = request.header(clave, valor);
            }
            let response = router
                .clone()
                .oneshot(request.body(Body::empty()).expect("request"))
                .await
                .expect("response");
            assert_eq!(response.status(), StatusCode::OK);
        }

        let mut request = Request::post(format!(
            "/api/v2/admin/devoluciones/{devolucion_id}/rechazar"
        ))
        .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    })
    .await
}

#[tokio::test]
async fn debe_registrar_entregas_digitales_al_crear_la_orden() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        // El fake no expone atributos digitales; se comprueba que la tabla queda
        // consultable y que el servicio devuelve 404 para una orden sin entregas.
        let orden = checkout
            .ejecutar(&compra(1), COMPRADOR)
            .await
            .expect("orden");
        let entregas = EntregasDigitales::nueva(Arc::clone(&db));
        let actor = orders_service::auth::UsuarioContexto {
            user_id: COMPRADOR.to_string(),
            rol: "comprador".to_string(),
            ..Default::default()
        };
        let lista = entregas
            .listar_por_orden(&orden.id, &actor)
            .await
            .expect("entregas");
        assert!(lista.is_empty());
    })
    .await
}

async fn router_completo(db: Arc<Db>, stock: i64) -> axum::Router {
    use orders_service::http::build_router;
    use orders_service::metrics::Metrics;
    use orders_service::state::AppState;
    let config = Config::from_pairs([
        ("SERVICIO", "orders-service"),
        ("INTERNAL_API_KEY_ORDERS", "clave-interna"),
        ("PAGO_WEBHOOK_SECRET", "webhook-secreto"),
    ])
    .expect("config");
    let clientes: Arc<dyn ClientesPort> = Arc::new(ClientesFake {
        stock,
        tasa: None,
        directo: false,
        promocion: None,
        cupon: None,
        fiscal: None,
        nota_credito: Some("99999999-9999-4999-8999-999999999999".to_string()),
        participacion_empresa_porcentaje: None,
        capacidades: vec![
            Capacidad {
                empresa_id: EMPRESA.to_string(),
                capacidad_codigo: "contratos".to_string(),
                activo: true,
            },
            Capacidad {
                empresa_id: EMPRESA.to_string(),
                capacidad_codigo: "suscripciones".to_string(),
                activo: true,
            },
            Capacidad {
                empresa_id: EMPRESA.to_string(),
                capacidad_codigo: "mesas".to_string(),
                activo: true,
            },
            Capacidad {
                empresa_id: EMPRESA.to_string(),
                capacidad_codigo: "fidelizacion".to_string(),
                activo: true,
            },
        ],
    });
    let carrito = Arc::new(Carrito::nueva(Arc::clone(&db), Arc::clone(&clientes)));
    let vistas = Arc::new(OrderViewRepository);
    let pedidos = Arc::new(Pedidos {
        tasa_comision: 0.12,
    });
    let entregas = Arc::new(EntregasDigitales::nueva(Arc::clone(&db)));
    let checkout = Arc::new(Checkout {
        db: Arc::clone(&db),
        clientes: Arc::clone(&clientes),
        carrito: Arc::clone(&carrito),
        vistas: Arc::clone(&vistas),
        pedidos: Arc::clone(&pedidos),
        outbox: Outbox::nueva("orders.outbox"),
        pagos: Arc::new(Pagos::nueva(Arc::clone(&db))),
        tipos: Arc::new(TiposOrden::nueva(Arc::clone(&db))),
        fulfillments: Arc::new(Fulfillments::nueva(Arc::clone(&db))),
        tasa_comision: 0.12,
    });
    let contratos = Arc::new(Contratos::nueva(Arc::clone(&db)));
    let suscripciones = Arc::new(Suscripciones::nueva(Arc::clone(&db), Arc::clone(&checkout)));
    let salon = Arc::new(Salon::nueva(Arc::clone(&db)));
    let pagos = Arc::new(Pagos::nueva(Arc::clone(&db)));
    let tipos = Arc::new(TiposOrden::nueva(Arc::clone(&db)));
    let fulfillments = Arc::new(Fulfillments::nueva(Arc::clone(&db)));
    let estado = AppState::con_dependencias(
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
    );
    build_router(estado)
}

async fn json_de(response: axum::response::Response) -> Value {
    use http_body_util::BodyExt;
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    serde_json::from_slice(&bytes).expect("json")
}

fn headers_comprador() -> [(&'static str, &'static str); 3] {
    [
        ("x-user-id", COMPRADOR),
        ("x-user-rol", "comprador"),
        ("x-user-email", "comprador@test.dev"),
    ]
}

async fn enviar_comprador(
    router: &axum::Router,
    metodo: &str,
    ruta: &str,
    cuerpo: Option<Value>,
) -> (axum::http::StatusCode, Value) {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;
    let mut constructor = Request::builder().method(metodo).uri(ruta);
    if metodo == "POST" {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SIGUIENTE: AtomicU64 = AtomicU64::new(1);
        constructor = constructor.header(
            "idempotency-key",
            format!(
                "test-comprador-{}",
                SIGUIENTE.fetch_add(1, Ordering::SeqCst)
            ),
        );
    }
    if cuerpo.is_some() {
        constructor = constructor.header("content-type", "application/json");
    }
    for (clave, valor) in headers_comprador() {
        constructor = constructor.header(clave, valor);
    }
    let body = cuerpo
        .map(|valor| Body::from(valor.to_string()))
        .unwrap_or_else(Body::empty);
    let response = router
        .clone()
        .oneshot(constructor.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let valor = json_de(response).await;
    assert!(
        matches!(status, StatusCode::OK | StatusCode::CREATED) || valor["codigo"].is_string(),
        "respuesta inesperada {status}: {valor}"
    );
    (status, valor)
}

fn headers_vendedor() -> [(&'static str, &'static str); 4] {
    [
        ("x-user-id", VENDEDOR),
        ("x-user-rol", "empresario"),
        ("x-user-email", "empresario@test.dev"),
        ("x-tenant", EMPRESA),
    ]
}

#[tokio::test]
async fn debe_crear_y_consultar_orden_por_http() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;
        let mut request = Request::post("/api/v2/orders")
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"tipo_orden":"compra","items":[{"oferta_id":OFERTA,"cantidad":2}]})
                            .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let valor = json_de(response).await;
        let order_id = valor["data"]["id"].as_str().expect("id").to_string();
        assert_eq!(valor["data"]["total_cents"], 20_000);
        assert_eq!(valor["meta"]["statusCode"], 201);

        let response = router
            .oneshot(
                Request::get(format!("/api/v2/orders/{order_id}"))
                    .header("x-user-id", COMPRADOR)
                    .header("x-user-rol", "comprador")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let valor = json_de(response).await;
        assert_eq!(valor["data"]["id"], order_id);
    })
    .await
}

#[tokio::test]
async fn debe_repetir_la_respuesta_con_la_misma_clave_de_idempotencia() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;
        let cuerpo = json!({
            "tipo_orden": "compra",
            "items": [{"oferta_id": OFERTA, "cantidad": 2}]
        })
        .to_string();

        let peticion = || {
            let mut request = Request::post("/api/v2/orders")
                .header("content-type", "application/json")
                .header("idempotency-key", "orden-idempotente-1");
            for (clave, valor) in headers_comprador() {
                request = request.header(clave, valor);
            }
            request.body(Body::from(cuerpo.clone())).expect("request")
        };

        let primera = router.clone().oneshot(peticion()).await.expect("primera");
        assert_eq!(primera.status(), StatusCode::CREATED);
        assert!(primera.headers().get("idempotency-replayed").is_none());
        let valor_uno = json_de(primera).await;
        let order_id = valor_uno["data"]["id"].as_str().expect("id").to_string();

        let segunda = router.clone().oneshot(peticion()).await.expect("segunda");
        assert_eq!(segunda.status(), StatusCode::CREATED);
        assert_eq!(
            segunda
                .headers()
                .get("idempotency-replayed")
                .and_then(|valor| valor.to_str().ok()),
            Some("true")
        );
        let valor_dos = json_de(segunda).await;
        assert_eq!(valor_dos["data"]["id"], order_id);

        let ordenes: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM orders.orden_vista")
            .fetch_one(db.pool())
            .await
            .expect("ordenes");
        assert_eq!(ordenes, 1);

        let mut distinta = Request::post("/api/v2/orders")
            .header("content-type", "application/json")
            .header("idempotency-key", "orden-idempotente-1");
        for (clave, valor) in headers_comprador() {
            distinta = distinta.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                distinta
                    .body(Body::from(
                        json!({
                            "tipo_orden": "compra",
                            "items": [{"oferta_id": OFERTA, "cantidad": 3}]
                        })
                        .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("tercera");
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let error = json_de(response).await;
        assert_eq!(error["codigo"], "IDEMPOTENCIA_CLAVE_REUTILIZADA");

        // Un error de validación no se cachea: la clave puede reutilizarse tras
        // corregir el cuerpo.
        let mut invalida = Request::post("/api/v2/orders")
            .header("content-type", "application/json")
            .header("idempotency-key", "orden-error-1");
        for (clave, valor) in headers_comprador() {
            invalida = invalida.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                invalida
                    .body(Body::from(
                        json!({
                            "tipo_orden": "invalido",
                            "items": [{"oferta_id": OFERTA, "cantidad": 2}]
                        })
                        .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("invalida");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let mut corregida = Request::post("/api/v2/orders")
            .header("content-type", "application/json")
            .header("idempotency-key", "orden-error-1");
        for (clave, valor) in headers_comprador() {
            corregida = corregida.header(clave, valor);
        }
        let response = router
            .oneshot(
                corregida
                    .body(Body::from(
                        json!({
                            "tipo_orden": "compra",
                            "items": [{"oferta_id": OFERTA, "cantidad": 2}]
                        })
                        .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("corregida");
        assert_eq!(response.status(), StatusCode::CREATED);
    })
    .await
}

#[tokio::test]
async fn debe_aplicar_idempotencia_a_la_confirmacion_de_pago() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;
        let (order_id, pago_id) = crear_orden_manual(router.clone(), &db).await;

        let peticion = || {
            let mut request = Request::post(format!("/api/v2/admin/pagos/{pago_id}/confirmar"))
                .header("idempotency-key", "pago-idempotente-1");
            for (clave, valor) in headers_admin() {
                request = request.header(clave, valor);
            }
            request.body(Body::empty()).expect("request")
        };

        let primera = router.clone().oneshot(peticion()).await.expect("primera");
        assert_eq!(primera.status(), StatusCode::OK);
        let segunda = router.oneshot(peticion()).await.expect("segunda");
        assert_eq!(segunda.status(), StatusCode::OK);
        assert_eq!(
            segunda
                .headers()
                .get("idempotency-replayed")
                .and_then(|valor| valor.to_str().ok()),
            Some("true")
        );

        let estado: String =
            sqlx::query_scalar("SELECT estado FROM orders.orden_vista WHERE id = $1::uuid")
                .bind(&order_id)
                .fetch_one(db.pool())
                .await
                .expect("estado");
        assert_eq!(estado, "pagada");
        let procesados: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM orders.eventos
              WHERE aggregate_id = $1::uuid AND tipo = 'OrderStatusUpdatedEvent'",
        )
        .bind(&order_id)
        .fetch_one(db.pool())
        .await
        .expect("eventos");
        assert_eq!(procesados, 1);
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_contratos_suscripciones_y_salon_por_http() {
    __core_engine_en_contexto(async {

        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;
        let mut request = Request::post(format!("/api/v2/contratos?empresa_id={EMPRESA}"))
            .header("content-type", "application/json");
        for (clave, valor) in headers_vendedor() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"titulo":"Alquiler","tipo":"alquiler","deposito":"500.00"}).to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let contrato = json_de(response).await;
        assert_eq!(contrato["data"]["deposito"], "500.00");

        let mut request = Request::post(format!("/api/v2/suscripciones?empresa_id={EMPRESA}"))
            .header("content-type", "application/json");
        for (clave, valor) in headers_vendedor() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"oferta_id":OFERTA,"intervalo":"mensual","comprador_id":COMPRADOR})
                            .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let suscripcion = json_de(response).await;
        let suscripcion_id = suscripcion["data"]["id"].as_str().expect("id");

        let mut request = Request::post(format!(
            "/api/v2/suscripciones/{suscripcion_id}/renovar?empresa_id={EMPRESA}"
        ));
        for (clave, valor) in headers_vendedor() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let renovada = json_de(response).await;
        assert!(renovada["data"]["order_id"].is_string());

        let mut request = Request::post(format!("/api/v2/mesas?empresa_id={EMPRESA}"))
            .header("content-type", "application/json");
        for (clave, valor) in headers_vendedor() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"codigo":"M-01","nombre":"Mesa 1"}).to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let mesa = json_de(response).await;
        let mesa_id = mesa["data"]["id"].as_str().expect("mesa");

        let mut request = Request::post(format!("/api/v2/comandas?empresa_id={EMPRESA}"))
            .header("content-type", "application/json");
        for (clave, valor) in headers_vendedor() {
            request = request.header(clave, valor);
        }
        let response = router
            .oneshot(
                request
                    .body(Body::from(
                        json!({"mesa_id":mesa_id,"estacion":"cocina","items":[{"sku":"SKU-1","nombre":"Producto","cantidad":1}]})
                            .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let comanda = json_de(response).await;
        assert_eq!(comanda["data"]["estado"], "pendiente");

        })
        .await
}

#[tokio::test]
async fn debe_transicionar_y_leer_la_historia_por_http_interno() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(1), COMPRADOR)
            .await
            .expect("orden");
        let router = router_completo(Arc::clone(&db), 10).await;
        let response = router
            .clone()
            .oneshot(
                Request::post(format!(
                    "/internal/orders/{}/transicion?estado=pagada&actor=test",
                    orden.id
                ))
                .header("x-internal-key", "clave-interna")
                .body(Body::empty())
                .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(
            response.status(),
            StatusCode::CREATED,
            "{}",
            json_de(response).await
        );
        let response = router
            .clone()
            .oneshot(
                Request::get(format!("/internal/orders/{}", orden.id))
                    .header("x-internal-key", "clave-interna")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        let status = response.status();
        let valor = json_de(response).await;
        assert_eq!(status, StatusCode::OK, "{valor}");
        assert_eq!(valor["estado"], "pagada");

        let response = router
            .oneshot(
                Request::get(format!("/internal/orders/{}/historia", orden.id))
                    .header("x-internal-key", "clave-interna")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let valor = json_de(response).await;
        assert_eq!(valor.as_array().expect("historia").len(), 2);
    })
    .await
}

fn headers_admin() -> [(&'static str, &'static str); 2] {
    [
        ("x-user-id", "99999999-9999-4999-8999-999999999999"),
        ("x-user-rol", "super_admin"),
    ]
}

#[tokio::test]
async fn debe_gestionar_metodos_de_pago() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let mut request = Request::get("/api/v2/orders/metodos-pago");
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let listado = json_de(response).await;
        let codigos: Vec<&str> = listado["data"]
            .as_array()
            .expect("metodos")
            .iter()
            .filter_map(|metodo| metodo["codigo"].as_str())
            .collect();
        assert!(codigos.contains(&"efectivo"));
        assert!(codigos.contains(&"transferencia"));

        let mut request =
            Request::post("/api/v2/admin/metodos-pago").header("content-type", "application/json");
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        r#"{"codigo":"contra_entrega","nombre":"Contra entrega"}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let creado = json_de(response).await;
        assert_eq!(creado["data"]["requiere_confirmacion"], true);

        let mut request =
            Request::post("/api/v2/admin/metodos-pago").header("content-type", "application/json");
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(r#"{"codigo":"otro","nombre":"Otro"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let mut request = Request::patch("/api/v2/admin/metodos-pago/contra_entrega")
            .header("content-type", "application/json");
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .oneshot(
                request
                    .body(Body::from(r#"{"activo":false}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let actualizado = json_de(response).await;
        assert_eq!(actualizado["data"]["activo"], false);
    })
    .await
}

async fn crear_orden_manual_sin_reserva(router: axum::Router) -> (String, String) {
    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;
    let mut request = Request::post("/api/v2/orders")
        .header("content-type", "application/json")
        .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
    for (clave, valor) in headers_comprador() {
        request = request.header(clave, valor);
    }
    let response = router
        .clone()
        .oneshot(
            request
                .body(Body::from(format!(
                    r#"{{"tipo_orden":"compra","metodo_pago":"efectivo","items":[{{"oferta_id":"{OFERTA}","cantidad":1,"fulfillment":"none"}}]}}"#
                )))
                .expect("request"),
        )
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::CREATED);
    let orden = json_de(response).await;
    let order_id = orden["data"]["id"].as_str().expect("order id").to_string();

    let mut request = Request::get(format!("/api/v2/admin/pagos?order_id={order_id}"));
    for (clave, valor) in headers_admin() {
        request = request.header(clave, valor);
    }
    let response = router
        .oneshot(request.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK);
    let pagos = json_de(response).await;
    let pago_id = pagos["data"][0]["id"]
        .as_str()
        .expect("pago id")
        .to_string();
    (order_id, pago_id)
}

async fn crear_orden_manual(router: axum::Router, db: &Db) -> (String, String) {
    let (order_id, pago_id) = crear_orden_manual_sin_reserva(router).await;
    // Simula `stock.reservado` de inventory: la reserva quedó confirmada y la
    // orden sigue `creada` hasta que se confirme el pago manual.
    sqlx::query(
        "INSERT INTO orders.reservas_stock (order_id)
         VALUES ($1::uuid) ON CONFLICT (order_id) DO NOTHING",
    )
    .bind(Uuid::parse_str(&order_id).expect("uuid"))
    .execute(db.pool())
    .await
    .expect("marcador reserva stock");
    (order_id, pago_id)
}

#[tokio::test]
async fn debe_configurar_el_proveedor_de_pago_por_empresa() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let pagos = Arc::new(Pagos::nueva(Arc::clone(&db)));

        let proveedores = pagos.listar_proveedores().await.expect("proveedores");
        assert!(proveedores.iter().any(|p| p.codigo == "simulado"));
        assert!(proveedores.iter().any(|p| p.codigo == "manual"));

        let config = pagos
            .guardar_configuracion(EMPRESA, None, &json!({ "proveedor_codigo": "manual" }))
            .await
            .expect("config manual");
        assert_eq!(config.proveedor_codigo, "manual");
        assert_eq!(config.empresa_id, EMPRESA);

        let metodo = pagos
            .metodo_activo("simulado")
            .await
            .expect("metodo")
            .expect("simulado");
        let error = pagos
            .registrar(
                &Uuid::new_v4().to_string(),
                Some(EMPRESA),
                None,
                &metodo,
                1_000,
                "NIO",
                false,
            )
            .await
            .expect_err("manual no crea cargos");
        assert_eq!(error.codigo, "PROVEEDOR_MANUAL");

        pagos
            .guardar_configuracion(EMPRESA, None, &json!({ "proveedor_codigo": "simulado" }))
            .await
            .expect("config simulado");
        pagos
            .registrar(
                &Uuid::new_v4().to_string(),
                Some(EMPRESA),
                None,
                &metodo,
                1_000,
                "NIO",
                false,
            )
            .await
            .expect("simulado registra");
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_proveedores_y_configuracion_de_pago_por_http() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let mut request = Request::post("/api/v2/admin/proveedores-pago")
            .header("content-type", "application/json");
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({
                            "codigo": "http_demo",
                            "nombre": "HTTP Demo",
                            "tipo": "http",
                            "activo": false
                        })
                        .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);

        let mut request = Request::put(format!("/api/v2/empresas/{EMPRESA}/configuracion-pagos"))
            .header("content-type", "application/json");
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({ "proveedor_codigo": "simulado" }).to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);

        let mut request = Request::get(format!("/api/v2/empresas/{EMPRESA}/configuracion-pagos"));
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let valor = json_de(response).await;
        assert_eq!(valor["data"]["proveedor_codigo"], "simulado");

        let mut request = Request::get(format!("/api/v2/empresas/{EMPRESA}/configuracion-pagos"));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    })
    .await
}

#[tokio::test]
async fn debe_confirmar_y_rechazar_pagos_manuales() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let (order_id, pago_id) = crear_orden_manual(router.clone(), &db).await;
        let mut request = Request::post(format!("/api/v2/admin/pagos/{pago_id}/confirmar"))
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let pago = json_de(response).await;
        assert_eq!(pago["data"]["estado"], "confirmado");

        let mut request = Request::get(format!("/api/v2/orders/{order_id}"));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        let orden = json_de(response).await;
        assert_eq!(orden["data"]["estado"], "pagada");

        let (order_id, pago_id) = crear_orden_manual(router.clone(), &db).await;
        let mut request = Request::post(format!("/api/v2/admin/pagos/{pago_id}/rechazar"))
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(r#"{"motivo":"sin fondos"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let pago = json_de(response).await;
        assert_eq!(pago["data"]["estado"], "rechazado");
        assert_eq!(pago["data"]["motivo_rechazo"], "sin fondos");

        let mut request = Request::get(format!("/api/v2/orders/{order_id}"));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        let orden = json_de(response).await;
        assert_eq!(orden["data"]["estado"], "cancelada");
    })
    .await
}

#[tokio::test]
async fn debe_reembolsar_conciliar_y_contracargar_por_http() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let mut request = Request::post("/api/v2/orders")
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"tipo_orden":"compra","items":[{"oferta_id":OFERTA,"cantidad":2}]})
                            .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let orden = json_de(response).await;
        let order_id = orden["data"]["id"].as_str().expect("order_id");
        let pago_id: Uuid =
            sqlx::query_scalar("SELECT id FROM orders.pagos WHERE order_id = $1::uuid")
                .bind(Uuid::parse_str(order_id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("pago");

        let mut request = Request::post(format!("/api/v2/admin/pagos/{pago_id}/reembolsar"))
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(r#"{"monto_cents":5000,"motivo":"prueba"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let pago = json_de(response).await;
        assert_eq!(pago["data"]["estado"], "reembolsado_parcial");
        assert_eq!(pago["data"]["monto_reembolsado_cents"], 5000);

        let mut request = Request::post(format!("/api/v2/admin/pagos/{pago_id}/conciliar"))
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let pago = json_de(response).await;
        assert!(pago["data"]["conciliado_en"].is_string());

        let (_, pago_contracargo) = crear_orden_manual(router.clone(), &db).await;
        let mut request = Request::post(format!(
            "/api/v2/admin/pagos/{pago_contracargo}/contracargo"
        ))
        .header("content-type", "application/json")
        .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(r#"{"monto_cents":10000,"motivo":"fraude"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let pago = json_de(response).await;
        assert_eq!(pago["data"]["estado"], "contracargo");
    })
    .await
}

#[tokio::test]
async fn debe_procesar_un_webhook_de_pago_con_firma_hmac() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use hmac::{Hmac, KeyInit, Mac};
        use sha2::Sha256;
        use tower::ServiceExt;

        fn firma(secreto: &str, timestamp: &str, cuerpo: &[u8]) -> String {
            let mut mac = Hmac::<Sha256>::new_from_slice(secreto.as_bytes()).expect("hmac");
            mac.update(timestamp.as_bytes());
            mac.update(b".");
            mac.update(cuerpo);
            hex::encode(mac.finalize().into_bytes())
        }

        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;
        let (order_id, pago_id) = crear_orden_manual(router.clone(), &db).await;
        let timestamp = chrono::Utc::now().timestamp().to_string();
        let cuerpo = format!(r#"{{"pago_id":"{pago_id}","estado":"confirmado"}}"#);

        let request = Request::post("/internal/pagos/webhook")
            .header("content-type", "application/json")
            .header("x-internal-key", "clave-interna")
            .header("x-webhook-timestamp", &timestamp)
            .header("x-webhook-signature", "incorrecta");
        let response = router
            .clone()
            .oneshot(request.body(Body::from(cuerpo.clone())).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let firma = firma("webhook-secreto", &timestamp, cuerpo.as_bytes());
        let request = Request::post("/internal/pagos/webhook")
            .header("content-type", "application/json")
            .header("x-internal-key", "clave-interna")
            .header("x-webhook-timestamp", &timestamp)
            .header("x-webhook-signature", firma);
        let response = router
            .clone()
            .oneshot(request.body(Body::from(cuerpo)).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);

        let mut request = Request::get(format!("/api/v2/orders/{order_id}"));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        let orden = json_de(response).await;
        assert_eq!(orden["data"]["estado"], "pagada");
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_confirmacion_manual_sin_reserva_de_stock_por_http() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let (order_id, pago_id) = crear_orden_manual_sin_reserva(router.clone()).await;
        let mut request = Request::post(format!("/api/v2/admin/pagos/{pago_id}/confirmar"))
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let error = json_de(response).await;
        assert_eq!(error["codigo"], "STOCK_NO_RESERVADO");

        let estado: (String, String) = sqlx::query_as(
            "SELECT v.estado, p.estado
               FROM orders.orden_vista v
               JOIN orders.pagos p ON p.order_id = v.id
              WHERE v.id = $1::uuid",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("estado orden y pago");
        assert_eq!(estado, ("creada".to_string(), "pendiente".to_string()));

        sqlx::query(
            "INSERT INTO orders.reservas_stock (order_id)
             VALUES ($1::uuid) ON CONFLICT (order_id) DO NOTHING",
        )
        .bind(Uuid::parse_str(&order_id).expect("uuid"))
        .execute(db.pool())
        .await
        .expect("marcador reserva");

        let mut request = Request::post(format!("/api/v2/admin/pagos/{pago_id}/confirmar"))
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let pago = json_de(response).await;
        assert_eq!(pago["data"]["estado"], "confirmado");
        let estado: String =
            sqlx::query_scalar("SELECT estado FROM orders.orden_vista WHERE id = $1::uuid")
                .bind(Uuid::parse_str(&order_id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("estado orden");
        assert_eq!(estado, "pagada");
    })
    .await
}

#[tokio::test]
async fn debe_leer_y_validar_la_matriz_de_tipos_de_orden() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let tipos = TiposOrden::nueva(Arc::clone(&db));
        let lista = tipos.listar().await.expect("tipos");
        assert!(lista.iter().any(|tipo| tipo.codigo == "compra"));
        assert!(lista.iter().any(|tipo| tipo.codigo == "cotizacion"));

        tipos
            .validar("compra", "pagada", "en_preparacion")
            .await
            .expect("transicion valida");
        let error = tipos
            .validar("compra", "creada", "entregada")
            .await
            .expect_err("transicion invalida");
        assert_eq!(error.codigo, "TRANSICION_INVALIDA");
        let error = tipos
            .validar("no_existe", "creada", "pagada")
            .await
            .expect_err("tipo invalido");
        assert_eq!(error.codigo, "TIPO_ORDEN_INVALIDO");
    })
    .await
}

#[tokio::test]
async fn debe_aceptar_un_tipo_de_orden_creado_por_configuracion() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        sqlx::query(
            "INSERT INTO orders.tipos_orden (codigo, nombre)
             VALUES ('devolucion_express', 'Devolucion express')
             ON CONFLICT (codigo) DO NOTHING",
        )
        .execute(db.pool())
        .await
        .expect("tipo");
        sqlx::query(
            "INSERT INTO orders.transiciones_orden (tipo_codigo, desde, hasta)
             VALUES ('devolucion_express', 'creada', 'pagada')
             ON CONFLICT DO NOTHING",
        )
        .execute(db.pool())
        .await
        .expect("transicion");

        let orden = checkout
            .ejecutar(
                &ComandoCrear {
                    tipo_orden: "devolucion_express".to_string(),
                    ..compra(1)
                },
                COMPRADOR,
            )
            .await
            .expect("orden");
        assert_eq!(orden.tipo_orden, "devolucion_express");
        checkout
            .transicionar(&orden.id, "pagada", Some("config"), Some("test"), None)
            .await
            .expect("transicion configurada");
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_tipos_y_transiciones_por_admin() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let mut request =
            Request::post("/api/v2/admin/tipos-orden").header("content-type", "application/json");
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        r#"{"codigo":"reparto_express","nombre":"Reparto express"}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);

        let mut request = Request::post("/api/v2/admin/tipos-orden/reparto_express/transiciones")
            .header("content-type", "application/json");
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(r#"{"desde":"creada","hasta":"pagada"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);

        let mut request = Request::get("/api/v2/admin/tipos-orden/reparto_express");
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let detalle = json_de(response).await;
        assert_eq!(detalle["data"]["tipo"]["codigo"], "reparto_express");
        assert_eq!(detalle["data"]["transiciones"].as_array().unwrap().len(), 1);

        let mut request =
            Request::post("/api/v2/admin/tipos-orden").header("content-type", "application/json");
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(r#"{"codigo":"otro","nombre":"Otro"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let mut request =
            Request::delete("/api/v2/admin/tipos-orden/reparto_express/transiciones/creada/pagada");
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::NO_CONTENT);
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_fulfillments_por_admin() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let mut request = Request::get("/api/v2/orders/fulfillments");
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let listado = json_de(response).await;
        let codigos: Vec<&str> = listado["data"]
            .as_array()
            .expect("fulfillments")
            .iter()
            .filter_map(|fulfillment| fulfillment["codigo"].as_str())
            .collect();
        assert!(codigos.contains(&"delivery"));
        assert!(codigos.contains(&"digital"));

        let mut request = Request::post("/api/v2/admin/fulfillments")
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        r#"{"codigo":"retiro_tienda","nombre":"Retiro en tienda"}"#,
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);

        let mut request = Request::post("/api/v2/admin/fulfillments")
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(r#"{"codigo":"otro","nombre":"Otro"}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let mut request = Request::patch("/api/v2/admin/fulfillments/retiro_tienda")
            .header("content-type", "application/json");
        for (clave, valor) in headers_admin() {
            request = request.header(clave, valor);
        }
        let response = router
            .oneshot(
                request
                    .body(Body::from(r#"{"activo":false}"#))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let actualizado = json_de(response).await;
        assert_eq!(actualizado["data"]["activo"], false);
    })
    .await
}

#[tokio::test]
async fn debe_validar_el_fulfillment_contra_el_registro() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        sqlx::query(
            "INSERT INTO orders.fulfillments (codigo, nombre)
             VALUES ('retiro_tienda', 'Retiro en tienda')
             ON CONFLICT (codigo) DO NOTHING",
        )
        .execute(db.pool())
        .await
        .expect("fulfillment");

        let orden = checkout
            .ejecutar(
                &ComandoCrear {
                    items: Some(vec![LineaEntrada {
                        oferta_id: OFERTA.to_string(),
                        cantidad: 1,
                        fulfillment: Some("retiro_tienda".to_string()),
                        fulfillment_config: None,
                        ubicacion_id: None,
                        impuesto_codigo: None,
                    }]),
                    ..compra(1)
                },
                COMPRADOR,
            )
            .await
            .expect("orden con fulfillment configurado");
        assert_eq!(orden.items[0].fulfillment.as_deref(), Some("retiro_tienda"));

        let error = checkout
            .ejecutar(
                &ComandoCrear {
                    items: Some(vec![LineaEntrada {
                        oferta_id: OFERTA.to_string(),
                        cantidad: 1,
                        fulfillment: Some("no_existe".to_string()),
                        fulfillment_config: None,
                        ubicacion_id: None,
                        impuesto_codigo: None,
                    }]),
                    ..compra(1)
                },
                COMPRADOR,
            )
            .await
            .expect_err("fulfillment invalido");
        assert_eq!(error.codigo, "FULFILLMENT_INVALIDO");
    })
    .await
}

#[tokio::test]
async fn debe_convertir_con_moneda_pago_explicita() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra_con(Arc::clone(&db), 10, Some(36.5));
        let orden = checkout
            .ejecutar(
                &ComandoCrear {
                    moneda_pago: Some("USD".to_string()),
                    ..compra_con_metodo(1, "simulado")
                },
                COMPRADOR,
            )
            .await
            .expect("orden convertida");
        assert_eq!(orden.moneda, "NIO");
        assert_eq!(orden.total_cents, 10_000);

        let (moneda, monto): (String, i32) = sqlx::query_as(
            "SELECT moneda, monto_cents FROM orders.pagos WHERE order_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&orden.id).expect("uuid"))
        .fetch_one(db.pool())
        .await
        .expect("pago");
        assert_eq!(moneda, "USD");
        assert_eq!(monto, 365_000);

        let payload: Value = sqlx::query_scalar(
            "SELECT payload FROM orders.outbox WHERE tipo = 'order.created' LIMIT 1",
        )
        .fetch_one(db.pool())
        .await
        .expect("outbox");
        assert_eq!(payload["data"]["moneda_pago"], "USD");
        assert_eq!(payload["data"]["total_pagado_cents"], 365_000);

        let (sin_tasa, _, _) = infra(Arc::clone(&db), 10);
        let error = sin_tasa
            .ejecutar(
                &ComandoCrear {
                    moneda_pago: Some("USD".to_string()),
                    ..compra_con_metodo(1, "simulado")
                },
                COMPRADOR,
            )
            .await
            .expect_err("sin tasa");
        assert_eq!(error.codigo, "TIPO_CAMBIO_NO_DISPONIBLE");
    })
    .await
}

async fn crear_parte(db: &Db, empresa: &str, nombre: &str) -> String {
    let id = Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO identity.partes (id, empresa_id, nombre)
         VALUES ($1::uuid, $2::uuid, $3)",
    )
    .bind(&id)
    .bind(empresa)
    .bind(nombre)
    .execute(db.pool())
    .await
    .expect("parte");
    id
}

#[tokio::test]
async fn debe_acumular_puntos_una_sola_vez_por_orden() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let fidelizacion = Fidelizacion::nueva(Arc::clone(&db));
        let parte = crear_parte(&db, EMPRESA, "Cliente fiel").await;

        let programa = fidelizacion
            .guardar_programa(
                EMPRESA,
                &json!({"nombre": "Puntos TechFix", "puntos_por_unidad": 2}),
            )
            .await
            .expect("programa");
        assert_eq!(programa.puntos_por_unidad, 2);
        assert!(programa.activo);

        let tarjeta = fidelizacion
            .crear_tarjeta(EMPRESA, &json!({"parte_id": parte}))
            .await
            .expect("tarjeta");
        assert_eq!(tarjeta.puntos, 0);
        assert!(tarjeta.codigo.starts_with("FID-"));
        assert_eq!(tarjeta.parte_nombre, "Cliente fiel");

        let orden = Uuid::new_v4().to_string();
        let movimiento = fidelizacion
            .acumular_por_orden(EMPRESA, &parte, &orden, 5_000)
            .await
            .expect("acumulacion")
            .expect("movimiento");
        assert_eq!(movimiento.puntos, 100);
        assert_eq!(movimiento.saldo_tras, 100);

        // Reintento de la misma orden: idempotente, no vuelve a sumar.
        assert!(fidelizacion
            .acumular_por_orden(EMPRESA, &parte, &orden, 5_000)
            .await
            .expect("reintento")
            .is_none());
        let tarjeta = fidelizacion
            .obtener_tarjeta(EMPRESA, &tarjeta.id)
            .await
            .expect("tarjeta");
        assert_eq!(tarjeta.puntos, 100);

        let movimientos = fidelizacion
            .listar_movimientos(EMPRESA, &tarjeta.id, 10)
            .await
            .expect("movimientos");
        assert_eq!(movimientos.len(), 1);
        assert_eq!(movimientos[0].tipo, "acumulacion");
    })
    .await
}

#[tokio::test]
async fn debe_canjear_recompensa_y_respetar_saldo_y_stock() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let fidelizacion = Fidelizacion::nueva(Arc::clone(&db));
        let parte = crear_parte(&db, EMPRESA, "Cliente canje").await;
        fidelizacion
            .guardar_programa(
                EMPRESA,
                &json!({"nombre": "Canjes", "puntos_por_unidad": 1}),
            )
            .await
            .expect("programa");
        let tarjeta = fidelizacion
            .crear_tarjeta(EMPRESA, &json!({"parte_id": parte, "codigo": "FID-CANJE1"}))
            .await
            .expect("tarjeta");
        fidelizacion
            .ajustar(
                EMPRESA,
                &tarjeta.id,
                &json!({"puntos": 300, "descripcion": "Carga inicial"}),
                VENDEDOR,
            )
            .await
            .expect("ajuste");
        let recompensa = fidelizacion
            .crear_recompensa(
                EMPRESA,
                &json!({"codigo": "cafe", "nombre": "Café gratis", "puntos": 250, "stock": 2}),
            )
            .await
            .expect("recompensa");
        assert_eq!(recompensa.stock, Some(2));

        let canje = fidelizacion
            .canjear(
                EMPRESA,
                &json!({"codigo_tarjeta": "FID-CANJE1", "recompensa_codigo": "cafe"}),
                VENDEDOR,
            )
            .await
            .expect("canje");
        assert_eq!(canje.puntos, 250);
        assert_eq!(canje.estado, "confirmado");
        let tarjeta = fidelizacion
            .obtener_tarjeta(EMPRESA, &tarjeta.id)
            .await
            .expect("tarjeta");
        assert_eq!(tarjeta.puntos, 50);
        let recompensas = fidelizacion
            .listar_recompensas(EMPRESA)
            .await
            .expect("recompensas");
        assert_eq!(recompensas[0].stock, Some(1));

        let error = fidelizacion
            .canjear(
                EMPRESA,
                &json!({"codigo_tarjeta": "FID-CANJE1", "recompensa_codigo": "cafe"}),
                VENDEDOR,
            )
            .await
            .expect_err("saldo insuficiente");
        assert_eq!(error.codigo, "PUNTOS_INSUFICIENTES");

        let error = fidelizacion
            .ajustar(EMPRESA, &tarjeta.id, &json!({"puntos": -1000}), VENDEDOR)
            .await
            .expect_err("saldo negativo");
        assert_eq!(error.codigo, "PUNTOS_INSUFICIENTES");
    })
    .await
}

fn headers_empresario() -> [(&'static str, &'static str); 3] {
    [
        ("x-user-id", "77777777-7777-4777-8777-777777777777"),
        ("x-user-rol", "empresario"),
        ("x-tenant", EMPRESA),
    ]
}

#[tokio::test]
async fn debe_exponer_fidelizacion_solo_con_la_capacidad_activa() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let parte = crear_parte(&db, EMPRESA, "Cliente HTTP").await;
        let router = router_completo(Arc::clone(&db), 10).await;

        let mut request = Request::put("/api/v2/fidelizacion/programa")
            .header("content-type", "application/json");
        for (clave, valor) in headers_empresario() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"nombre": "Programa HTTP", "puntos_por_unidad": 3}).to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let programa = json_de(response).await;
        assert_eq!(programa["data"]["puntos_por_unidad"], 3);

        let mut request = Request::post("/api/v2/fidelizacion/tarjetas")
            .header("content-type", "application/json");
        for (clave, valor) in headers_empresario() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(json!({"parte_id": parte}).to_string()))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let tarjeta = json_de(response).await;
        assert_eq!(tarjeta["data"]["puntos"], 0);

        let mut request = Request::get("/api/v2/fidelizacion/tarjetas");
        for (clave, valor) in headers_empresario() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let listado = json_de(response).await;
        assert_eq!(listado["data"].as_array().expect("tarjetas").len(), 1);

        // Otra empresa del tenant no tiene la capacidad activa.
        let mut request = Request::get("/api/v2/fidelizacion/tarjetas");
        request = request.header("x-user-id", "77777777-7777-4777-8777-777777777777");
        request = request.header("x-user-rol", "empresario");
        request = request.header("x-tenant", Uuid::new_v4().to_string());
        let response = router
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let error = json_de(response).await;
        assert_eq!(error["codigo"], "CAPACIDAD_NO_ACTIVA");
    })
    .await
}

#[tokio::test]
async fn debe_acumular_puntos_al_pagar_la_orden() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let fidelizacion = Fidelizacion::nueva(Arc::clone(&db));
        let parte = crear_parte(&db, EMPRESA, "Cliente checkout").await;
        fidelizacion
            .guardar_programa(
                EMPRESA,
                &json!({"nombre": "Puntos checkout", "puntos_por_unidad": 1}),
            )
            .await
            .expect("programa");
        let tarjeta = fidelizacion
            .crear_tarjeta(EMPRESA, &json!({"parte_id": parte}))
            .await
            .expect("tarjeta");

        let comando = ComandoCrear {
            cliente_parte_id: Some(parte),
            ..compra(1)
        };
        let orden = checkout.ejecutar(&comando, COMPRADOR).await.expect("orden");
        let vista = checkout
            .transicionar(&orden.id, "pagada", Some("pago_confirmado"), None, None)
            .await
            .expect("pagada");
        assert_eq!(vista.estado, "pagada");

        let tarjeta = fidelizacion
            .obtener_tarjeta(EMPRESA, &tarjeta.id)
            .await
            .expect("tarjeta");
        assert_eq!(tarjeta.puntos, 100);
        let movimientos = fidelizacion
            .listar_movimientos(EMPRESA, &tarjeta.id, 10)
            .await
            .expect("movimientos");
        assert_eq!(movimientos.len(), 1);
        assert_eq!(movimientos[0].order_id.as_deref(), Some(orden.id.as_str()));
    })
    .await
}

#[tokio::test]
async fn debe_exponer_mis_tarjetas_al_comprador() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let fidelizacion = Fidelizacion::nueva(Arc::clone(&db));
        let parte = crear_parte(&db, EMPRESA, "Comprador con tarjeta").await;
        fidelizacion
            .guardar_programa(
                EMPRESA,
                &json!({"nombre": "Puntos comprador", "puntos_por_unidad": 2}),
            )
            .await
            .expect("programa");
        let tarjeta = fidelizacion
            .crear_tarjeta(EMPRESA, &json!({"parte_id": parte}))
            .await
            .expect("tarjeta");
        let comando = ComandoCrear {
            cliente_parte_id: Some(parte),
            ..compra(1)
        };
        let orden = checkout.ejecutar(&comando, COMPRADOR).await.expect("orden");
        checkout
            .transicionar(&orden.id, "pagada", Some("pago_confirmado"), None, None)
            .await
            .expect("pagada");

        let router = router_completo(Arc::clone(&db), 10).await;
        let mut request = Request::get("/api/v2/fidelizacion/mis-tarjetas");
        request = request.header("x-user-id", COMPRADOR);
        request = request.header("x-user-rol", "comprador");
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let listado = json_de(response).await;
        let tarjetas = listado["data"].as_array().expect("tarjetas");
        assert_eq!(tarjetas.len(), 1);
        assert_eq!(tarjetas[0]["codigo"], tarjeta.codigo);
        assert_eq!(tarjetas[0]["puntos"], 200);

        let mut request = Request::get(format!(
            "/api/v2/fidelizacion/mis-tarjetas/{}/movimientos",
            tarjeta.id
        ));
        request = request.header("x-user-id", COMPRADOR);
        request = request.header("x-user-rol", "comprador");
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let movimientos = json_de(response).await;
        assert_eq!(
            movimientos["data"].as_array().expect("movimientos").len(),
            1
        );

        // Otro comprador no ve la tarjeta.
        let mut request = Request::get("/api/v2/fidelizacion/mis-tarjetas");
        request = request.header("x-user-id", Uuid::new_v4().to_string());
        request = request.header("x-user-rol", "comprador");
        let response = router
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let listado = json_de(response).await;
        assert!(listado["data"].as_array().expect("tarjetas").is_empty());
    })
    .await
}

#[tokio::test]
async fn debe_expirar_puntos_de_tarjetas_inactivas() {
    __core_engine_en_contexto(async {

        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let fidelizacion = Fidelizacion::nueva(Arc::clone(&db));
        let inactiva = crear_parte(&db, EMPRESA, "Cliente inactivo").await;
        let activa = crear_parte(&db, EMPRESA, "Cliente activo").await;
        fidelizacion
            .guardar_programa(
                EMPRESA,
                &json!({"nombre": "Puntos con expiración", "puntos_por_unidad": 1, "expira_meses": 1}),
            )
            .await
            .expect("programa");
        let tarjeta_inactiva = fidelizacion
            .crear_tarjeta(EMPRESA, &json!({"parte_id": inactiva}))
            .await
            .expect("tarjeta inactiva");
        let tarjeta_activa = fidelizacion
            .crear_tarjeta(EMPRESA, &json!({"parte_id": activa}))
            .await
            .expect("tarjeta activa");
        fidelizacion
            .ajustar(
                EMPRESA,
                &tarjeta_inactiva.id,
                &json!({"puntos": 100, "descripcion": "Carga vieja"}),
                VENDEDOR,
            )
            .await
            .expect("ajuste viejo");
        fidelizacion
            .ajustar(
                EMPRESA,
                &tarjeta_activa.id,
                &json!({"puntos": 50, "descripcion": "Carga reciente"}),
                VENDEDOR,
            )
            .await
            .expect("ajuste reciente");
        sqlx::query(
            "UPDATE orders.fidelizacion_movimientos
                SET creado_en = NOW() - INTERVAL '2 months'
              WHERE tarjeta_id = $1::uuid",
        )
        .bind(Uuid::parse_str(&tarjeta_inactiva.id).expect("uuid"))
        .execute(db.pool())
        .await
        .expect("antiguedad");

        let expiradas = fidelizacion.expirar_inactivas().await.expect("expirar");
        assert_eq!(expiradas, 1);
        let inactiva = fidelizacion
            .obtener_tarjeta(EMPRESA, &tarjeta_inactiva.id)
            .await
            .expect("tarjeta inactiva");
        assert_eq!(inactiva.puntos, 0);
        let activa = fidelizacion
            .obtener_tarjeta(EMPRESA, &tarjeta_activa.id)
            .await
            .expect("tarjeta activa");
        assert_eq!(activa.puntos, 50);
        let movimientos = fidelizacion
            .listar_movimientos(EMPRESA, &tarjeta_inactiva.id, 10)
            .await
            .expect("movimientos");
        assert!(movimientos
            .iter()
            .any(|movimiento| movimiento.tipo == "expiracion"
                && movimiento.puntos == -100
                && movimiento.saldo_tras == 0));

        // Idempotente: una segunda pasada no expira nada más.
        assert_eq!(
            fidelizacion.expirar_inactivas().await.expect("reintento"),
            0
        );

        })
        .await
}

#[tokio::test]
async fn debe_permitir_al_comprador_canjear_sus_puntos() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let fidelizacion = Fidelizacion::nueva(Arc::clone(&db));
        let parte = crear_parte(&db, EMPRESA, "Comprador canje").await;
        fidelizacion
            .guardar_programa(
                EMPRESA,
                &json!({"nombre": "Canjes del comprador", "puntos_por_unidad": 1}),
            )
            .await
            .expect("programa");
        let tarjeta = fidelizacion
            .crear_tarjeta(
                EMPRESA,
                &json!({"parte_id": parte, "codigo": "FID-COMPRA1"}),
            )
            .await
            .expect("tarjeta");
        fidelizacion
            .ajustar(
                EMPRESA,
                &tarjeta.id,
                &json!({"puntos": 300, "descripcion": "Carga inicial"}),
                VENDEDOR,
            )
            .await
            .expect("ajuste");
        fidelizacion
            .crear_recompensa(
                EMPRESA,
                &json!({"codigo": "cafe", "nombre": "Café gratis", "puntos": 250, "stock": 5}),
            )
            .await
            .expect("recompensa");
        let comando = ComandoCrear {
            cliente_parte_id: Some(parte),
            ..compra(1)
        };
        checkout.ejecutar(&comando, COMPRADOR).await.expect("orden");

        let router = router_completo(Arc::clone(&db), 10).await;
        let mut request = Request::get("/api/v2/fidelizacion/mis-recompensas");
        request = request.header("x-user-id", COMPRADOR);
        request = request.header("x-user-rol", "comprador");
        let response = router
            .clone()
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let recompensas = json_de(response).await;
        let codigos: Vec<&str> = recompensas["data"]
            .as_array()
            .expect("recompensas")
            .iter()
            .filter_map(|recompensa| recompensa["codigo"].as_str())
            .collect();
        assert!(codigos.contains(&"cafe"));

        let mut request = Request::post("/api/v2/fidelizacion/mis-canjes")
            .header("content-type", "application/json");
        request = request.header("x-user-id", COMPRADOR);
        request = request.header("x-user-rol", "comprador");
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"codigo_tarjeta": "FID-COMPRA1", "recompensa_codigo": "cafe"})
                            .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let canje = json_de(response).await;
        assert_eq!(canje["data"]["puntos"], 250);
        let tarjeta = fidelizacion
            .obtener_tarjeta(EMPRESA, &tarjeta.id)
            .await
            .expect("tarjeta");
        assert_eq!(tarjeta.puntos, 50);

        // Otro comprador no puede canjear una tarjeta ajena.
        let mut request = Request::post("/api/v2/fidelizacion/mis-canjes")
            .header("content-type", "application/json");
        request = request.header("x-user-id", Uuid::new_v4().to_string());
        request = request.header("x-user-rol", "comprador");
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"codigo_tarjeta": "FID-COMPRA1", "recompensa_codigo": "cafe"})
                            .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);

        let mut request = Request::get("/api/v2/fidelizacion/mis-recompensas");
        request = request.header("x-user-id", Uuid::new_v4().to_string());
        request = request.header("x-user-rol", "comprador");
        let response = router
            .oneshot(request.body(Body::empty()).expect("request"))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let recompensas = json_de(response).await;
        assert!(recompensas["data"]
            .as_array()
            .expect("recompensas")
            .is_empty());
    })
    .await
}

#[tokio::test]
async fn debe_purgar_los_datos_del_tenant_por_http() {
    __core_engine_en_contexto(async {

        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let mut request = Request::post("/api/v2/orders")
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"tipo_orden":"compra","items":[{"oferta_id":OFERTA,"cantidad":1}]})
                            .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let orden = json_de(response).await;
        let order_id = orden["data"]["id"].as_str().expect("order_id").to_string();

        let response = router
            .oneshot(
                Request::post("/internal/orders/tenant/purgar")
                    .header("content-type", "application/json")
                    .header("x-internal-key", "clave-interna")
                    .body(Body::from(
                        json!({
                            "empresa_id": EMPRESA,
                            "negocio_ids": [],
                            "usuario_ids": [COMPRADOR, VENDEDOR],
                        })
                        .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);

        let (direccion, comprador): (serde_json::Value, String) = sqlx::query_as(
            "SELECT direccion_envio, comprador_id::text FROM orders.orden_vista WHERE id = $1::uuid",
        )
        .bind(&order_id)
        .fetch_one(db.pool())
        .await
        .expect("orden");
        assert_eq!(direccion, json!({}));
        assert_eq!(comprador, "00000000-0000-0000-0000-000000000000");

        })
        .await
}

#[tokio::test]
async fn debe_exportar_los_datos_del_tenant_por_http() {
    __core_engine_en_contexto(async {
        use axum::body::Body;
        use axum::http::{Request, StatusCode};
        use tower::ServiceExt;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let router = router_completo(Arc::clone(&db), 10).await;

        let mut request = Request::post("/api/v2/orders")
            .header("content-type", "application/json")
            .header("idempotency-key", format!("test-{}", Uuid::new_v4()));
        for (clave, valor) in headers_comprador() {
            request = request.header(clave, valor);
        }
        let response = router
            .clone()
            .oneshot(
                request
                    .body(Body::from(
                        json!({"tipo_orden":"compra","items":[{"oferta_id":OFERTA,"cantidad":1}]})
                            .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::CREATED);
        let orden = json_de(response).await;
        let order_id = orden["data"]["id"].as_str().expect("order_id").to_string();

        let response = router
            .oneshot(
                Request::post("/internal/orders/tenant/exportar")
                    .header("content-type", "application/json")
                    .header("x-internal-key", "clave-interna")
                    .body(Body::from(
                        json!({
                            "empresa_id": EMPRESA,
                            "negocio_ids": [],
                            "usuario_ids": [COMPRADOR, VENDEDOR],
                        })
                        .to_string(),
                    ))
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let exportado = json_de(response).await;
        let ordenes = exportado["datos"]["ordenes"].as_array().expect("ordenes");
        assert!(ordenes.iter().any(|valor| valor["id"] == order_id));
    })
    .await
}

#[tokio::test]
async fn debe_comprar_desde_el_carrito_por_http_y_rechazar_stock_insuficiente() {
    __core_engine_en_contexto(async {
        use axum::http::StatusCode;
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        // El fake de inventario tiene 2 unidades disponibles.
        let router = router_completo(Arc::clone(&db), 2).await;

        let (status, carrito) = enviar_comprador(
            &router,
            "POST",
            "/api/v2/carrito/items",
            Some(json!({"oferta_id": OFERTA, "cantidad": 1})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{carrito}");
        assert_eq!(carrito["data"]["total"], "100.00");

        let (status, carrito) = enviar_comprador(
            &router,
            "POST",
            "/api/v2/carrito/items",
            Some(json!({"oferta_id": OFERTA, "cantidad": 2})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{carrito}");
        assert_eq!(carrito["data"]["items"][0]["cantidad"], 3);
        assert_eq!(carrito["data"]["total"], "300.00");

        // El checkout con cantidad 3 supera el stock (2) y responde 409 sin vaciar
        // el carrito.
        let (status, error) = enviar_comprador(
            &router,
            "POST",
            "/api/v2/orders",
            Some(json!({"tipo_orden": "compra", "usar_carrito": true})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{error}");
        assert_eq!(error["codigo"], "CONFLICTO");

        let (status, carrito) = enviar_comprador(&router, "GET", "/api/v2/carrito", None).await;
        assert_eq!(status, StatusCode::OK, "{carrito}");
        assert_eq!(carrito["data"]["items"][0]["cantidad"], 3);

        let (status, carrito) = enviar_comprador(
            &router,
            "PATCH",
            &format!("/api/v2/carrito/items/{OFERTA}"),
            Some(json!({"cantidad": 2})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{carrito}");
        assert_eq!(carrito["data"]["total"], "200.00");

        let (status, orden) = enviar_comprador(
            &router,
            "POST",
            "/api/v2/orders",
            Some(json!({"tipo_orden": "compra", "usar_carrito": true})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{orden}");
        assert_eq!(orden["data"]["items"][0]["cantidad"], 2);
        assert_eq!(orden["data"]["total_cents"], 20_000);

        let (status, carrito) = enviar_comprador(&router, "GET", "/api/v2/carrito", None).await;
        assert_eq!(status, StatusCode::OK, "{carrito}");
        assert!(carrito["data"]["items"]
            .as_array()
            .expect("items")
            .is_empty());

        // DELETE de una línea y vaciado completo del carrito.
        let (status, _) = enviar_comprador(
            &router,
            "POST",
            "/api/v2/carrito/items",
            Some(json!({"oferta_id": OFERTA, "cantidad": 1})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, carrito) = enviar_comprador(
            &router,
            "DELETE",
            &format!("/api/v2/carrito/items/{OFERTA}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{carrito}");
        assert!(carrito["data"]["items"]
            .as_array()
            .expect("items")
            .is_empty());

        let (status, _) = enviar_comprador(
            &router,
            "POST",
            "/api/v2/carrito/items",
            Some(json!({"oferta_id": OFERTA, "cantidad": 1})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, carrito) = enviar_comprador(&router, "DELETE", "/api/v2/carrito", None).await;
        assert_eq!(status, StatusCode::OK, "{carrito}");
        assert!(carrito["data"]["items"]
            .as_array()
            .expect("items")
            .is_empty());
    })
    .await
}

#[tokio::test]
async fn debe_aplicar_participacion_empresarial_manual_y_automatica_por_rotacion() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };

        let (checkout_manual, _, _) = infra_con_participacion(Arc::clone(&db), 10, Some(22));
        let manual = checkout_manual
            .ejecutar(&compra(1), COMPRADOR)
            .await
            .expect("orden manual");
        assert_eq!(manual.items[0].participacion_empresa_bps, 2_200);
        assert_eq!(manual.items[0].participacion_empresa_cents, 308);
        assert_eq!(manual.comision_cents, 168);

        // 10 unidades vendidas en los últimos 30 días → tramo 8–16 → 14 %.
        let items_previos = json!([{
            "oferta_id": "77777777-7777-4777-8777-777777777777",
            "empresa_id": EMPRESA,
            "item_id": "66666666-6666-6666-6666-666666666666",
            "item_type": "producto",
            "cantidad": 10
        }]);
        sqlx::query(
            "INSERT INTO orders.orden_vista
               (id, comprador_id, tienda_id, estado, total_cents, comision_cents, moneda,
                items_json, creado_en, tipo_orden, metodo_pago)
             VALUES (gen_random_uuid(), $1::uuid, $2::uuid, 'pagada', 100000, 0, 'NIO',
                     $3::jsonb, NOW(), 'compra', 'simulado')",
        )
        .bind(COMPRADOR)
        .bind(TIENDA)
        .bind(items_previos.to_string())
        .execute(db.pool())
        .await
        .expect("venta previa");

        let (checkout_auto, _, _) = infra_con_participacion(Arc::clone(&db), 10, None);
        let auto = checkout_auto
            .ejecutar(&compra(1), COMPRADOR)
            .await
            .expect("orden auto");
        assert_eq!(auto.items[0].participacion_empresa_bps, 1_400);
        assert_eq!(auto.items[0].participacion_empresa_cents, 196);
        assert_eq!(auto.comision_cents, 168);
    })
    .await
}

fn __core_engine_contexto_pruebas() -> orders_service::logs::ContextoCorrelacion {
    orders_service::logs::ContextoCorrelacion {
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
    orders_service::logs::ejecutar_con_contexto(__core_engine_contexto_pruebas(), futuro).await
}

#[tokio::test]
async fn debe_completar_cuatro_transiciones_concurrentes_con_pool_de_cuatro() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(url) = url() else {
            return;
        };
        provisionar(&url).await;
        let previo = std::env::var("DATABASE_POOL_MAX").ok();
        std::env::set_var("DATABASE_POOL_MAX", "4");
        let db = Arc::new(Db::conectar(&url).await.expect("db pool=4"));
        match previo {
            Some(valor) => std::env::set_var("DATABASE_POOL_MAX", valor),
            None => std::env::remove_var("DATABASE_POOL_MAX"),
        }
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let mut ids = Vec::new();
        for _ in 0..4 {
            let orden = checkout
                .ejecutar(&compra(1), COMPRADOR)
                .await
                .expect("orden");
            ids.push(orden.id);
        }
        // La cuarta orden ya está pagada para probar la transición logística.
        checkout
            .transicionar(
                &ids[3],
                "pagada",
                Some("pago_confirmado"),
                Some("test"),
                None,
            )
            .await
            .expect("orden logistica pagada");

        let inicio = std::time::Instant::now();
        let resultado = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(
                checkout.transicionar(
                    &ids[0],
                    "pagada",
                    Some("pago_confirmado"),
                    Some("pago"),
                    None
                ),
                checkout.transicionar(
                    &ids[1],
                    "cancelada",
                    Some("expirada_por_ttl"),
                    Some("sistema"),
                    None
                ),
                checkout.transicionar(
                    &ids[2],
                    "cancelada",
                    Some("stock_insuficiente"),
                    Some("inventario"),
                    None
                ),
                checkout.transicionar(
                    &ids[3],
                    "en_preparacion",
                    Some("preparando_envio"),
                    Some("logistica"),
                    None
                ),
            )
        })
        .await
        .expect("4 transiciones simultaneas no deben bloquearse con pool=4");
        let esperados = ["pagada", "cancelada", "cancelada", "en_preparacion"];
        for (indice, (vista, esperado)) in [resultado.0, resultado.1, resultado.2, resultado.3]
            .into_iter()
            .zip(esperados)
            .enumerate()
        {
            let vista =
                vista.unwrap_or_else(|error| panic!("transicion {indice}: {}", error.mensaje));
            assert_eq!(vista.estado, esperado);
        }
        assert!(
            inicio.elapsed() < std::time::Duration::from_secs(5),
            "las transiciones tardaron {:?}",
            inicio.elapsed()
        );
    })
    .await
}

#[tokio::test]
async fn no_debe_dejar_efecto_si_falla_el_registro_de_idempotencia() {
    __core_engine_en_contexto(async {
        let _guard = DB_LOCK.lock().await;
        let Some(db) = con_bd().await else { return };
        let (checkout, _, _) = infra(Arc::clone(&db), 10);
        let orden = checkout
            .ejecutar(&compra(1), COMPRADOR)
            .await
            .expect("orden");
        let consumer = PedidosConsumer::nuevo(Arc::clone(&db), Arc::clone(&checkout));
        let evento = json!({
            "event_id": Uuid::new_v4().to_string(),
            "tipo": STOCK_RESERVADO,
            "data": {"order_id": orden.id}
        });
        sqlx::raw_sql(
            "CREATE OR REPLACE FUNCTION orders.fn_test_fallar_evento_procesado()
             RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
               RAISE EXCEPTION 'fallo simulado al registrar event_id';
             END;
             $$;
             DROP TRIGGER IF EXISTS fail_evento_procesado ON orders.eventos_procesados;
             CREATE TRIGGER fail_evento_procesado
               BEFORE INSERT ON orders.eventos_procesados
               FOR EACH ROW EXECUTE FUNCTION orders.fn_test_fallar_evento_procesado();",
        )
        .execute(db.pool())
        .await
        .expect("trigger de fallo");

        let error = consumer
            .manejar(evento.clone())
            .await
            .expect_err("el registro de idempotencia debe fallar");
        assert!(
            error.contains("fallo simulado"),
            "error inesperado: {error}"
        );

        let estado: String =
            sqlx::query_scalar("SELECT estado FROM orders.orden_vista WHERE id = $1::uuid")
                .bind(Uuid::parse_str(&orden.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("estado");
        let pagos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM orders.outbox WHERE tipo = 'payment.procesado'",
        )
        .fetch_one(db.pool())
        .await
        .expect("pagos");
        sqlx::raw_sql(
            "DROP TRIGGER fail_evento_procesado ON orders.eventos_procesados;
             DROP FUNCTION orders.fn_test_fallar_evento_procesado();",
        )
        .execute(db.pool())
        .await
        .expect("limpiar trigger");

        assert_eq!(
            estado, "creada",
            "el efecto no debe confirmarse si falla la marca de idempotencia"
        );
        assert_eq!(
            pagos, 0,
            "no debe emitirse payment.procesado sin event_id registrado"
        );

        consumer
            .manejar(evento)
            .await
            .expect("reintento tras limpiar fallo");
        let estado: String =
            sqlx::query_scalar("SELECT estado FROM orders.orden_vista WHERE id = $1::uuid")
                .bind(Uuid::parse_str(&orden.id).expect("uuid"))
                .fetch_one(db.pool())
                .await
                .expect("estado final");
        assert_eq!(estado, "pagada");
    })
    .await
}
