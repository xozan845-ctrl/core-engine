use super::{error_ubicacion, Ubicaciones};
use crate::db::interno;
use crate::errors::ApiError;
use serde_json::{json, Value};
use sqlx::{Postgres, Row, Transaction};
use std::time::Duration;

impl Ubicaciones {
    /// Valida el cambio de `activo` dentro de la transacción de actualización:
    /// revalida cupo al reactivar (bajo el mismo lock que `crear`) y exige
    /// stock cero al desactivar.
    #[allow(clippy::too_many_arguments)]
    pub(super) async fn validar_cambio_activo(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        empresa_id: &str,
        ubicacion_id: &str,
        actual_activo: bool,
        nuevo_activo: bool,
    ) -> Result<(), ApiError> {
        // Sin revalidar cupo, desactivar → crear otra → reactivar permitía
        // superar el límite de almacenes de la capa gratuita.
        if nuevo_activo && !actual_activo {
            let clave_bloqueo = format!("almacenes:{empresa_id}");
            sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(clave_bloqueo)
                .execute(&mut **tx)
                .await
                .map_err(error_ubicacion)?;
            let activo_en_bd: bool = sqlx::query_scalar(
                "SELECT activo FROM inventory.ubicaciones
                  WHERE id = $1::uuid AND empresa_id = $2::uuid
                  FOR UPDATE",
            )
            .bind(ubicacion_id)
            .bind(empresa_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(error_ubicacion)?
            .ok_or_else(|| ApiError::no_encontrado("Ubicacion", ubicacion_id))?;
            if !activo_en_bd {
                let existentes_empresa: i64 = sqlx::query_scalar(
                    "SELECT COUNT(*) FROM inventory.ubicaciones
                      WHERE empresa_id = $1::uuid AND activo",
                )
                .bind(empresa_id)
                .fetch_one(&mut **tx)
                .await
                .map_err(error_ubicacion)?;
                self.exigir_cupo_almacenes(empresa_id, existentes_empresa)
                    .await?;
            }
        }
        if !nuevo_activo && actual_activo {
            let ocupada: i32 = sqlx::query(
                "SELECT COALESCE(SUM(stock), 0)::int AS total
                   FROM inventory.item_stock_ubicacion
                  WHERE empresa_id = $1::uuid AND ubicacion_id = $2::uuid AND stock > 0",
            )
            .bind(empresa_id)
            .bind(ubicacion_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(interno)?
            .get("total");
            if ocupada > 0 {
                return Err(ApiError::conflicto(
                    "No se puede desactivar una ubicacion con stock.",
                ));
            }
        }
        Ok(())
    }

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
