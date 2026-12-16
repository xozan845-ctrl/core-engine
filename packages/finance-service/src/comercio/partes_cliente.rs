//! Cliente interno de identity para dar de alta partes universales.
//!
//! finance-service no escribe el esquema `identity`: el alta de la parte se
//! delega a identity-service vía `POST /internal/partes` (R-DB-1/R-MS-16).

use crate::errors::ApiError;
use async_trait::async_trait;
use serde_json::{json, Value};
use std::time::Duration;

#[async_trait]
pub trait PartesRemotas: Send + Sync {
    async fn crear_parte(&self, datos: &Value) -> Result<String, ApiError>;
}

pub struct PartesHttp {
    url: String,
    clave: String,
    timeout: Duration,
}

impl PartesHttp {
    pub fn nueva(url: String, clave: Option<String>, timeout_ms: u64) -> Self {
        Self {
            url: url.trim_end_matches('/').to_string(),
            clave: clave.unwrap_or_default(),
            timeout: Duration::from_millis(timeout_ms),
        }
    }
}

#[async_trait]
impl PartesRemotas for PartesHttp {
    async fn crear_parte(&self, datos: &Value) -> Result<String, ApiError> {
        let cliente = reqwest::Client::builder()
            .timeout(self.timeout)
            .build()
            .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
        let respuesta = cliente
            .post(format!("{}/internal/partes", self.url))
            .header("x-internal-key", &self.clave)
            .json(datos)
            .send()
            .await
            .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
        if !respuesta.status().is_success() {
            return Err(ApiError::servicio_no_disponible("identity-service"));
        }
        let valor: Value = respuesta
            .json()
            .await
            .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
        valor
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| ApiError::servicio_no_disponible("identity-service"))
    }
}

pub struct PartesNoDisponible;

#[async_trait]
impl PartesRemotas for PartesNoDisponible {
    async fn crear_parte(&self, _datos: &Value) -> Result<String, ApiError> {
        Err(ApiError::servicio_no_disponible("identity-service"))
    }
}

/// Datos mínimos que espera identity al crear una parte desde comercio.
pub fn payload_cliente(
    empresa_id: &str,
    creado_por: &str,
    tipo: &str,
    nombre: &str,
    nombre_comercial: &str,
) -> Value {
    json!({
        "empresa_id": empresa_id,
        "creado_por": creado_por,
        "tipo": tipo,
        "nombre": nombre,
        "nombre_comercial": nombre_comercial,
        "metadata": { "origen": "finance.workspace_registros:clientes" }
    })
}
