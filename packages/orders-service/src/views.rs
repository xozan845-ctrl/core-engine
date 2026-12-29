//! `OrderView`: proyección de lectura del lado CQRS (Tabla 8).
//!
//! Lee de `orders.orden_vista` (poblada por trigger desde el event store).
//! Réplica de `order-view.repository.ts`.

use crate::db::iso_ms;
use crate::errors::ApiError;
use crate::event_store::error_db;
use crate::order_state::ItemOrden;
use serde::Serialize;
use serde_json::Value;
use sqlx::Row;
use uuid::Uuid;

const COLUMNAS: &str = "id, vendedor_id, comprador_id, parte_id, tienda_id, negocio_id, estado, total_cents, impuesto_cents, comision_cents,
              descuento_cupon_cents, cupon_codigo, moneda,
              items_json, direccion_envio, creado_en, actualizado_en,
              tipo_orden, metodo_pago, fulfillment_config,
              notas, fecha_venta,
              pagada_en, enviada_en, entregada_en, cancelada_en, devuelta_en";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct OrderView {
    pub id: String,
    pub vendedor_id: Option<String>,
    pub comprador_id: String,
    pub parte_id: Option<String>,
    pub tienda_id: String,
    pub negocio_id: Option<String>,
    pub estado: String,
    pub total_cents: i64,
    #[serde(default)]
    pub impuesto_cents: i64,
    pub comision_cents: i64,
    #[serde(default)]
    pub descuento_cupon_cents: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cupon_codigo: Option<String>,
    pub moneda: String,
    pub items: Vec<ItemOrden>,
    pub direccion_envio: Value,
    pub creado_en: String,
    pub actualizado_en: String,
    pub tipo_orden: String,
    pub metodo_pago: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pago_url: Option<String>,
    pub fulfillment_config: Value,
    #[serde(default)]
    pub notas: String,
    #[serde(default)]
    pub fecha_venta: Option<String>,
    pub pagada_en: Option<String>,
    pub enviada_en: Option<String>,
    pub entregada_en: Option<String>,
    pub cancelada_en: Option<String>,
    pub devuelta_en: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct TimelineEvento {
    pub id: i64,
    pub tipo: String,
    pub payload: Value,
    pub version: i32,
    pub creado_en: String,
}

pub struct OrderViewRepository;

impl OrderViewRepository {
    pub async fn encontrar(
        &self,
        db: &crate::db::Db,
        id: &str,
    ) -> Result<Option<OrderView>, ApiError> {
        let mut __rls_tx_1 = db.transaccion().await.map_err(error_db)?;

        if !es_uuid(id) {
            return Ok(None);
        }
        let fila = sqlx::query(&format!(
            "SELECT {COLUMNAS} FROM orders.orden_vista WHERE id = $1"
        ))
        .bind(crate::event_store::parsear_uuid(id)?)
        .fetch_optional(&mut *__rls_tx_1)
        .await
        .map_err(error_db)?;
        __rls_tx_1.commit().await.map_err(error_db)?;
        fila.as_ref().map(serializar).transpose()
    }

    pub async fn listar_de_cliente(
        &self,
        db: &crate::db::Db,
        cliente_id: &str,
        estado: Option<&str>,
    ) -> Result<Vec<OrderView>, ApiError> {
        let mut __rls_tx_2 = db.transaccion().await.map_err(error_db)?;

        let filas = sqlx::query(&format!(
            "SELECT {COLUMNAS} FROM orders.orden_vista
             WHERE comprador_id = $1 AND ($2::text IS NULL OR estado = $2)
             ORDER BY creado_en DESC LIMIT 100"
        ))
        .bind(crate::event_store::parsear_uuid(cliente_id)?)
        .bind(estado)
        .fetch_all(&mut *__rls_tx_2)
        .await
        .map_err(error_db)?;
        __rls_tx_2.commit().await.map_err(error_db)?;
        filas.iter().map(serializar).collect()
    }

