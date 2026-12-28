//! Clientes internos para las proyecciones que ya no viven en `item.items`:
//! precio base en `pricing-service` y stock inicial en `inventory-service`.

use crate::errors::ApiError;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::time::Duration;

fn filas_de_precios(valor: &Value) -> Option<&[Value]> {
    valor
        .get("precios")
        .and_then(Value::as_array)
        .or_else(|| valor.as_array())
        .map(Vec::as_slice)
}

#[derive(Clone)]
pub struct Proyecciones {
    pricing_url: String,
    inventory_url: String,
    clave_pricing: String,
    clave_inventory: String,
    timeout: Duration,
    cliente: reqwest::Client,
}

impl Proyecciones {
    pub fn nueva(
        pricing_url: String,
        inventory_url: String,
        clave_pricing: String,
        clave_inventory: String,
        timeout_ms: u64,
    ) -> Self {
        Self {
            pricing_url: pricing_url.trim_end_matches('/').to_string(),
            inventory_url: inventory_url.trim_end_matches('/').to_string(),
            clave_pricing,
            clave_inventory,
            timeout: Duration::from_millis(timeout_ms.max(1)),
            cliente: reqwest::Client::new(),
        }
    }

    pub async fn fijar_precio(
        &self,
        empresa_id: &str,
        item_id: &str,
        precio_cents: i64,
    ) -> Result<(), ApiError> {
        let respuesta = self
            .cliente
            .put(format!(
                "{}/internal/items/{}/precio-base",
                self.pricing_url,
                urlencoding::encode(item_id)
            ))
            .header("x-internal-key", &self.clave_pricing)
            .timeout(self.timeout)
            .json(&json!({
                "empresa_id": empresa_id,
                "precio_cents": precio_cents,
            }))
            .send()
            .await
            .map_err(|_| ApiError::servicio_no_disponible("pricing-service"))?;
        if respuesta.status().is_success() {
            Ok(())
        } else {
            Err(ApiError::servicio_no_disponible("pricing-service"))
        }
    }

    /// Precio base resuelto por pricing-service; `None` si no está disponible.
    pub async fn precio(&self, empresa_id: &str, item_id: &str) -> Option<i64> {
        let respuesta = self
            .cliente
            .get(format!(
                "{}/internal/items/{}/precio",
                self.pricing_url,
                urlencoding::encode(item_id)
            ))
            .query(&[("empresa_id", empresa_id), ("cantidad", "1")])
            .header("x-internal-key", &self.clave_pricing)
            .timeout(self.timeout)
            .send()
            .await
            .ok()?;
        if !respuesta.status().is_success() {
            return None;
        }
        let valor: Value = respuesta.json().await.ok()?;
        valor.get("precio_unitario_cents").and_then(Value::as_i64)
    }

    /// Precios base de una página en una sola llamada a pricing; mapa vacío si
    /// pricing no responde. `lineas` es `(clave, item_id, sku)`.
    pub async fn precios_lote(
        &self,
        empresa_id: &str,
        lineas: &[(String, String, String)],
    ) -> HashMap<String, i64> {
        if lineas.is_empty() {
            return HashMap::new();
        }
        let payload = json!({
            "empresa_id": empresa_id,
            "lineas": lineas
                .iter()
                .map(|(clave, item_id, sku)| json!({
                    "clave": clave,
                    "item_id": item_id,
                    "sku": sku,
                    "cantidad": 1,
                }))
                .collect::<Vec<_>>(),
        });
        let respuesta = self
            .cliente
            .post(format!("{}/internal/items/precios", self.pricing_url))
            .header("x-internal-key", &self.clave_pricing)
            .timeout(self.timeout)
            .json(&payload)
            .send()
            .await;
        let Ok(respuesta) = respuesta else {
            return HashMap::new();
        };
        if !respuesta.status().is_success() {
            return HashMap::new();
        }
        let Ok(valor) = respuesta.json::<Value>().await else {
            return HashMap::new();
        };
        let Some(filas) = filas_de_precios(&valor) else {
            return HashMap::new();
        };
        let mut precios = HashMap::new();
        for fila in filas {
            let Some(clave) = fila.get("clave").and_then(Value::as_str) else {
                continue;
            };
            let Some(precio) = fila.get("precio_unitario_cents").and_then(Value::as_i64) else {
                continue;
            };
            precios.insert(clave.to_string(), precio);
        }
        precios
    }

