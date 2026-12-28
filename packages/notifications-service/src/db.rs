//! Acceso a PostgreSQL con el contrato de `PgService` (pool de 10 conexiones).
//!
//! El consumidor solo lee/escribe `notifications.eventos_procesados`; la tabla
//! no tiene políticas RLS y el servicio usa el mismo usuario de aplicación.

use crate::logs::contexto_actual;
use serde_json::json;
use sqlx::postgres::PgPoolOptions;
use sqlx::PgPool;
use uuid::Uuid;

/// Conexiones máximas por servicio. El presupuesto total (servicios x pool)
/// debe caber en `max_connections` de PostgreSQL o pasar por PgBouncer.
fn pool_max() -> u32 {
    std::env::var("DATABASE_POOL_MAX")
        .ok()
        .and_then(|valor| valor.parse::<u32>().ok())
        .filter(|valor| *valor > 0)
        .unwrap_or(4)
}

pub struct Db {
    pool: PgPool,
}

impl Db {
    pub async fn conectar(url: &str) -> Result<Self, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(pool_max())
            // Claim por defecto anónimo: cada operación debe fijar claims explícitos (R-DB-2).
            .after_connect(|conn, _| {
                Box::pin(async move {
                    sqlx::query("SELECT set_config('request.jwt.claims', $1, false)")
                        .bind(serde_json::json!({ "rol": "anon" }).to_string())
                        .execute(conn)
                        .await?;
                    Ok::<(), sqlx::Error>(())
                })
            })
            .connect(url)
            .await?;
        sqlx::query("SELECT 1").execute(&pool).await?;
        Ok(Self { pool })
    }

    /// Transacción con claims de servicio (super_admin) para jobs de fondo,
    /// consumidores y endpoints internos autenticados por clave de servicio.
    pub async fn transaccion_servicio(
        &self,
    ) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT set_config('request.jwt.claims', $1, true)")
            .bind(json!({ "rol": "super_admin" }).to_string())
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    /// Comprobación de conectividad para `/ready`.
    pub async fn ping(&self) -> bool {
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .is_ok()
    }

    /// Transacción con los claims de RLS del contexto actual (fail-closed, R-DB-2).
    pub async fn transaccion(
        &self,
    ) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
        let ctx = contexto_actual().ok_or_else(|| {
            sqlx::Error::Protocol(
                "transaccion requiere contexto de usuario autenticado (R-DB-2)".to_string(),
            )
        })?;
        let sub = ctx
            .usuario_id
            .filter(|valor| !valor.is_empty())
            .ok_or_else(|| {
                sqlx::Error::Protocol(
                    "transaccion requiere usuario autenticado (R-DB-2)".to_string(),
                )
            })?;
        let mut tx = self.pool.begin().await?;
        let claims = json!({
            "sub": sub,
            "rol": ctx.rol.unwrap_or_else(|| "anon".to_string()),
            "tenant_id": ctx.tenant_id,
            "negocio_id": ctx.negocio_id,
        });
        sqlx::query("SELECT set_config('request.jwt.claims', $1, true)")
            .bind(claims.to_string())
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    /// Transacción con claims anónimos para superficies públicas (políticas RLS públicas).
    pub async fn transaccion_publica(
        &self,
    ) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let claims = json!({ "rol": "anon" });
        sqlx::query("SELECT set_config('request.jwt.claims', $1, true)")
            .bind(claims.to_string())
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    /// Solo para pruebas de integración y `ping`; el código de negocio debe usar
    /// `transaccion()`, `transaccion_servicio()` o `transaccion_publica()`.
    pub fn pool(&self) -> &sqlx::PgPool {
        &self.pool
    }

    pub async fn evento_procesado(&self, event_id: Uuid) -> Result<bool, sqlx::Error> {
        let mut tx = self.transaccion_servicio().await?;
        let fila =
            sqlx::query("SELECT 1 FROM notifications.eventos_procesados WHERE event_id = $1")
                .bind(event_id)
                .fetch_optional(&mut *tx)
                .await?;
        tx.commit().await?;
        Ok(fila.is_some())
    }

    pub async fn marcar_evento(&self, event_id: Uuid, tipo: &str) -> Result<(), sqlx::Error> {
        let mut tx = self.transaccion_servicio().await?;
        sqlx::query(
            "INSERT INTO notifications.eventos_procesados (event_id, tipo)
             VALUES ($1, $2) ON CONFLICT (event_id) DO NOTHING",
        )
        .bind(event_id)
        .bind(tipo)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    pub async fn cerrar(&self) {
        self.pool.close().await;
    }
}

#[cfg(test)]
mod tests_rls_fail_closed {
    use super::*;

    fn db_lazy() -> Db {
        Db {
            pool: sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://localhost/no_conecta")
                .expect("pool lazy"),
        }
    }

    #[tokio::test]
    async fn transaccion_sin_contexto_falla_cerrado() {
        let db = db_lazy();
        let error = match db.transaccion().await {
            Ok(_) => panic!("debe fallar sin contexto"),
            Err(error) => error,
        };
        assert!(
            matches!(error, sqlx::Error::Protocol(_)),
            "error inesperado: {error}"
        );
    }

    #[tokio::test]
    async fn transaccion_sin_usuario_falla_cerrado() {
        let db = db_lazy();
        let contexto = crate::logs::ContextoCorrelacion {
            request_id: "ctx-test".to_string(),
            servicio: "test".to_string(),
            usuario_id: None,
            rol: Some("empresario".to_string()),
            tenant_id: None,
            negocio_id: None,
        };
        let error = match crate::logs::ejecutar_con_contexto(contexto, db.transaccion()).await {
            Ok(_) => panic!("debe fallar sin usuario_id"),
            Err(error) => error,
        };
        assert!(
            matches!(error, sqlx::Error::Protocol(_)),
            "error inesperado: {error}"
        );
    }
}