    pub async fn listar_de_vendedor(
        &self,
        db: &crate::db::Db,
        vendedor_id: &str,
        estado: Option<&str>,
    ) -> Result<Vec<OrderView>, ApiError> {
        let mut __rls_tx_3 = db.transaccion().await.map_err(error_db)?;

        let filas = sqlx::query(&format!(
            "SELECT {COLUMNAS} FROM orders.orden_vista
             WHERE EXISTS (SELECT 1 FROM jsonb_array_elements(items_json) item
                           WHERE item->>'vendedor_id' = $1)
               AND ($2::text IS NULL OR estado = $2)
             ORDER BY creado_en DESC LIMIT 100"
        ))
        .bind(vendedor_id)
        .bind(estado)
        .fetch_all(&mut *__rls_tx_3)
        .await
        .map_err(error_db)?;
        __rls_tx_3.commit().await.map_err(error_db)?;
        filas.iter().map(serializar).collect()
    }

    pub async fn listar_de_tienda(
        &self,
        db: &crate::db::Db,
        tienda_id: &str,
        estado: Option<&str>,
        vendedor_id: Option<&str>,
        empresa_id: Option<&str>,
        negocio_id: Option<&str>,
    ) -> Result<Vec<OrderView>, ApiError> {
        let mut __rls_tx_4 = db.transaccion().await.map_err(error_db)?;

        let filas = sqlx::query(&format!(
            "SELECT {COLUMNAS} FROM orders.orden_vista
             WHERE EXISTS (SELECT 1 FROM jsonb_array_elements(items_json) item
                           WHERE item->>'tienda_id' = $1
                             AND ($2::text IS NULL OR item->>'empresa_id' = $2)
                             AND ($3::text IS NULL OR item->>'vendedor_id' = $3)
                             AND ($5::text IS NULL OR item->>'negocio_id' = $5))
               AND ($4::text IS NULL OR estado = $4)
             ORDER BY creado_en DESC LIMIT 100"
        ))
        .bind(tienda_id)
        .bind(empresa_id)
        .bind(vendedor_id)
        .bind(estado)
        .bind(negocio_id)
        .fetch_all(&mut *__rls_tx_4)
        .await
        .map_err(error_db)?;
        __rls_tx_4.commit().await.map_err(error_db)?;
        filas.iter().map(serializar).collect()
    }

    pub async fn listar_de_empresa(
        &self,
        db: &crate::db::Db,
        empresa_id: &str,
        estado: Option<&str>,
        tienda_id: Option<&str>,
        negocio_id: Option<&str>,
        limite: Option<i64>,
    ) -> Result<Vec<OrderView>, ApiError> {
        let mut __rls_tx_5 = db.transaccion().await.map_err(error_db)?;

        let filas = sqlx::query(&format!(
            "SELECT {COLUMNAS} FROM orders.orden_vista
             WHERE EXISTS (SELECT 1 FROM jsonb_array_elements(items_json) item
                           WHERE item->>'empresa_id' = $1
                             AND ($2::text IS NULL OR item->>'tienda_id' = $2)
                             AND ($3::text IS NULL OR item->>'negocio_id' = $3))
               AND ($4::text IS NULL OR estado = $4)
             ORDER BY creado_en DESC LIMIT $5"
        ))
        .bind(empresa_id)
        .bind(tienda_id)
        .bind(negocio_id)
        .bind(estado)
        .bind(limite.unwrap_or(100))
        .fetch_all(&mut *__rls_tx_5)
        .await
        .map_err(error_db)?;
        __rls_tx_5.commit().await.map_err(error_db)?;
        filas.iter().map(serializar).collect()
    }