    /// Stock disponible por SKU; mapa vacío si inventory no responde.
    pub async fn stock_lote(&self, empresa_id: &str, skus: &[String]) -> HashMap<String, i64> {
        if skus.is_empty() {
            return HashMap::new();
        }
        let respuesta = self
            .cliente
            .post(format!("{}/internal/inventario/stock", self.inventory_url))
            .header("x-internal-key", &self.clave_inventory)
            .timeout(self.timeout)
            .json(&json!({ "empresa_id": empresa_id, "skus": skus }))
            .send()
            .await;
        let Ok(respuesta) = respuesta else {
            return HashMap::new();
        };
        if !respuesta.status().is_success() {
            return HashMap::new();
        }
        let Ok(valor) = respuesta.json::<Value>().await else {
            return HashMap::new();
        };
        let Some(filas) = valor.as_array() else {
            return HashMap::new();
        };
        let mut stock = HashMap::new();
        for fila in filas {
            let Some(sku) = fila.get("sku").and_then(Value::as_str) else {
                continue;
            };
            let disponible = fila
                .get("stock")
                .or_else(|| fila.get("disponible"))
                .or_else(|| fila.get("stock_fisico"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            stock.insert(sku.to_string(), disponible);
        }
        stock
    }

    pub async fn stock_inicial(
        &self,
        empresa_id: &str,
        item_id: &str,
        sku: &str,
        cantidad: i64,
        negocio_id: Option<&str>,
    ) -> Result<(), ApiError> {
        let respuesta = self
            .cliente
            .post(format!(
                "{}/internal/inventario/stock/inicial",
                self.inventory_url
            ))
            .header("x-internal-key", &self.clave_inventory)
            .timeout(self.timeout)
            .json(&json!({
                "empresa_id": empresa_id,
                "item_id": item_id,
                "sku": sku,
                "cantidad": cantidad,
                "negocio_id": negocio_id,
            }))
            .send()
            .await
            .map_err(|_| ApiError::servicio_no_disponible("inventory-service"))?;
        if respuesta.status().is_success() {
            Ok(())
        } else {
            Err(ApiError::servicio_no_disponible("inventory-service"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::post, Router};

    async fn servidor() -> String {
        let app = Router::new()
            .route(
                "/internal/items/{id}/precio-base",
                axum::routing::put(|| async { axum::Json(json!({"ok": true})) }),
            )
            .route(
                "/internal/inventario/stock/inicial",
                post(|| async { axum::Json(json!({"ok": true})) }),
            )
            .route(
                "/internal/items/{id}/precio",
                axum::routing::get(|| async { axum::Json(json!({"precio_unitario_cents": 1200})) }),
            )
            .route(
                "/internal/items/precios",
                post(|| async {
                    axum::Json(json!({
                        "precios": [{"clave": "item", "precio_unitario_cents": 1200}]
                    }))
                }),
            )
            .route(
                "/internal/inventario/stock",
                post(|| async { axum::Json(json!([{"sku": "SKU", "stock": 5}])) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("servidor");
        });
        format!("http://{}", addr)
    }

    #[tokio::test]
    async fn debe_fijar_precio_y_stock_por_api_interna() {
        let url = servidor().await;
        let proyecciones =
            Proyecciones::nueva(url.clone(), url, "clave".into(), "clave".into(), 1000);
        proyecciones
            .fijar_precio("empresa", "item", 1000)
            .await
            .expect("precio");
        proyecciones
            .stock_inicial("empresa", "item", "SKU", 5, None)
            .await
            .expect("stock");
    }

    #[test]
    fn debe_aceptar_precios_en_objeto_o_arreglo() {
        let fila = json!({"clave": "item", "precio_unitario_cents": 1200});
        assert_eq!(
            filas_de_precios(&json!({"precios": [fila.clone()]}))
                .expect("objeto")
                .len(),
            1
        );
        assert_eq!(filas_de_precios(&json!([fila])).expect("arreglo").len(), 1);
        assert!(filas_de_precios(&json!({"otro": []})).is_none());
    }

    #[tokio::test]
    async fn debe_leer_precio_y_stock_por_api_interna() {
        let url = servidor().await;
        let proyecciones =
            Proyecciones::nueva(url.clone(), url, "clave".into(), "clave".into(), 1000);

        assert_eq!(proyecciones.precio("empresa", "item").await, Some(1200));
        let precios = proyecciones
            .precios_lote(
                "empresa",
                &[("item".to_string(), "item".to_string(), "SKU".to_string())],
            )
            .await;
        assert_eq!(precios.get("item"), Some(&1200));
        let stock = proyecciones
            .stock_lote("empresa", &["SKU".to_string()])
            .await;
        assert_eq!(stock.get("SKU"), Some(&5));
    }

    #[tokio::test]
    async fn debe_degradar_si_los_servicios_no_responden() {
        let proyecciones = Proyecciones::nueva(
            "http://127.0.0.1:9".into(),
            "http://127.0.0.1:9".into(),
            String::new(),
            String::new(),
            100,
        );
        let error = proyecciones
            .fijar_precio("empresa", "item", 1)
            .await
            .expect_err("precio");
        assert_eq!(error.codigo, "SERVICIO_NO_DISPONIBLE");
        let error = proyecciones
            .stock_inicial("empresa", "item", "SKU", 1, None)
            .await
            .expect_err("stock");
        assert_eq!(error.codigo, "SERVICIO_NO_DISPONIBLE");
    }
}
