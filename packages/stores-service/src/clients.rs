//! Clientes de los servicios internos que `stores-service` necesita.
//!
//! - `identity-service`: herencia visual (empresa y plataforma) con caché TTL y
//!   degradación a defaults si no responde (R-AR-7/R-RB-4).
//! - `storage-service`: metadata de un objeto para validar logo, fondos,
//!   pósteres e imagen SEO.
//! - `item-service`: item unificado antes de publicar una oferta.

#![allow(clippy::items_after_test_module)]

use crate::errors::ApiError;
use crate::ofertas::Money;
use async_trait::async_trait;
use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Respuesta cruda de los endpoints de tema de identity.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TemaHerenciaCruda {
    pub plantilla_override: Value,
    pub tema_override: Value,
}

impl TemaHerenciaCruda {
    fn desde_json(valor: Value) -> Self {
        let mut mapa = match valor {
            Value::Object(mapa) => mapa,
            _ => Map::new(),
        };
        Self {
            plantilla_override: mapa.remove("plantilla_override").unwrap_or(Value::Null),
            tema_override: mapa.remove("tema_override").unwrap_or(Value::Null),
        }
    }
}

#[async_trait]
pub trait TemasIdentity: Send + Sync {
    /// Nunca falla: identity caído degrada a "sin herencia".
    async fn obtener_empresa(&self, empresa_id: &str) -> TemaHerenciaCruda;
    async fn obtener_plataforma(&self) -> TemaHerenciaCruda;
}

pub struct TemasIdentityHttp {
    url: String,
    clave: String,
    ttl: Duration,
    cache: Mutex<HashMap<String, (Instant, TemaHerenciaCruda)>>,
}

impl TemasIdentityHttp {
    pub fn nueva(url: String, clave: Option<String>, ttl_ms: u64) -> Self {
        Self {
            url,
            clave: clave.unwrap_or_default(),
            ttl: Duration::from_millis(ttl_ms.max(1)),
            cache: Mutex::new(HashMap::new()),
        }
    }

    async fn obtener(&self, clave: &str, url: String) -> TemaHerenciaCruda {
        let ahora = Instant::now();
        if let Ok(cache) = self.cache.lock() {
            if let Some((expira, valor)) = cache.get(clave) {
                if *expira > ahora {
                    return valor.clone();
                }
            }
        }

        let mut valor = TemaHerenciaCruda::default();
        let cliente = reqwest::Client::builder()
            .timeout(Duration::from_millis(2000))
            .build();
        if let Ok(cliente) = cliente {
            if let Ok(respuesta) = cliente
                .get(&url)
                .header("x-internal-key", &self.clave)
                .send()
                .await
            {
                if respuesta.status().is_success() {
                    if let Ok(datos) = respuesta.json::<Value>().await {
                        valor = TemaHerenciaCruda::desde_json(datos);
                    }
                }
            }
        }

        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() > 500 {
                cache.clear();
            }
            cache.insert(clave.to_string(), (ahora + self.ttl, valor.clone()));
        }
        valor
    }
}

#[async_trait]
impl TemasIdentity for TemasIdentityHttp {
    async fn obtener_empresa(&self, empresa_id: &str) -> TemaHerenciaCruda {
        self.obtener(
            &format!("empresa:{empresa_id}"),
            format!(
                "{}/internal/empresas/{}/tema",
                self.url,
                urlencoding::encode(empresa_id)
            ),
        )
        .await
    }

    async fn obtener_plataforma(&self) -> TemaHerenciaCruda {
        self.obtener(
            "plataforma",
            format!("{}/internal/configuracion-sitio/tema", self.url),
        )
        .await
    }
}

/// Implementación para tests y estado sin infraestructura.
pub struct TemasSinHerencia;

