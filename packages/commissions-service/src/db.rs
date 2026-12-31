//! Acceso a PostgreSQL con el mismo contrato que `PgService`.
//!
//! - Pool de 10 conexiones.
//! - Toda consulta corre en transacción y, si hay contexto de usuario, inyecta
//!   los claims en `request.jwt.claims` para que RLS aísle por tenant (R-DB-2).

use crate::logs::contexto_actual;
use chrono::{DateTime, NaiveDate, SecondsFormat, TimeZone, Utc};
use chrono_tz::Tz;
use serde_json::{json, Value};
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Postgres, Row, Transaction};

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

idempotencia_http::impl_proveedor_tx!(Db);

impl Db {
    pub async fn conectar(url: &str) -> Result<Self, sqlx::Error> {
        let pool = PgPoolOptions::new()
            .max_connections(pool_max())
            // Claim por defecto para jobs y conexiones sin usuario; las
            // transacciones HTTP lo sobreescriben con el usuario real.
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

    /// Transacción con claims de servicio (super_admin) para jobs de fondo que
    /// no tienen un usuario en contexto y filtran explícitamente por tenant.
    pub async fn transaccion_servicio(
        &self,
    ) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("SELECT set_config('request.jwt.claims', $1, true)")
            .bind(serde_json::json!({ "rol": "super_admin" }).to_string())
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Comprobación de conectividad para `/ready` sin usar el pool en módulos de negocio.
    pub async fn ping(&self) -> bool {
        sqlx::query_scalar::<_, i32>("SELECT 1")
            .fetch_one(&self.pool)
            .await
            .is_ok()
    }

    /// Comprueba que la versión publicada por las migraciones coincida con la
    /// esperada por este servicio (R-MS-11).
    pub(crate) async fn esquema_migrado(&self, version: &str) -> bool {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT 1 FROM schema_version WHERE id = 1 AND version = $1)",
        )
        .bind(version)
        .fetch_one(&self.pool)
        .await
        .unwrap_or(false)
    }

    /// Transacción con los claims de RLS del contexto actual.
    /// Transacción con los claims de RLS del contexto actual (fail-closed, R-DB-2).
    pub async fn transaccion(&self) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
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
            "negocio_id": ctx.negocio_id
        });
        sqlx::query("SELECT set_config('request.jwt.claims', $1, true)")
            .bind(claims.to_string())
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }

    /// Transacción con claims anónimos para superficies públicas (políticas RLS públicas).
    pub async fn transaccion_publica(&self) -> Result<Transaction<'static, Postgres>, sqlx::Error> {
        let mut tx = self.pool.begin().await?;
        let claims = json!({ "rol": "anon" });
        sqlx::query("SELECT set_config('request.jwt.claims', $1, true)")
            .bind(claims.to_string())
            .execute(&mut *tx)
            .await?;
        Ok(tx)
    }
}

