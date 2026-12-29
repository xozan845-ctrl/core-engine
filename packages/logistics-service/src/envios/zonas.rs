use super::*;

/// Zona de cobertura logística (`logistics.zonas`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Zona {
    pub id: String,
    pub empresa_id: String,
    pub negocio_id: Option<String>,
    pub nombre: String,
    pub codigo: String,
    pub color: Option<String>,
    pub activo: bool,
    pub creado_en: String,
    pub actualizado_en: String,
}

#[derive(Debug, Clone)]
pub struct NuevaZona {
    pub empresa_id: String,
    pub negocio_id: Option<String>,
    pub nombre: String,
    pub codigo: String,
    pub color: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CambioZona {
    pub nombre: Option<String>,
    pub codigo: Option<String>,
    pub color: Option<String>,
    pub activo: Option<bool>,
}

fn fila_zona(fila: &sqlx::postgres::PgRow) -> Result<Zona, ApiError> {
    Ok(Zona {
        id: uuid_texto(fila, "id").map_err(error_db)?,
        empresa_id: uuid_texto(fila, "empresa_id").map_err(error_db)?,
        negocio_id: uuid_opcional(fila, "negocio_id").map_err(error_db)?,
        nombre: fila.try_get::<String, _>("nombre").map_err(error_db)?,
        codigo: fila.try_get::<String, _>("codigo").map_err(error_db)?,
        color: fila
            .try_get::<Option<String>, _>("color")
            .map_err(error_db)?,
        activo: fila.try_get::<bool, _>("activo").map_err(error_db)?,
        creado_en: timestamp(fila, "creado_en").map_err(error_db)?,
        actualizado_en: timestamp(fila, "actualizado_en").map_err(error_db)?,
    })
}

impl Envios {
    pub async fn listar_zonas(&self, empresa_id: Option<&str>) -> Result<Vec<Zona>, ApiError> {
        let empresa = empresa_id.map(parsear_uuid).transpose()?;
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let filas = sqlx::query(
            "SELECT * FROM logistics.zonas
              WHERE eliminado_en IS NULL
                AND ($1::uuid IS NULL OR empresa_id = $1)
              ORDER BY nombre ASC, id ASC",
        )
        .bind(empresa)
        .fetch_all(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;
        filas.iter().map(fila_zona).collect()
    }

    pub async fn crear_zona(&self, datos: &NuevaZona) -> Result<Zona, ApiError> {
        let empresa = parsear_uuid(&datos.empresa_id)?;
        let negocio = datos.negocio_id.as_deref().map(parsear_uuid).transpose()?;
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let duplicada = sqlx::query(
            "SELECT 1 FROM logistics.zonas
              WHERE empresa_id = $1 AND lower(codigo) = lower($2)
                AND eliminado_en IS NULL",
        )
        .bind(empresa)
        .bind(&datos.codigo)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error_db)?;
        if duplicada.is_some() {
            return Err(ApiError::conflicto(
                "Ya existe una zona con ese codigo en la empresa.",
            ));
        }
        let fila = sqlx::query(
            "INSERT INTO logistics.zonas (empresa_id, negocio_id, nombre, codigo, color)
             VALUES ($1, $2, $3, $4, $5)
             RETURNING *",
        )
        .bind(empresa)
        .bind(negocio)
        .bind(&datos.nombre)
        .bind(&datos.codigo)
        .bind(datos.color.as_deref())
        .fetch_one(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;
        fila_zona(&fila)
    }

    pub async fn actualizar_zona(
        &self,
        id: &str,
        empresa_id: Option<&str>,
        cambio: &CambioZona,
    ) -> Result<Zona, ApiError> {
        let zona_id = parsear_uuid(id)?;
        let empresa = empresa_id.map(parsear_uuid).transpose()?;
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let actual = sqlx::query(
            "SELECT * FROM logistics.zonas
              WHERE id = $1 AND eliminado_en IS NULL
                AND ($2::uuid IS NULL OR empresa_id = $2)
              FOR UPDATE",
        )
        .bind(zona_id)
        .bind(empresa)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error_db)?
        .ok_or_else(|| ApiError::no_encontrado("Zona", id))?;
        let actual = fila_zona(&actual)?;
        let nombre = cambio.nombre.clone().unwrap_or(actual.nombre);
        let codigo = cambio.codigo.clone().unwrap_or(actual.codigo);
        let color = cambio.color.clone().or(actual.color);
        let activo = cambio.activo.unwrap_or(actual.activo);
        let duplicada = sqlx::query(
            "SELECT 1 FROM logistics.zonas
              WHERE empresa_id = $1 AND lower(codigo) = lower($2)
                AND id <> $3 AND eliminado_en IS NULL",
        )
        .bind(parsear_uuid(&actual.empresa_id)?)
        .bind(&codigo)
        .bind(zona_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error_db)?;
        if duplicada.is_some() {
            return Err(ApiError::conflicto(
                "Ya existe una zona con ese codigo en la empresa.",
            ));
        }
        let fila = sqlx::query(
            "UPDATE logistics.zonas
                SET nombre = $1, codigo = $2, color = $3, activo = $4, actualizado_en = NOW()
              WHERE id = $5
              RETURNING *",
        )
        .bind(nombre)
        .bind(codigo)
        .bind(color)
        .bind(activo)
        .bind(zona_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;
        fila_zona(&fila)
    }

    pub async fn eliminar_zona(&self, id: &str, empresa_id: Option<&str>) -> Result<(), ApiError> {
        let zona_id = parsear_uuid(id)?;
        let empresa = empresa_id.map(parsear_uuid).transpose()?;
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let fila = sqlx::query(
            "UPDATE logistics.zonas
                SET eliminado_en = NOW(), activo = FALSE, actualizado_en = NOW()
              WHERE id = $1 AND eliminado_en IS NULL
                AND ($2::uuid IS NULL OR empresa_id = $2)
              RETURNING id",
        )
        .bind(zona_id)
        .bind(empresa)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error_db)?
        .ok_or_else(|| ApiError::no_encontrado("Zona", id))?;
        let _ = fila;
        tx.commit().await.map_err(error_db)?;
        Ok(())
    }
}
