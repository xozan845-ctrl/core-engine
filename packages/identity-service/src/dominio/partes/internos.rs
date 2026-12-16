use super::comunes::*;
use super::gestion::{conflicto_identificador, normalizar_parte};
use super::prelude::*;
use super::*;

impl Partes {
    /// Alta de parte para llamadas servicio→servicio (protegida por
    /// `x-internal-key`). El llamador ya validó la empresa y el actor; aquí se
    /// conserva el mismo contrato de normalización y RLS de servicio.
    pub async fn crear_interno(
        &self,
        empresa_id: &str,
        creado_por: &str,
        datos: &Value,
    ) -> Result<Value, ApiError> {
        validar_uuid(empresa_id, "EMPRESA_INVALIDA")?;
        validar_uuid(creado_por, "USUARIO_INVALIDO")?;
        let meta = normalizar_parte(datos)?;
        let mut tx = self.db.transaccion_servicio().await.map_err(interno)?;
        let fila = sqlx::query(
            "INSERT INTO identity.partes AS p
               (empresa_id, tipo, nombre, nombre_comercial, identificador_tipo,
                identificador_valor, estado, metadata, creado_por)
             VALUES ($1::uuid, $2, $3, $4, $5, $6, $7, $8::jsonb, $9::uuid)
             RETURNING to_jsonb(p) AS datos",
        )
        .bind(empresa_id)
        .bind(texto(&meta, "tipo"))
        .bind(texto(&meta, "nombre"))
        .bind(texto(&meta, "nombre_comercial"))
        .bind(texto(&meta, "identificador_tipo"))
        .bind(texto(&meta, "identificador_valor"))
        .bind(texto(&meta, "estado"))
        .bind(meta.get("metadata").cloned().unwrap_or_else(|| json!({})))
        .bind(creado_por)
        .fetch_optional(&mut *tx)
        .await
        .map_err(conflicto_identificador)?;
        tx.commit().await.map_err(interno)?;
        let fila = fila.ok_or_else(|| ApiError::conflicto("No se pudo crear la parte."))?;
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        Ok(normalizar_fechas(
            datos,
            &["creado_en", "actualizado_en", "eliminado_en"],
        ))
    }
}
