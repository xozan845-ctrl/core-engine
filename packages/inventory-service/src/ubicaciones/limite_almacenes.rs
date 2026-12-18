use super::Ubicaciones;
use crate::errors::ApiError;
use serde_json::{json, Value};
use std::time::Duration;

impl Ubicaciones {
    pub(super) async fn exigir_cupo_almacenes(
        &self,
        empresa_id: &str,
        cantidad_actual: i64,
    ) -> Result<(), ApiError> {
        let Some(url) = self.identity_url.as_deref() else {
            if cantidad_actual < 2 {
                return Ok(());
            }
            return Err(ApiError::nueva(
                "SUSCRIPCION_REQUERIDA",
                "La capa gratuita permite hasta 2 almacenes; se requiere una suscripción para agregar más.",
                axum::http::StatusCode::PAYMENT_REQUIRED,
            ));
        };
        let mut solicitud = self
            .http
            .post(format!("{url}/internal/plataforma/almacenes/limite"))
            .json(&json!({
                "empresa_id": empresa_id,
                "cantidad_actual": cantidad_actual,
            }))
            .timeout(Duration::from_millis(self.identity_timeout_ms));
        if let Some(clave) = &self.internal_api_key {
            solicitud = solicitud.header("x-internal-key", clave);
        }
        let respuesta = solicitud
            .send()
            .await
            .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
        if respuesta.status().is_success() {
            return Ok(());
        }
        if respuesta.status() == axum::http::StatusCode::PAYMENT_REQUIRED {
            let error = respuesta
                .json::<Value>()
                .await
                .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
            let mut resultado = ApiError::nueva(
                error
                    .get("codigo")
                    .and_then(Value::as_str)
                    .unwrap_or("SUSCRIPCION_REQUERIDA"),
                error
                    .get("mensaje")
                    .and_then(Value::as_str)
                    .unwrap_or("Se requiere una suscripción para agregar almacenes."),
                axum::http::StatusCode::PAYMENT_REQUIRED,
            );
            if let Some(detalles) = error.get("detalles").filter(|valor| !valor.is_null()) {
                resultado = resultado.con_detalles(detalles.clone());
            }
            return Err(resultado);
        }
        Err(ApiError::servicio_no_disponible("identity-service"))
    }
}
