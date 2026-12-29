use super::*;
use crate::money::centavos_a_texto;

/// Resumen agregado de envíos para el reporte de logística.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ResumenLogistica {
    pub total_envios: i64,
    pub en_preparacion: i64,
    pub enviada: i64,
    pub entregada: i64,
    pub cancelada: i64,
    pub monto_total: String,
    pub monto_entregado: String,
}

impl Envios {
    pub async fn resumen(&self, empresa_id: Option<&str>) -> Result<ResumenLogistica, ApiError> {
        let empresa = empresa_id.map(parsear_uuid).transpose()?;
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let fila = sqlx::query(
            "SELECT
                COUNT(*)::bigint AS total,
                COUNT(*) FILTER (WHERE estado = 'en_preparacion')::bigint AS en_preparacion,
                COUNT(*) FILTER (WHERE estado = 'enviada')::bigint AS enviada,
                COUNT(*) FILTER (WHERE estado = 'entregada')::bigint AS entregada,
                COUNT(*) FILTER (WHERE estado = 'cancelada')::bigint AS cancelada,
                COALESCE(SUM(monto_cents), 0)::bigint AS monto_total,
                COALESCE(SUM(monto_cents) FILTER (WHERE estado = 'entregada'), 0)::bigint
                    AS monto_entregado
             FROM logistics.envios
             WHERE ($1::uuid IS NULL OR empresa_id = $1)",
        )
        .bind(empresa)
        .fetch_one(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;
        let leer = |columna: &str| -> Result<i64, ApiError> {
            fila.try_get::<i64, _>(columna).map_err(error_db)
        };
        Ok(ResumenLogistica {
            total_envios: leer("total")?,
            en_preparacion: leer("en_preparacion")?,
            enviada: leer("enviada")?,
            entregada: leer("entregada")?,
            cancelada: leer("cancelada")?,
            monto_total: centavos_a_texto(leer("monto_total")?),
            monto_entregado: centavos_a_texto(leer("monto_entregado")?),
        })
    }
}