#[async_trait]
impl TemasIdentity for TemasSinHerencia {
    async fn obtener_empresa(&self, _empresa_id: &str) -> TemaHerenciaCruda {
        TemaHerenciaCruda::default()
    }
    async fn obtener_plataforma(&self) -> TemaHerenciaCruda {
        TemaHerenciaCruda::default()
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ObjetoExterno {
    pub id: String,
    pub tenant_id: String,
    pub estado: String,
    pub publico: bool,
    pub content_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsultaObjeto {
    Encontrado(ObjetoExterno),
    NoEncontrado,
    NoDisponible,
}

#[async_trait]
pub trait ObjetosStorage: Send + Sync {
    async fn objeto(&self, tenant_id: &str, objeto_id: &str) -> ConsultaObjeto;
}

pub struct ObjetosStorageHttp {
    url: String,
    clave: String,
    timeout: Duration,
}

impl ObjetosStorageHttp {
    pub fn nueva(url: String, clave: Option<String>, timeout_ms: u64) -> Self {
        Self {
            url,
            clave: clave.unwrap_or_default(),
            timeout: Duration::from_millis(timeout_ms),
        }
    }
}

#[async_trait]
impl ObjetosStorage for ObjetosStorageHttp {
    async fn objeto(&self, tenant_id: &str, objeto_id: &str) -> ConsultaObjeto {
        let cliente = match reqwest::Client::builder().timeout(self.timeout).build() {
            Ok(cliente) => cliente,
            Err(_) => return ConsultaObjeto::NoDisponible,
        };
        let url = format!(
            "{}/internal/storage/objetos/{}?tenant_id={}",
            self.url,
            urlencoding::encode(objeto_id),
            urlencoding::encode(tenant_id)
        );
        let respuesta = match cliente
            .get(url)
            .header("x-internal-key", &self.clave)
            .send()
            .await
        {
            Ok(respuesta) => respuesta,
            Err(_) => return ConsultaObjeto::NoDisponible,
        };
        if respuesta.status() == reqwest::StatusCode::NOT_FOUND {
            return ConsultaObjeto::NoEncontrado;
        }
        if !respuesta.status().is_success() {
            return ConsultaObjeto::NoDisponible;
        }
        match respuesta.json::<ObjetoExterno>().await {
            Ok(objeto) => ConsultaObjeto::Encontrado(objeto),
            Err(_) => ConsultaObjeto::NoDisponible,
        }
    }
}

/// Implementación para tests sin storage.
pub struct StorageSinConexion;

#[async_trait]
impl ObjetosStorage for StorageSinConexion {
    async fn objeto(&self, _tenant_id: &str, _objeto_id: &str) -> ConsultaObjeto {
        ConsultaObjeto::NoDisponible
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct ItemExterno {
    pub item_id: String,
    pub empresa_id: String,
    #[serde(default)]
    pub negocio_id: Option<String>,
    pub tipo: String,
    pub codigo: String,
    pub nombre: String,
    pub precio: String,
    pub stock: Option<i64>,
    pub track_inventory: bool,
    #[serde(default)]
    pub duration_minutes: Option<i64>,
    #[serde(default)]
    pub atributos: Value,
    pub estado: String,
}

#[async_trait]
pub trait Catalogo: Send + Sync {
    /// `None` ante cualquier fallo, igual que el `fetch` original.
    async fn item(&self, item_id: &str) -> Option<ItemExterno>;

    /// Productos activos del negocio listos para publicar como ofertas.
    /// Por defecto no disponible (tests/implementaciones mínimas).
    async fn productos_activos(
        &self,
        _empresa_id: &str,
        _negocio_id: Option<&str>,
    ) -> Option<Vec<ItemExterno>> {
        None
    }
}

pub struct CatalogoHttp {
    item_url: String,
    pricing_url: String,
    inventory_url: String,
    clave_item: String,
    clave_pricing: String,
    clave_inventory: String,
    timeout: Duration,
}

#[derive(Debug, Deserialize)]
struct ItemV2 {
    item_id: String,
    empresa_id: String,
    #[serde(default)]
    negocio_id: Option<String>,
    tipo: String,
    codigo: String,
    nombre: String,
    #[serde(default)]
    track_inventory: bool,
    #[serde(default)]
    duration_minutes: Option<i64>,
    #[serde(default)]
    atributos: Value,
    estado: String,
}

#[derive(Debug, Deserialize)]
struct PrecioV2 {
    precio_unitario_cents: i64,
}

#[derive(Debug, Deserialize)]
struct StockV2 {
    sku: String,
    #[serde(default)]
    stock: i64,
}

impl CatalogoHttp {
    pub fn nueva(
        item_url: String,
        pricing_url: String,
        inventory_url: String,
        clave_item: Option<String>,
        clave_pricing: Option<String>,
        clave_inventory: Option<String>,
        timeout_ms: u64,
    ) -> Self {
        Self {
            item_url,
            pricing_url,
            inventory_url,
            clave_item: clave_item.unwrap_or_default(),
            clave_pricing: clave_pricing.unwrap_or_default(),
            clave_inventory: clave_inventory.unwrap_or_default(),
            timeout: Duration::from_millis(timeout_ms),
        }
    }

    async fn stock(&self, empresa_id: &str, sku: &str) -> Option<Option<i64>> {
        let respuesta = self
            .cliente()
            .post(format!("{}/internal/inventario/stock", self.inventory_url))
            .header("x-internal-key", &self.clave_inventory)
            .json(&serde_json::json!({
                "empresa_id": empresa_id,
                "skus": [sku],
            }))
            .send()
            .await
            .ok()?;
        if !respuesta.status().is_success() {
            return None;
        }
        let lineas = respuesta.json::<Vec<StockV2>>().await.ok()?;
        Some(
            lineas
                .into_iter()
                .find(|linea| linea.sku.eq_ignore_ascii_case(sku))
                .map(|linea| linea.stock),
        )
    }

    fn cliente(&self) -> reqwest::Client {
        reqwest::Client::builder()
            .timeout(self.timeout)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    }
}

#[async_trait]
impl Catalogo for CatalogoHttp {
    async fn item(&self, item_id: &str) -> Option<ItemExterno> {
        let cliente = self.cliente();
        let respuesta = cliente
            .get(format!(
                "{}/internal/v2/items/{}",
                self.item_url,
                urlencoding::encode(item_id)
            ))
            .header("x-internal-key", &self.clave_item)
            .send()
            .await
            .ok()?;
        if !respuesta.status().is_success() {
            return None;
        }
        let item = respuesta.json::<ItemV2>().await.ok()?;

        let respuesta = cliente
            .get(format!(
                "{}/internal/items/{}/precio?empresa_id={}",
                self.pricing_url,
                urlencoding::encode(item_id),
                urlencoding::encode(&item.empresa_id)
            ))
            .header("x-internal-key", &self.clave_pricing)
            .send()
            .await
            .ok()?;
        if !respuesta.status().is_success() {
            return None;
        }
        let precio = respuesta.json::<PrecioV2>().await.ok()?;
        let precio = Money::desde_centavos(precio.precio_unitario_cents)
            .ok()?
            .string();

        let stock = if item.track_inventory {
            self.stock(&item.empresa_id, &item.codigo).await?
        } else {
            None
        };

        Some(ItemExterno {
            item_id: item.item_id,
            empresa_id: item.empresa_id,
            negocio_id: item.negocio_id,
            tipo: item.tipo,
            codigo: item.codigo,
            nombre: item.nombre,
            precio,
            stock,
            track_inventory: item.track_inventory,
            duration_minutes: item.duration_minutes,
            atributos: item.atributos,
            estado: item.estado,
        })
    }

    async fn productos_activos(
        &self,
        empresa_id: &str,
        negocio_id: Option<&str>,
    ) -> Option<Vec<ItemExterno>> {
        let mut consulta = self.cliente().get(format!(
            "{}/internal/v2/items/empresa/{}/productos",
            self.item_url,
            urlencoding::encode(empresa_id)
        ));
        if let Some(negocio_id) = negocio_id {
            consulta = consulta.query(&[("negocio_id", negocio_id)]);
        }
        let respuesta = consulta
            .header("x-internal-key", &self.clave_item)
            .send()
            .await
            .ok()?;
        if !respuesta.status().is_success() {
            return None;
        }
        respuesta.json::<Vec<ItemExterno>>().await.ok()
    }
}

/// Implementación para tests sin catálogo.
pub struct CatalogoSinConexion;

#[async_trait]
impl Catalogo for CatalogoSinConexion {
    async fn item(&self, _item_id: &str) -> Option<ItemExterno> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debe_leer_los_overrides_crudos_de_identity() {
        let crudo = TemaHerenciaCruda::desde_json(json!({
            "plantilla_override": "minimal",
            "tema_override": {"color_primario": "#111111"},
            "extra": 1
        }));
        assert_eq!(crudo.plantilla_override, json!("minimal"));
        assert_eq!(crudo.tema_override, json!({"color_primario": "#111111"}));
    }

    #[test]
    fn debe_degradar_a_vacio_cuando_identity_no_devuelve_objeto() {
        let crudo = TemaHerenciaCruda::desde_json(json!(null));
        assert_eq!(crudo, TemaHerenciaCruda::default());
    }

    #[tokio::test]
    async fn debe_degradar_a_sin_herencia_sin_servicios() {
        let temas = TemasSinHerencia;
        assert_eq!(
            temas.obtener_empresa("t-1").await,
            TemaHerenciaCruda::default()
        );
        assert_eq!(
            temas.obtener_plataforma().await,
            TemaHerenciaCruda::default()
        );
    }
}

/// Consulta de órdenes para la compra verificada de reseñas.
#[async_trait]
pub trait Ordenes: Send + Sync {
    async fn compra_verificada(&self, order_id: &str, comprador_id: &str, item_id: &str) -> bool;
}

pub struct OrdenesSinConexion;

#[async_trait]
impl Ordenes for OrdenesSinConexion {
    async fn compra_verificada(
        &self,
        _order_id: &str,
        _comprador_id: &str,
        _item_id: &str,
    ) -> bool {
        false
    }
}

pub struct OrdenesHttp {
    url: String,
    clave: String,
    timeout: Duration,
}

impl OrdenesHttp {
    pub fn nueva(url: String, clave: Option<String>, timeout_ms: u64) -> Self {
        Self {
            url: url.trim_end_matches('/').to_string(),
            clave: clave.unwrap_or_default(),
            timeout: Duration::from_millis(timeout_ms.max(1)),
        }
    }
}

/// Cliente interno de identity para cupos de suscripción (ADR-0046).
#[async_trait]
pub trait Suscripciones: Send + Sync {
    async fn exigir_tienda_extra(
        &self,
        empresa_id: &str,
        cantidad_actual: i64,
    ) -> Result<(), ApiError>;
}

pub struct SuscripcionesHttp {
    url: String,
    clave: String,
    timeout: Duration,
}

impl SuscripcionesHttp {
    pub fn nueva(url: String, clave: Option<String>, timeout_ms: u64) -> Self {
        Self {
            url: url.trim_end_matches('/').to_string(),
            clave: clave.unwrap_or_default(),
            timeout: Duration::from_millis(timeout_ms.max(1)),
        }
    }

    fn cliente(&self) -> Result<reqwest::Client, ApiError> {
        reqwest::Client::builder()
            .timeout(self.timeout)
            .build()
            .map_err(|_| ApiError::servicio_no_disponible("identity-service"))
    }
}

#[derive(Deserialize)]
struct ErrorPlataforma {
    codigo: String,
    mensaje: String,
    #[serde(default)]
    detalles: Option<Value>,
}

#[async_trait]
impl Suscripciones for SuscripcionesHttp {
    async fn exigir_tienda_extra(
        &self,
        empresa_id: &str,
        cantidad_actual: i64,
    ) -> Result<(), ApiError> {
        let respuesta = self
            .cliente()?
            .post(format!("{}/internal/plataforma/tiendas/limite", self.url))
            .header("x-internal-key", &self.clave)
            .json(&serde_json::json!({
                "empresa_id": empresa_id,
                "cantidad_actual": cantidad_actual,
            }))
            .send()
            .await
            .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
        if respuesta.status().is_success() {
            return Ok(());
        }
        if respuesta.status().as_u16() == 402 {
            let error: ErrorPlataforma = respuesta
                .json()
                .await
                .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
            let mut api_error = ApiError::nueva(
                error.codigo,
                error.mensaje,
                axum::http::StatusCode::PAYMENT_REQUIRED,
            );
            if let Some(detalles) = error.detalles {
                api_error = api_error.con_detalles(detalles);
            }
            return Err(api_error);
        }
        Err(ApiError::servicio_no_disponible("identity-service"))
    }
}

#[async_trait]
impl Ordenes for OrdenesHttp {
    async fn compra_verificada(&self, order_id: &str, comprador_id: &str, item_id: &str) -> bool {
        let cliente = match reqwest::Client::builder().timeout(self.timeout).build() {
            Ok(cliente) => cliente,
            Err(_) => return false,
        };
        let respuesta = match cliente
            .get(format!(
                "{}/internal/orders/{}",
                self.url,
                urlencoding::encode(order_id)
            ))
            .header("x-internal-key", &self.clave)
            .send()
            .await
        {
            Ok(respuesta) => respuesta,
            Err(_) => return false,
        };
        if !respuesta.status().is_success() {
            return false;
        }
        let orden: Value = match respuesta.json().await {
            Ok(valor) => valor,
            Err(_) => return false,
        };
        let comprador = orden
            .get("comprador_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        let estado = orden.get("estado").and_then(Value::as_str).unwrap_or("");
        if comprador != comprador_id || !matches!(estado, "pagada" | "enviada" | "entregada") {
            return false;
        }
        orden
            .get("items")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| item.get("item_id").and_then(Value::as_str) == Some(item_id))
            })
    }
}

#[cfg(test)]
mod suscripciones_tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::routing::post;
    use axum::{Json, Router};
    use serde_json::json;
    use std::sync::Arc;
    use tokio::sync::Mutex as AsyncMutex;

    async fn levantar(
        status: StatusCode,
        cuerpo: Value,
    ) -> (String, Arc<AsyncMutex<Option<Value>>>) {
        let recibido = Arc::new(AsyncMutex::new(None));
        let recibido_handler = Arc::clone(&recibido);
        let app = Router::new().route(
            "/internal/plataforma/tiendas/limite",
            post(move |Json(dto): Json<Value>| {
                let recibido = Arc::clone(&recibido_handler);
                let cuerpo = cuerpo.clone();
                async move {
                    *recibido.lock().await = Some(dto);
                    (status, Json(cuerpo))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("listener");
        let direccion = listener.local_addr().expect("direccion");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{direccion}"), recibido)
    }

    #[tokio::test]
    async fn debe_exigir_cupo_de_tiendas_y_propagar_402() {
        let (url, recibido) = levantar(StatusCode::OK, json!({ "permitido": true })).await;
        let cliente = SuscripcionesHttp::nueva(url, Some("secreta".into()), 1000);
        cliente
            .exigir_tienda_extra("empresa-1", 4)
            .await
            .expect("permitido");
        let dto = recibido.lock().await.clone().expect("dto");
        assert_eq!(dto["empresa_id"], "empresa-1");
        assert_eq!(dto["cantidad_actual"], 4);

        let (url, _) = levantar(
            StatusCode::PAYMENT_REQUIRED,
            json!({
                "codigo": "SUSCRIPCION_REQUERIDA",
                "mensaje": "Para operar más de 5 tiendas en la capa gratuita se requiere la suscripción mensual de la plataforma.",
                "detalles": { "plan": "empresario_plus", "precio_cents": 3500 }
            }),
        )
        .await;
        let cliente = SuscripcionesHttp::nueva(url, Some("secreta".into()), 1000);
        let error = cliente
            .exigir_tienda_extra("empresa-1", 5)
            .await
            .expect_err("402");
        assert_eq!(error.status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(error.codigo, "SUSCRIPCION_REQUERIDA");
        assert_eq!(
            error
                .detalles
                .as_deref()
                .and_then(|detalles| detalles.get("precio_cents"))
                .and_then(Value::as_i64),
            Some(3500)
        );

        let (url, _) = levantar(
            StatusCode::PAYMENT_REQUIRED,
            json!({ "codigo": "SUSCRIPCION_REQUERIDA", "mensaje": "sin detalles" }),
        )
        .await;
        let cliente = SuscripcionesHttp::nueva(url, None, 1000);
        let error = cliente
            .exigir_tienda_extra("empresa-1", 5)
            .await
            .expect_err("402 sin detalles");
        assert_eq!(error.status, StatusCode::PAYMENT_REQUIRED);
        assert!(error.detalles.is_none());

        let (url, _) = levantar(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "codigo": "ERROR_INTERNO" }),
        )
        .await;
        let cliente = SuscripcionesHttp::nueva(url, None, 1000);
        let error = cliente
            .exigir_tienda_extra("empresa-1", 5)
            .await
            .expect_err("503");
        assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error.codigo, "SERVICIO_NO_DISPONIBLE");

        let (url, _) = levantar(StatusCode::PAYMENT_REQUIRED, json!("no-json")).await;
        let cliente = SuscripcionesHttp::nueva(url, None, 1000);
        let error = cliente
            .exigir_tienda_extra("empresa-1", 5)
            .await
            .expect_err("402 invalido");
        assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);

        let cliente = SuscripcionesHttp::nueva("http://127.0.0.1:9".to_string(), None, 50);
        let error = cliente
            .exigir_tienda_extra("empresa-1", 5)
            .await
            .expect_err("red");
        assert_eq!(error.status, StatusCode::SERVICE_UNAVAILABLE);
    }
}