    pub async fn resumen_por_negocio(
        &self,
        db: &crate::db::Db,
        empresa_id: &str,
        negocio_id: Option<&str>,
        desde: Option<&str>,
        hasta: Option<&str>,
    ) -> Result<Vec<Value>, ApiError> {
        let mut __rls_tx_6 = db.transaccion().await.map_err(error_db)?;

        let filas = sqlx::query(
            "WITH lineas AS (
               SELECT o.id AS order_id,
                      NULLIF(item->>'negocio_id', '')::uuid AS negocio_id,
                      COALESCE((item->>'cantidad')::bigint, 0) AS cantidad,
                      COALESCE((item->>'precio_unitario_cents')::bigint, 0) AS precio
                 FROM orders.orden_vista o,
                      jsonb_array_elements(o.items_json) item
                WHERE item->>'empresa_id' = $1
                  AND o.estado NOT IN ('cancelada', 'devuelta')
                  AND ($2::uuid IS NULL OR NULLIF(item->>'negocio_id', '')::uuid = $2::uuid)
                  AND ($3::timestamptz IS NULL OR o.creado_en >= $3::timestamptz)
                  AND ($4::timestamptz IS NULL OR o.creado_en <= $4::timestamptz)
             )
             SELECT l.negocio_id,
                    n.nombre AS negocio_nombre,
                    COUNT(DISTINCT l.order_id)::bigint AS ordenes,
                    COALESCE(SUM(l.cantidad * l.precio), 0)::bigint AS total_cents
               FROM lineas l
               LEFT JOIN identity.negocios n ON n.id = l.negocio_id
              GROUP BY l.negocio_id, n.nombre
              ORDER BY total_cents DESC",
        )
        .bind(empresa_id)
        .bind(negocio_id)
        .bind(desde)
        .bind(hasta)
        .fetch_all(&mut *__rls_tx_6)
        .await
        .map_err(error_db)?;
        __rls_tx_6.commit().await.map_err(error_db)?;
        filas
            .iter()
            .map(|fila| {
                Ok(serde_json::json!({
                    "negocio_id": fila.try_get::<Option<Uuid>, _>("negocio_id").map_err(error_db)?,
                    "negocio_nombre": fila.try_get::<Option<String>, _>("negocio_nombre").map_err(error_db)?,
                    "ordenes": fila.try_get::<i64, _>("ordenes").map_err(error_db)?,
                    "total_cents": fila.try_get::<i64, _>("total_cents").map_err(error_db)?,
                }))
            })
            .collect()
    }

    /// Resumen operativo de la empresa para el Inicio. Ignora el negocio activo
    /// de la sesión: el ámbito empresa es el valor por defecto y `negocio_id`
    /// solo se aplica si el cliente lo pide explícitamente.
    pub async fn resumen_inicio_empresa(
        &self,
        db: &crate::db::Db,
        empresa_id: &str,
        negocio_id: Option<&str>,
        desde: Option<&str>,
        hasta: Option<&str>,
    ) -> Result<Value, ApiError> {
        let mut tx = db.transaccion().await.map_err(error_db)?;
        let estados = sqlx::query(
            "WITH lineas AS (
               SELECT o.id AS order_id,
                      o.estado,
                      o.comprador_id::text AS comprador_id,
                      o.creado_en,
                      COALESCE(
                        NULLIF((item->>'total_linea_cents')::bigint, 0),
                        GREATEST(
                          COALESCE((item->>'cantidad')::bigint, 0)
                            * COALESCE((item->>'precio_unitario_cents')::bigint, 0)
                            - COALESCE((item->>'descuento_cents')::bigint, 0)
                            - COALESCE((item->>'descuento_cupon_cents')::bigint, 0),
                          0
                        )
                      )::bigint AS total_linea_cents
                 FROM orders.orden_vista o,
                      jsonb_array_elements(o.items_json) item
                WHERE item->>'empresa_id' = $1
                  AND o.tipo_orden = 'compra'
                  AND ($2::uuid IS NULL OR NULLIF(item->>'negocio_id', '')::uuid = $2::uuid)
                  AND ($3::timestamptz IS NULL OR o.creado_en >= $3::timestamptz)
                  AND ($4::timestamptz IS NULL OR o.creado_en <= $4::timestamptz)
             ),
             ordenes AS (
               SELECT order_id,
                      MIN(estado) AS estado,
                      MAX(comprador_id) AS comprador_id,
                      MIN(creado_en) AS creado_en,
                      COALESCE(SUM(total_linea_cents), 0)::bigint AS total_cents
                 FROM lineas
                GROUP BY order_id
             )
             SELECT estado,
                    COUNT(*)::bigint AS ordenes,
                    COALESCE(SUM(total_cents), 0)::bigint AS total_cents
               FROM ordenes
              GROUP BY estado
              ORDER BY estado",
        )
        .bind(empresa_id)
        .bind(negocio_id)
        .bind(desde)
        .bind(hasta)
        .fetch_all(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;

        let mut pedidos = 0i64;
        let mut pedidos_cobrados = 0i64;
        let mut pedidos_por_confirmar = 0i64;
        let mut pedidos_cancelados = 0i64;
        let mut pedidos_devueltos = 0i64;
        let mut ventas_cobradas = 0i64;
        let mut ventas_creadas = 0i64;
        let mut por_estado = Vec::with_capacity(estados.len());
        for fila in &estados {
            let estado: String = fila.try_get("estado").map_err(error_db)?;
            let ordenes: i64 = fila.try_get("ordenes").map_err(error_db)?;
            let total: i64 = fila.try_get("total_cents").map_err(error_db)?;
            pedidos += ordenes;
            ventas_creadas += total;
            match estado.as_str() {
                "pagada" | "en_preparacion" | "enviada" | "entregada" => {
                    pedidos_cobrados += ordenes;
                    ventas_cobradas += total;
                }
                "creada" | "pendiente" => pedidos_por_confirmar += ordenes,
                "cancelada" => pedidos_cancelados += ordenes,
                "devuelta" => pedidos_devueltos += ordenes,
                _ => {}
            }
            por_estado.push(serde_json::json!({
                "estado": estado,
                "ordenes": ordenes,
                "total_cents": total,
            }));
        }

        let mut tx = db.transaccion().await.map_err(error_db)?;
        let clientes_unicos: i64 = sqlx::query_scalar(
            "WITH lineas AS (
               SELECT o.id AS order_id, o.estado, o.comprador_id::text AS comprador_id
                 FROM orders.orden_vista o,
                      jsonb_array_elements(o.items_json) item
                WHERE item->>'empresa_id' = $1
                  AND o.tipo_orden = 'compra'
                  AND ($2::uuid IS NULL OR NULLIF(item->>'negocio_id', '')::uuid = $2::uuid)
                  AND ($3::timestamptz IS NULL OR o.creado_en >= $3::timestamptz)
                  AND ($4::timestamptz IS NULL OR o.creado_en <= $4::timestamptz)
             ),
             ordenes AS (
               SELECT order_id, MIN(estado) AS estado, MAX(comprador_id) AS comprador_id
                 FROM lineas GROUP BY order_id
             )
             SELECT COUNT(DISTINCT comprador_id)::bigint
               FROM ordenes
              WHERE comprador_id IS NOT NULL
                AND estado NOT IN ('cancelada', 'devuelta')",
        )
        .bind(empresa_id)
        .bind(negocio_id)
        .bind(desde)
        .bind(hasta)
        .fetch_one(&mut *tx)
        .await
        .map_err(error_db)?;

        let serie = sqlx::query(
            "WITH lineas AS (
               SELECT o.id AS order_id,
                      o.estado,
                      o.creado_en,
                      COALESCE(
                        NULLIF((item->>'total_linea_cents')::bigint, 0),
                        GREATEST(
                          COALESCE((item->>'cantidad')::bigint, 0)
                            * COALESCE((item->>'precio_unitario_cents')::bigint, 0)
                            - COALESCE((item->>'descuento_cents')::bigint, 0)
                            - COALESCE((item->>'descuento_cupon_cents')::bigint, 0),
                          0
                        )
                      )::bigint AS total_linea_cents
                 FROM orders.orden_vista o,
                      jsonb_array_elements(o.items_json) item
                WHERE item->>'empresa_id' = $1
                  AND o.tipo_orden = 'compra'
                  AND ($2::uuid IS NULL OR NULLIF(item->>'negocio_id', '')::uuid = $2::uuid)
                  AND ($3::timestamptz IS NULL OR o.creado_en >= $3::timestamptz)
                  AND ($4::timestamptz IS NULL OR o.creado_en <= $4::timestamptz)
             ),
             ordenes AS (
               SELECT order_id,
                      MIN(estado) AS estado,
                      MIN(creado_en) AS creado_en,
                      COALESCE(SUM(total_linea_cents), 0)::bigint AS total_cents
                 FROM lineas
                GROUP BY order_id
             )
             SELECT TO_CHAR(creado_en AT TIME ZONE 'America/Managua', 'YYYY-MM-DD') AS fecha,
                    COUNT(*)::bigint AS ordenes,
                    COALESCE(SUM(CASE
                      WHEN estado IN ('pagada', 'en_preparacion', 'enviada', 'entregada')
                      THEN total_cents ELSE 0 END), 0)::bigint AS ventas_cents,
                    COALESCE(SUM(CASE
                      WHEN estado IN ('creada', 'pendiente') THEN 1 ELSE 0 END), 0)::bigint
                      AS por_confirmar
               FROM ordenes
              GROUP BY 1
              ORDER BY 1",
        )
        .bind(empresa_id)
        .bind(negocio_id)
        .bind(desde)
        .bind(hasta)
        .fetch_all(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;
        let serie_diaria = serie
            .iter()
            .map(|fila| {
                Ok(serde_json::json!({
                    "fecha": fila.try_get::<String, _>("fecha").map_err(error_db)?,
                    "ordenes": fila.try_get::<i64, _>("ordenes").map_err(error_db)?,
                    "ventas_cents": fila.try_get::<i64, _>("ventas_cents").map_err(error_db)?,
                    "por_confirmar": fila.try_get::<i64, _>("por_confirmar").map_err(error_db)?,
                }))
            })
            .collect::<Result<Vec<_>, ApiError>>()?;

        Ok(serde_json::json!({
            "empresa_id": empresa_id,
            "negocio_id": negocio_id,
            "desde": desde,
            "hasta": hasta,
            "actualizado_en": chrono::Utc::now().to_rfc3339(),
            "totales": {
                "pedidos": pedidos,
                "pedidos_cobrados": pedidos_cobrados,
                "pedidos_por_confirmar": pedidos_por_confirmar,
                "pedidos_cancelados": pedidos_cancelados,
                "pedidos_devueltos": pedidos_devueltos,
                "ventas_cobradas_cents": ventas_cobradas,
                "ventas_creadas_cents": ventas_creadas,
                "ticket_promedio_cents": if pedidos_cobrados > 0 {
                    ventas_cobradas / pedidos_cobrados
                } else {
                    0
                },
                "clientes_unicos": clientes_unicos,
            },
            "por_estado": por_estado,
            "serie_diaria": serie_diaria,
        }))
    }

    pub async fn listar_todo(
        &self,
        db: &crate::db::Db,
        estado: Option<&str>,
        limite: Option<i64>,
    ) -> Result<Vec<OrderView>, ApiError> {
        let mut __rls_tx_7 = db.transaccion().await.map_err(error_db)?;

        let filas = sqlx::query(&format!(
            "SELECT {COLUMNAS} FROM orders.orden_vista
             WHERE ($1::text IS NULL OR estado = $1)
             ORDER BY creado_en DESC LIMIT $2"
        ))
        .bind(estado)
        .bind(limite.unwrap_or(200))
        .fetch_all(&mut *__rls_tx_7)
        .await
        .map_err(error_db)?;
        __rls_tx_7.commit().await.map_err(error_db)?;
        filas.iter().map(serializar).collect()
    }

    pub async fn obtener_timeline(
        &self,
        db: &crate::db::Db,
        order_id: &str,
    ) -> Result<Vec<TimelineEvento>, ApiError> {
        let mut __rls_tx_8 = db.transaccion().await.map_err(error_db)?;

        let filas = sqlx::query(
            "SELECT id, tipo, payload, version, creado_en
             FROM orders.orden_timeline WHERE order_id = $1 ORDER BY version",
        )
        .bind(crate::event_store::parsear_uuid(order_id)?)
        .fetch_all(&mut *__rls_tx_8)
        .await
        .map_err(error_db)?;
        __rls_tx_8.commit().await.map_err(error_db)?;
        Ok(filas
            .iter()
            .map(|fila| TimelineEvento {
                id: fila.try_get("id").unwrap_or_default(),
                tipo: fila.try_get("tipo").unwrap_or_default(),
                payload: fila.try_get("payload").unwrap_or(Value::Null),
                version: fila.try_get("version").unwrap_or_default(),
                creado_en: fila.try_get("creado_en").map(iso_ms).unwrap_or_default(),
            })
            .collect())
    }
}