/// Timestamp ISO 8601 UTC con milisegundos y `Z` (R-C-4), como `toISOString()`.
pub fn iso_ms(fecha: DateTime<Utc>) -> String {
    fecha.to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Zona horaria del proceso (`TZ`, por defecto `America/Managua`).
pub fn zona_local() -> Tz {
    std::env::var("TZ")
        .ok()
        .and_then(|valor| valor.parse::<Tz>().ok())
        .unwrap_or(chrono_tz::America::Managua)
}

/// Fecha `date` de PostgreSQL tal como la serializa node-postgres: medianoche
/// en la zona horaria del proceso (`TZ`, por defecto `America/Managua`) y luego
/// ISO UTC. Es el comportamiento observable actual del contrato.
pub fn fecha_local_iso(fecha: NaiveDate) -> String {
    let zona = zona_local();
    let medianoche = fecha
        .and_hms_opt(0, 0, 0)
        .expect("medianoche siempre existe");
    let local = zona
        .from_local_datetime(&medianoche)
        .single()
        .unwrap_or_else(|| zona.from_utc_datetime(&medianoche));
    iso_ms(local.with_timezone(&Utc))
}

/// IDs UUID serializados como string (node-postgres devuelve strings).
pub fn uuid_texto(fila: &sqlx::postgres::PgRow, columna: &str) -> Result<String, sqlx::Error> {
    fila.try_get::<uuid::Uuid, _>(columna)
        .map(|valor| valor.to_string())
}

/// UUID opcional (columnas nullable) serializado como string o `null`.
pub fn uuid_opcional(
    fila: &sqlx::postgres::PgRow,
    columna: &str,
) -> Result<Option<String>, sqlx::Error> {
    fila.try_get::<Option<uuid::Uuid>, _>(columna)
        .map(|valor| valor.map(|uuid| uuid.to_string()))
}

pub fn timestamp(fila: &sqlx::postgres::PgRow, columna: &str) -> Result<String, sqlx::Error> {
    fila.try_get::<DateTime<Utc>, _>(columna).map(iso_ms)
}

pub fn timestamp_opcional(
    fila: &sqlx::postgres::PgRow,
    columna: &str,
) -> Result<Option<String>, sqlx::Error> {
    fila.try_get::<Option<DateTime<Utc>>, _>(columna)
        .map(|valor| valor.map(iso_ms))
}

pub fn fecha(fila: &sqlx::postgres::PgRow, columna: &str) -> Result<String, sqlx::Error> {
    fila.try_get::<NaiveDate, _>(columna).map(fecha_local_iso)
}

pub fn fecha_opcional(
    fila: &sqlx::postgres::PgRow,
    columna: &str,
) -> Result<Option<String>, sqlx::Error> {
    fila.try_get::<Option<NaiveDate>, _>(columna)
        .map(|valor| valor.map(fecha_local_iso))
}

pub fn hora(fila: &sqlx::postgres::PgRow, columna: &str) -> Result<String, sqlx::Error> {
    fila.try_get::<chrono::NaiveTime, _>(columna)
        .map(|valor| valor.format("%H:%M:%S").to_string())
}

/// `true` si el error es una exclusión de solapamiento (23P01) o unique (23505).
pub fn es_conflicto_periodo(error: &sqlx::Error) -> bool {
    matches!(error, sqlx::Error::Database(db) if matches!(db.code().as_deref(), Some("23P01") | Some("23505")))
}

/// Serializa `jsonb` (sqlx devuelve `Value`).
pub fn jsonb(fila: &sqlx::postgres::PgRow, columna: &str) -> Result<Value, sqlx::Error> {
    fila.try_get::<Value, _>(columna)
}

/// Error de infraestructura: se registra y se expone como 500 sin detalles.
pub fn error_db(error: sqlx::Error) -> crate::errors::ApiError {
    crate::logs::error(
        "commissions",
        crate::campos! { "msg": "Error de base de datos", "err": error.to_string() },
    );
    crate::errors::ApiError::interno()
}

pub fn parsear_uuid(valor: &str) -> Result<uuid::Uuid, crate::errors::ApiError> {
    uuid::Uuid::parse_str(valor).map_err(|_| crate::errors::ApiError::interno())
}

/// Convierte un monto de dominio (`i64`) al `int4` que usan las columnas.
pub fn centavos_i32(valor: i64) -> Result<i32, crate::errors::ApiError> {
    i32::try_from(valor).map_err(|_| {
        crate::errors::ApiError::dominio(
            "MONTO_INVALIDO",
            "El monto debe ser un entero no negativo en centavos.",
        )
    })
}

/// Fecha local de hoy en la zona del proceso.
pub fn hoy_local() -> NaiveDate {
    chrono::Utc::now().with_timezone(&zona_local()).date_naive()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_formatear_timestamp_iso_con_milisegundos_y_z() {
        let fecha = Utc
            .with_ymd_and_hms(2026, 11, 11, 19, 9, 9)
            .single()
            .expect("fecha");
        assert_eq!(iso_ms(fecha), "2026-11-11T19:09:09.000Z");
    }

    #[test]
    fn debe_serializar_una_fecha_date_como_medianoche_local() {
        let fecha = NaiveDate::from_ymd_opt(2026, 11, 11).expect("fecha");
        // America/Managua es UTC-6 todo el año.
        assert_eq!(fecha_local_iso(fecha), "2026-11-11T06:00:00.000Z");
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
