use super::*;

impl Webhooks {
    pub async fn listar(&self, empresa_id: &str) -> Result<Vec<Value>, ErrorNotificacion> {
        let mut __rls_tx_1 = self.db.transaccion().await?;

        let filas = sqlx::query(
            "SELECT to_jsonb(w) - 'secreto' AS datos
               FROM notifications.webhooks w
              WHERE w.empresa_id = $1::uuid
              ORDER BY w.creado_en DESC",
        )
        .bind(empresa_id)
        .fetch_all(&mut *__rls_tx_1)
        .await?;
        __rls_tx_1.commit().await?;
        filas
            .iter()
            .map(|fila| fila.try_get("datos").map_err(Into::into))
            .collect()
    }

    pub async fn entregas(
        &self,
        webhook_id: &str,
        empresa_id: &str,
    ) -> Result<Vec<Value>, ErrorNotificacion> {
        let mut __rls_tx_6 = self.db.transaccion().await?;

        let filas = sqlx::query(
            "SELECT to_jsonb(e) - 'payload' AS datos
               FROM notifications.webhook_entregas e
               JOIN notifications.webhooks w ON w.id = e.webhook_id
              WHERE e.webhook_id = $1::uuid AND w.empresa_id = $2::uuid
              ORDER BY e.creado_en DESC
              LIMIT 100",
        )
        .bind(webhook_id)
        .bind(empresa_id)
        .fetch_all(&mut *__rls_tx_6)
        .await?;
        __rls_tx_6.commit().await?;
        filas
            .iter()
            .map(|fila| fila.try_get("datos").map_err(Into::into))
            .collect()
    }

    /// Exportación de tenant sin secretos ni payloads completos.
    pub async fn exportar(&self, empresa_id: &str) -> Result<Value, ErrorNotificacion> {
        let webhooks = self.listar(empresa_id).await?;
        let mut __rls_tx_7 = self.db.transaccion().await?;

        let fila = sqlx::query(
            "SELECT COALESCE(jsonb_agg(to_jsonb(e) - 'payload' ORDER BY e.creado_en DESC), '[]'::jsonb) AS datos
               FROM notifications.webhook_entregas e
               JOIN notifications.webhooks w ON w.id = e.webhook_id
              WHERE w.empresa_id = $1::uuid",
        )
        .bind(empresa_id)
        .fetch_one(&mut *__rls_tx_7)
        .await?;
        __rls_tx_7.commit().await?;
        let entregas: Value = fila.try_get("datos")?;
        Ok(json!({ "webhooks": webhooks, "entregas": entregas }))
    }

    /// Purga webhooks y entregas del tenant (cascade).
    pub async fn purgar(&self, empresa_id: &str) -> Result<u64, ErrorNotificacion> {
        let mut __rls_tx_8 = self.db.transaccion().await?;

        let resultado =
            sqlx::query("DELETE FROM notifications.webhooks WHERE empresa_id = $1::uuid")
                .bind(empresa_id)
                .execute(&mut *__rls_tx_8)
                .await?;
        __rls_tx_8.commit().await?;
        Ok(resultado.rows_affected())
    }
}