pub fn serializar(fila: &sqlx::postgres::PgRow) -> Result<OrderView, ApiError> {
    let items_json: Value = fila.try_get("items_json").map_err(error_db)?;
    let items: Vec<ItemOrden> = serde_json::from_value(items_json).unwrap_or_default();
    Ok(OrderView {
        id: crate::db::uuid_texto(fila, "id").map_err(error_db)?,
        vendedor_id: crate::db::uuid_opcional(fila, "vendedor_id").map_err(error_db)?,
        comprador_id: crate::db::uuid_texto(fila, "comprador_id").map_err(error_db)?,
        parte_id: crate::db::uuid_opcional(fila, "parte_id").map_err(error_db)?,
        tienda_id: crate::db::uuid_texto(fila, "tienda_id").map_err(error_db)?,
        negocio_id: crate::db::uuid_opcional(fila, "negocio_id").map_err(error_db)?,
        estado: fila.try_get("estado").map_err(error_db)?,
        total_cents: i64::from(fila.try_get::<i32, _>("total_cents").map_err(error_db)?),
        impuesto_cents: i64::from(fila.try_get::<i32, _>("impuesto_cents").unwrap_or(0)),
        comision_cents: i64::from(fila.try_get::<i32, _>("comision_cents").map_err(error_db)?),
        descuento_cupon_cents: i64::from(
            fila.try_get::<i32, _>("descuento_cupon_cents").unwrap_or(0),
        ),
        cupon_codigo: fila
            .try_get::<Option<String>, _>("cupon_codigo")
            .ok()
            .flatten(),
        moneda: fila.try_get("moneda").map_err(error_db)?,
        items,
        direccion_envio: fila
            .try_get::<Option<Value>, _>("direccion_envio")
            .map_err(error_db)?
            .unwrap_or(Value::Null),
        creado_en: fila.try_get("creado_en").map(iso_ms).map_err(error_db)?,
        actualizado_en: fila
            .try_get("actualizado_en")
            .map(iso_ms)
            .map_err(error_db)?,
        tipo_orden: fila.try_get("tipo_orden").map_err(error_db)?,
        metodo_pago: fila.try_get("metodo_pago").map_err(error_db)?,
        pago_url: None,
        fulfillment_config: fila
            .try_get("fulfillment_config")
            .unwrap_or(Value::Object(Default::default())),
        notas: fila.try_get("notas").unwrap_or_default(),
        fecha_venta: fila
            .try_get::<Option<chrono::NaiveDate>, _>("fecha_venta")
            .ok()
            .flatten()
            .map(|fecha| fecha.format("%Y-%m-%d").to_string()),
        pagada_en: fila.try_get("pagada_en").ok().map(iso_ms),
        enviada_en: fila.try_get("enviada_en").ok().map(iso_ms),
        entregada_en: fila.try_get("entregada_en").ok().map(iso_ms),
        cancelada_en: fila.try_get("cancelada_en").ok().map(iso_ms),
        devuelta_en: fila.try_get("devuelta_en").ok().map(iso_ms),
    })
}

