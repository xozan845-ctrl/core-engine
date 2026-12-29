//! Cliente interno de `orders-service` (REST, `x-internal-key` y timeout).
//!
//! Réplica de `consultarOrden` y `avanzarEstadoOrden` del
//! `EnviosService` TypeScript.

use crate::errors::ApiError;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct OrdenItemExterna {
    #[serde(default)]
    pub empresa_id: String,
    #[serde(default)]
    pub negocio_id: Option<String>,
    pub sku: String,
    pub cantidad: i64,
    pub producto_nombre: String,
    #[serde(default)]
    pub precio_unitario_cents: i64,
    #[serde(default)]
    pub fulfillment: Option<String>,
    #[serde(default)]
    pub vendedor_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct OrdenExterna {
    pub id: String,
    pub comprador_id: String,
    #[serde(default)]
    pub parte_id: Option<String>,
    #[serde(default)]
    pub items: Vec<OrdenItemExterna>,
    /// Compatibilidad con el contrato TS histórico: la vista real de orders
    /// expone `total_cents` y `moneda`, no `total`. Deserializar sin él no
    /// debe romper la transición.
    #[serde(default)]
    pub total: String,
    pub total_cents: i64,
    pub estado: String,
}

#[derive(Debug, Deserialize)]
struct ErrorOrden {
    codigo: Option<String>,
    mensaje: Option<String>,
}

/// Operaciones internas de pedidos usadas por logística.
#[async_trait]
pub trait Orders: Send + Sync {
    /// `Ok(None)` cuando la orden no existe o orders no está disponible
    /// (mismo comportamiento que `consultarOrden`).
    async fn consultar(&self, order_id: &str) -> Result<Option<OrdenExterna>, ()>;

    /// Transición de estado; propaga el código y mensaje de orders.
    async fn avanzar(
        &self,
        order_id: &str,
        estado: &str,
        motivo: Option<&str>,
        actor: Option<&str>,
    ) -> Result<OrdenExterna, ApiError>;
}

pub struct OrdersHttp {
    url: String,
    clave: String,
    timeout: Duration,
}

impl OrdersHttp {
    pub fn nueva(url: String, clave: Option<String>, timeout_ms: u64) -> Self {
        Self {
            url: url.trim_end_matches('/').to_string(),
            clave: clave.unwrap_or_default(),
            timeout: Duration::from_millis(timeout_ms),
        }
    }

    fn cliente(&self) -> Result<reqwest::Client, ()> {
        reqwest::Client::builder()
            .timeout(self.timeout)
            .build()
            .map_err(|_| ())
    }
}

#[async_trait]
impl Orders for OrdersHttp {
    async fn consultar(&self, order_id: &str) -> Result<Option<OrdenExterna>, ()> {
        let cliente = self.cliente()?;
        let respuesta = cliente
            .get(format!(
                "{}/internal/orders/{}",
                self.url,
                urlencoding::encode(order_id)
            ))
            .header("x-internal-key", &self.clave)
            .send()
            .await
            .map_err(|_| ())?;
        if respuesta.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !respuesta.status().is_success() {
            return Err(());
        }
        respuesta
            .json::<OrdenExterna>()
            .await
            .map(Some)
            .map_err(|_| ())
    }

    async fn avanzar(
        &self,
        order_id: &str,
        estado: &str,
        motivo: Option<&str>,
        actor: Option<&str>,
    ) -> Result<OrdenExterna, ApiError> {
        let mut query = format!("estado={}", urlencoding::encode(estado));
        if let Some(motivo) = motivo {
            query.push_str(&format!("&motivo={}", urlencoding::encode(motivo)));
        }
        if let Some(actor) = actor {
            query.push_str(&format!("&actor={}", urlencoding::encode(actor)));
        }
        let url = format!(
            "{}/internal/orders/{}/transicion?{query}",
            self.url,
            urlencoding::encode(order_id)
        );

        let cliente = self
            .cliente()
            .map_err(|_| ApiError::servicio_no_disponible("orders-service"))?;
        let respuesta = cliente
            .post(url)
            .header("x-internal-key", &self.clave)
            .send()
            .await
            .map_err(|_| ApiError::servicio_no_disponible("orders-service"))?;

        if !respuesta.status().is_success() {
            let cuerpo = respuesta.json::<ErrorOrden>().await.unwrap_or(ErrorOrden {
                codigo: None,
                mensaje: None,
            });
            return Err(ApiError::dominio(
                cuerpo
                    .codigo
                    .unwrap_or_else(|| "TRANSICION_FALLIDA".to_string()),
                cuerpo
                    .mensaje
                    .unwrap_or_else(|| "La transicion de estado fue rechazada.".to_string()),
            ));
        }

        respuesta.json::<OrdenExterna>().await.map_err(|_| {
            ApiError::dominio(
                "TRANSICION_FALLIDA",
                "La transicion de estado fue rechazada.",
            )
        })
    }
}

/// Implementación para tests: orders no disponible.
pub struct OrdersNoDisponible;

#[async_trait]
impl Orders for OrdersNoDisponible {
    async fn consultar(&self, _order_id: &str) -> Result<Option<OrdenExterna>, ()> {
        Ok(None)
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

/// Verificación de evidencia POD contra `storage-service` (R-AR-2, lectura idempotente).
#[async_trait]
pub trait Storage: Send + Sync {
    /// `Ok(true)` si el objeto existe, está activo y pertenece al tenant.
    async fn objeto_activo(&self, tenant_id: &str, objeto_id: &str) -> Result<bool, ()>;
}

pub struct StorageHttp {
    url: String,
    clave: String,
    timeout: Duration,
}

impl StorageHttp {
    pub fn nueva(url: String, clave: Option<String>, timeout_ms: u64) -> Self {
        Self {
            url: url.trim_end_matches('/').to_string(),
            clave: clave.unwrap_or_default(),
            timeout: Duration::from_millis(timeout_ms),
        }
    }
}

#[async_trait]
impl Storage for StorageHttp {
    async fn objeto_activo(&self, tenant_id: &str, objeto_id: &str) -> Result<bool, ()> {
        let cliente = reqwest::Client::builder()
            .timeout(self.timeout)
            .build()
            .map_err(|_| ())?;
        let url = format!(
            "{}/internal/storage/objetos/{}?tenant_id={}",
            self.url,
            urlencoding::encode(objeto_id),
            urlencoding::encode(tenant_id)
        );
        let respuesta = cliente
            .get(url)
            .header("x-internal-key", &self.clave)
            .send()
            .await
            .map_err(|_| ())?;
        if respuesta.status().as_u16() == 404 {
            return Ok(false);
        }
        if !respuesta.status().is_success() {
            return Err(());
        }
        let objeto: serde_json::Value = respuesta.json().await.map_err(|_| ())?;
        Ok(
            objeto.get("id").and_then(serde_json::Value::as_str) == Some(objeto_id)
                && objeto.get("tenant_id").and_then(serde_json::Value::as_str) == Some(tenant_id)
                && objeto.get("estado").and_then(serde_json::Value::as_str) == Some("activo"),
        )
    }
}

/// Implementación para pruebas unitarias y workers sin almacenamiento.
pub struct StorageNoValida;

#[async_trait]
impl Storage for StorageNoValida {
    async fn objeto_activo(&self, _: &str, _: &str) -> Result<bool, ()> {
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn debe_degradar_consultar_y_avanzar_sin_orders() {
        let cliente = OrdersNoDisponible;
        assert_eq!(cliente.consultar("o-1").await, Ok(None));
        let error = cliente
            .avanzar("o-1", "enviada", None, None)
            .await
            .expect_err("503");
        assert_eq!(error.codigo, "SERVICIO_NO_DISPONIBLE");
        assert_eq!(error.status, axum::http::StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn debe_deserializar_la_vista_real_de_orders_sin_total() {
        // `OrderView` de orders-service no serializa `total`; exigirlo hacía
        // que una transición exitosa se reportara como TRANSICION_FALLIDA.
        let orden: OrdenExterna = serde_json::from_value(serde_json::json!({
            "id": "o-1",
            "vendedor_id": "v-1",
            "comprador_id": "c-1",
            "parte_id": null,
            "tienda_id": "t-1",
            "estado": "en_preparacion",
            "total_cents": 115000,
            "comision_cents": 13800,
            "moneda": "NIO",
            "items": [{
                "empresa_id": "e-1",
                "sku": "SKU-1",
                "cantidad": 1,
                "producto_nombre": "Cafe",
                "precio_unitario_cents": 115000
            }],
            "creado_en": "2026-11-14T00:00:00.000Z",
            "actualizado_en": "2026-11-14T00:00:00.000Z",
            "tipo_orden": "compra",
            "metodo_pago": "simulado"
        }))
        .expect("vista de orders");
        assert_eq!(orden.estado, "en_preparacion");
        assert_eq!(orden.total, "");
        assert_eq!(orden.total_cents, 115000);
    }

    #[test]
    fn debe_deserializar_los_items_internos_de_la_orden() {
        let orden: OrdenExterna = serde_json::from_value(serde_json::json!({
            "id": "o-1",
            "comprador_id": "c-1",
            "parte_id": null,
            "items": [{
                "empresa_id": "e-1",
                "sku": "SKU-1",
                "cantidad": 2,
                "producto_nombre": "Cafe",
                "precio_unitario_cents": 1500
            }],
            "total": "30.00",
            "total_cents": 3000,
            "estado": "pagada"
        }))
        .expect("orden");
        assert_eq!(orden.items[0].precio_unitario_cents, 1500);
        assert_eq!(orden.parte_id, None);
    }

    #[tokio::test]
    async fn debe_marcar_storage_inalcanzable_como_error() {
        let storage = StorageHttp::nueva("http://127.0.0.1:1".to_string(), Some("k".into()), 200);
        assert!(storage.objeto_activo("t-1", "obj-1").await.is_err());
        assert!(StorageNoValida.objeto_activo("t-1", "obj-1").await.unwrap());
    }
}
