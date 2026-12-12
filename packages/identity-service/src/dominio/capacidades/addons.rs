use super::{interno, validar_empresa, validar_negocio, Capacidades};
use crate::dominio::auditoria;
use crate::errors::ApiError;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::Row;

/// ¿El negocio tiene entitlement para la capacidad? Vale el pack (capacidad
/// activa) o un add-on vigente. La capacidad en sí se valida antes contra la
/// vertical; esta consulta solo decide si el negocio puede activarla.
pub(super) async fn negocio_entitulado(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    negocio_id: &str,
    capacidad_codigo: &str,
) -> Result<bool, ApiError> {
    let fila = sqlx::query(
        "SELECT 1
           FROM identity.negocios n
          WHERE n.id = $1::uuid
            AND (
              EXISTS (
                SELECT 1
                  FROM identity.pack_capacidades pc
                 WHERE pc.pack_codigo = n.pack_codigo
                   AND pc.pack_version = n.pack_version
                   AND pc.capacidad_codigo = $2
                   AND pc.activo = true
              )
              OR EXISTS (
                SELECT 1
                  FROM identity.negocio_addons na
                 WHERE na.negocio_id = n.id
                   AND na.capacidad_codigo = $2
                   AND na.activo = true
                   AND (na.fin_en IS NULL OR na.fin_en > NOW())
              )
            )",
    )
    .bind(negocio_id)
    .bind(capacidad_codigo)
    .fetch_optional(&mut **tx)
    .await
    .map_err(interno)?;
    Ok(fila.is_some())
}

/// Recalcula el resumen legado de la empresa como unión de sus negocios.
pub(crate) async fn recalcular_empresa_capacidades(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    empresa_id: &str,
) -> Result<(), ApiError> {
    sqlx::query("DELETE FROM identity.empresa_capacidades WHERE empresa_id = $1::uuid")
        .bind(empresa_id)
        .execute(&mut **tx)
        .await
        .map_err(interno)?;
    sqlx::query(
        "INSERT INTO identity.empresa_capacidades
           (empresa_id, capacidad_codigo, config, activo, actualizado_en)
         SELECT $1::uuid,
                nc.capacidad_codigo,
                MIN(nc.config::text)::jsonb,
                bool_or(nc.activo),
                NOW()
           FROM identity.negocio_capacidades nc
           JOIN identity.negocios n ON n.id = nc.negocio_id
          WHERE n.empresa_id = $1::uuid
          GROUP BY nc.capacidad_codigo",
    )
    .bind(empresa_id)
    .execute(&mut **tx)
    .await
    .map_err(interno)?;
    Ok(())
}

impl Capacidades {
    /// Otorga o revoca un add-on de negocio. Lo usa billing/admin a través de la
    /// API interna; el empresario no puede auto-otorgarse capacidades.
    #[allow(clippy::too_many_arguments)]
    pub async fn otorgar_addon(
        &self,
        empresa_id: &str,
        negocio_id: &str,
        capacidad_codigo: &str,
        activo: bool,
        origen: Option<&str>,
        referencia: Option<&str>,
        fin_en: Option<DateTime<Utc>>,
        actor_usuario_id: &str,
    ) -> Result<Value, ApiError> {
        validar_empresa(empresa_id)?;
        validar_negocio(negocio_id)?;
        let codigo = capacidad_codigo.trim().to_lowercase();
        if codigo.is_empty() {
            return Err(ApiError::dominio(
                "CAPACIDAD_INVALIDA",
                "La capacidad es obligatoria.",
            ));
        }
        let origen = origen.unwrap_or("manual");
        if !matches!(origen, "manual" | "pasarela" | "legacy" | "promocion") {
            return Err(ApiError::dominio(
                "ADDON_ORIGEN_INVALIDO",
                "El origen del add-on no es válido.",
            ));
        }
        if activo && fin_en.is_some_and(|fin| fin <= Utc::now()) {
            return Err(ApiError::dominio(
                "ADDON_VENCIDO",
                "La fecha de fin del add-on debe ser futura.",
            ));
        }

        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let negocio = sqlx::query(
            "SELECT vertical_id FROM identity.negocios
              WHERE id = $1::uuid AND empresa_id = $2::uuid AND estado = 'activo'",
        )
        .bind(negocio_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Negocio", negocio_id))?;
        let vertical: String = negocio.try_get("vertical_id").map_err(interno)?;
        let disponible = sqlx::query(
            "SELECT 1
               FROM identity.capacidades c
               JOIN identity.vertical_capacidades vc
                 ON vc.capacidad_codigo = c.codigo
              WHERE c.codigo = $1
                AND c.activo = true
                AND vc.vertical_codigo = $2",
        )
        .bind(&codigo)
        .bind(&vertical)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?;
        if disponible.is_none() {
            return Err(ApiError::dominio(
                "CAPACIDAD_NO_DISPONIBLE",
                format!("La capacidad \"{codigo}\" no está disponible para la vertical."),
            ));
        }

        let fila = sqlx::query(
            "INSERT INTO identity.negocio_addons AS na
               (negocio_id, capacidad_codigo, activo, origen, referencia, fin_en,
                actualizado_en)
             VALUES ($1::uuid, $2, $3, $4, $5, $6, NOW())
             ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
               SET activo = EXCLUDED.activo,
                   origen = EXCLUDED.origen,
                   referencia = EXCLUDED.referencia,
                   fin_en = EXCLUDED.fin_en,
                   actualizado_en = NOW()
             RETURNING to_jsonb(na) AS datos",
        )
        .bind(negocio_id)
        .bind(&codigo)
        .bind(activo)
        .bind(origen)
        .bind(referencia.unwrap_or(""))
        .bind(fin_en)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::conflicto("No se pudo otorgar el add-on."))?;
        let datos: Value = fila.try_get("datos").map_err(interno)?;

        sqlx::query(
            "INSERT INTO identity.negocio_capacidades AS nc
               (negocio_id, capacidad_codigo, activo, config, actualizado_en)
             VALUES ($1::uuid, $2, $3, '{}'::jsonb, NOW())
             ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
               SET activo = EXCLUDED.activo,
                   actualizado_en = NOW()",
        )
        .bind(negocio_id)
        .bind(&codigo)
        .bind(activo)
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        recalcular_empresa_capacidades(&mut tx, empresa_id).await?;
        auditoria::registrar(
            &mut tx,
            actor_usuario_id,
            empresa_id,
            Some(negocio_id),
            "addon.actualizado",
            "capacidad",
            Some(&codigo),
            serde_json::json!({
                "activo": activo,
                "origen": origen,
                "referencia": referencia.unwrap_or(""),
            }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        Ok(datos)
    }
}