pub fn es_uuid(valor: &str) -> bool {
    let bytes = valor.as_bytes();
    valor.len() == 36
        && bytes.iter().enumerate().all(|(indice, byte)| match indice {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_reconocer_uuids_canonicos() {
        assert!(es_uuid("123e4567-e89b-12d3-a456-426614174000"));
        assert!(!es_uuid("123e4567-e89b-12d3-a456"));
        assert!(!es_uuid("123e4567-e89b-12d3-a456-42661417400z"));
    }

    #[test]
    fn debe_serializar_una_vista_de_prueba() {
        let vista = OrderView {
            id: "o-1".into(),
            vendedor_id: Some("v-1".into()),
            comprador_id: "c-1".into(),
            parte_id: None,
            tienda_id: "t-1".into(),
            negocio_id: None,
            estado: "creada".into(),
            total_cents: 100,
            impuesto_cents: 0,
            comision_cents: 12,
            descuento_cupon_cents: 0,
            cupon_codigo: None,
            moneda: "NIO".into(),
            items: Vec::new(),
            direccion_envio: Value::Null,
            creado_en: "2026-01-01T00:00:00.000Z".into(),
            actualizado_en: "2026-01-01T00:00:00.000Z".into(),
            tipo_orden: "compra".into(),
            metodo_pago: "simulado".into(),
            pago_url: None,
            fulfillment_config: Value::Object(Default::default()),
            notas: String::new(),
            fecha_venta: None,
            pagada_en: None,
            enviada_en: None,
            entregada_en: None,
            cancelada_en: None,
            devuelta_en: None,
        };
        let json = serde_json::to_value(vista).expect("json");
        assert_eq!(json["parte_id"], Value::Null);
        assert_eq!(json["fulfillment_config"], serde_json::json!({}));
    }
}
