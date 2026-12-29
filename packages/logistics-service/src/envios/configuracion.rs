use super::*;

/// Configuración operativa de logística de una empresa.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ConfiguracionLogistica {
    pub empresa_id: String,
    pub nombre_operacion: String,
    pub telefono_contacto: Option<String>,
    pub correo_contacto: Option<String>,
    pub hora_corte: Option<String>,
    pub permitir_contraentrega: bool,
    pub notificar_incidencias: bool,
    pub configurada: bool,
    pub actualizado_en: Option<String>,
}

/// Cambios parciales; los textos vacíos limpian el campo nullable.
#[derive(Debug, Clone, Default)]
pub struct CambioConfiguracion {
    pub nombre_operacion: Option<String>,
    pub telefono_contacto: Option<String>,
    pub correo_contacto: Option<String>,
    pub hora_corte: Option<String>,
    pub permitir_contraentrega: Option<bool>,
    pub notificar_incidencias: Option<bool>,
}

const NOMBRE_OPERACION_DEFECTO: &str = "Operación logística";

fn defaults_configuracion(empresa_id: String) -> ConfiguracionLogistica {
    ConfiguracionLogistica {
        empresa_id,
        nombre_operacion: NOMBRE_OPERACION_DEFECTO.to_string(),
        telefono_contacto: None,
        correo_contacto: None,
        hora_corte: None,
        permitir_contraentrega: false,
        notificar_incidencias: true,
        configurada: false,
        actualizado_en: None,
    }
}

fn fila_configuracion(fila: &sqlx::postgres::PgRow) -> Result<ConfiguracionLogistica, ApiError> {
    Ok(ConfiguracionLogistica {
        empresa_id: uuid_texto(fila, "empresa_id").map_err(error_db)?,
        nombre_operacion: fila
            .try_get::<String, _>("nombre_operacion")
            .map_err(error_db)?,
        telefono_contacto: fila
            .try_get::<Option<String>, _>("telefono_contacto")
            .map_err(error_db)?,
        correo_contacto: fila
            .try_get::<Option<String>, _>("correo_contacto")
            .map_err(error_db)?,
        hora_corte: fila
            .try_get::<Option<String>, _>("hora_corte")
            .map_err(error_db)?,
        permitir_contraentrega: fila
            .try_get::<bool, _>("permitir_contraentrega")
            .map_err(error_db)?,
        notificar_incidencias: fila
            .try_get::<bool, _>("notificar_incidencias")
            .map_err(error_db)?,
        configurada: true,
        actualizado_en: Some(timestamp(fila, "actualizado_en").map_err(error_db)?),
    })
}

fn aplicar_texto(actual: Option<String>, cambio: Option<&String>) -> Option<String> {
    match cambio {
        None => actual,
        Some(valor) => {
            let limpio = valor.trim();
            if limpio.is_empty() {
                None
            } else {
                Some(limpio.to_string())
            }
        }
    }
}

impl Envios {
    pub async fn obtener_configuracion(
        &self,
        empresa_id: &str,
    ) -> Result<ConfiguracionLogistica, ApiError> {
        let empresa = parsear_uuid(empresa_id)?;
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let fila = sqlx::query("SELECT * FROM logistics.configuracion WHERE empresa_id = $1")
            .bind(empresa)
            .fetch_optional(&mut *tx)
            .await
            .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;
        match fila {
            Some(fila) => fila_configuracion(&fila),
            None => Ok(defaults_configuracion(empresa_id.to_string())),
        }
    }

    pub async fn actualizar_configuracion(
        &self,
        empresa_id: &str,
        cambio: &CambioConfiguracion,
    ) -> Result<ConfiguracionLogistica, ApiError> {
        let empresa = parsear_uuid(empresa_id)?;
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let actual =
            sqlx::query("SELECT * FROM logistics.configuracion WHERE empresa_id = $1 FOR UPDATE")
                .bind(empresa)
                .fetch_optional(&mut *tx)
                .await
                .map_err(error_db)?;
        let base = actual
            .as_ref()
            .map(fila_configuracion)
            .transpose()?
            .unwrap_or_else(|| defaults_configuracion(empresa_id.to_string()));
        let nombre_operacion = cambio
            .nombre_operacion
            .as_deref()
            .map(str::trim)
            .filter(|valor| !valor.is_empty())
            .map(str::to_string)
            .unwrap_or(base.nombre_operacion);
        let telefono_contacto =
            aplicar_texto(base.telefono_contacto, cambio.telefono_contacto.as_ref());
        let correo_contacto = aplicar_texto(base.correo_contacto, cambio.correo_contacto.as_ref());
        let hora_corte = aplicar_texto(base.hora_corte, cambio.hora_corte.as_ref());
        let permitir_contraentrega = cambio
            .permitir_contraentrega
            .unwrap_or(base.permitir_contraentrega);
        let notificar_incidencias = cambio
            .notificar_incidencias
            .unwrap_or(base.notificar_incidencias);
        let fila = sqlx::query(
            "INSERT INTO logistics.configuracion (
                empresa_id, nombre_operacion, telefono_contacto, correo_contacto,
                hora_corte, permitir_contraentrega, notificar_incidencias
             ) VALUES ($1, $2, $3, $4, $5, $6, $7)
             ON CONFLICT (empresa_id) DO UPDATE SET
                nombre_operacion = EXCLUDED.nombre_operacion,
                telefono_contacto = EXCLUDED.telefono_contacto,
                correo_contacto = EXCLUDED.correo_contacto,
                hora_corte = EXCLUDED.hora_corte,
                permitir_contraentrega = EXCLUDED.permitir_contraentrega,
                notificar_incidencias = EXCLUDED.notificar_incidencias,
                actualizado_en = NOW()
             RETURNING *",
        )
        .bind(empresa)
        .bind(&nombre_operacion)
        .bind(telefono_contacto.as_deref())
        .bind(correo_contacto.as_deref())
        .bind(hora_corte.as_deref())
        .bind(permitir_contraentrega)
        .bind(notificar_incidencias)
        .fetch_one(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;
        fila_configuracion(&fila)
    }
}
