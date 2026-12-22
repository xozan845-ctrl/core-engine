//! Datos comerciales y de contacto de la tienda (`PATCH /api/v2/tiendas/{id}`).

use super::*;
use crate::auth::UsuarioContexto;

#[derive(Debug, Clone, Default)]
pub struct DatosTiendaInput {
    pub nombre: Option<String>,
    pub descripcion: Option<String>,
    pub correo_contacto: Option<String>,
    pub telefono: Option<String>,
    pub direccion: Option<String>,
    pub ciudad: Option<String>,
    pub departamento: Option<String>,
    pub pais: Option<String>,
    pub latitud: Option<Option<f64>>,
    pub longitud: Option<Option<f64>>,
}

impl DatosTiendaInput {
    pub fn desde_json(cuerpo: &Value) -> Self {
        let vacio = Map::new();
        let objeto = cuerpo.as_object().unwrap_or(&vacio);
        let texto_campo = |clave: &str| {
            objeto
                .get(clave)
                .and_then(Value::as_str)
                .map(|valor| valor.trim().to_string())
        };
        let numero_campo = |clave: &str| match objeto.get(clave) {
            None => None,
            Some(Value::Null) => Some(None),
            Some(valor) => valor.as_f64().map(Some),
        };
        Self {
            nombre: texto_campo("nombre"),
            descripcion: texto_campo("descripcion"),
            correo_contacto: texto_campo("correo_contacto"),
            telefono: texto_campo("telefono"),
            direccion: texto_campo("direccion"),
            ciudad: texto_campo("ciudad"),
            departamento: texto_campo("departamento"),
            pais: texto_campo("pais"),
            latitud: numero_campo("latitud"),
            longitud: numero_campo("longitud"),
        }
    }
}

fn texto_actualizado(tienda: &Value, clave: &str, nuevo: &Option<String>) -> String {
    match nuevo {
        Some(valor) => valor.trim().to_string(),
        None => texto(tienda, clave),
    }
}

impl Tiendas {
    /// Actualiza nombre, descripción y contacto público de la tienda.
    pub async fn actualizar_datos(
        &self,
        actor: &UsuarioContexto,
        identificador: &str,
        datos: &DatosTiendaInput,
    ) -> Result<Value, ApiError> {
        let Some(resuelta) = self.resolver(identificador).await? else {
            return Err(ApiError::no_encontrado("Tienda", identificador));
        };
        let tienda = resuelta.tienda;
        verificar_acceso(
            actor,
            &tienda,
            "Solo el dueño de la tienda puede actualizar sus datos.",
        )?;
        let nombre = match datos.nombre.as_deref() {
            Some(valor) => {
                let limpio = valor.trim();
                let longitud = limpio.chars().count();
                if !(2..=100).contains(&longitud) {
                    return Err(ApiError::dominio(
                        "NOMBRE_INVALIDO",
                        "El nombre de la tienda debe tener entre 2 y 100 caracteres.",
                    ));
                }
                limpio.to_string()
            }
            None => texto(&tienda, "nombre"),
        };
        let descripcion = texto_actualizado(&tienda, "descripcion", &datos.descripcion);
        let correo_contacto = texto_actualizado(&tienda, "correo_contacto", &datos.correo_contacto);
        let telefono = texto_actualizado(&tienda, "telefono", &datos.telefono);
        let direccion = texto_actualizado(&tienda, "direccion", &datos.direccion);
        let ciudad = texto_actualizado(&tienda, "ciudad", &datos.ciudad);
        let departamento = texto_actualizado(&tienda, "departamento", &datos.departamento);
        let pais = texto_actualizado(&tienda, "pais", &datos.pais);
        let latitud = match datos.latitud {
            Some(valor) => valor,
            None => tienda.get("latitud").and_then(Value::as_f64),
        };
        let longitud = match datos.longitud {
            Some(valor) => valor,
            None => tienda.get("longitud").and_then(Value::as_f64),
        };
        if let Some(valor) = latitud {
            if !valor.is_finite() || !(-90.0..=90.0).contains(&valor) {
                return Err(ApiError::dominio(
                    "UBICACION_INVALIDA",
                    "La latitud debe estar entre -90 y 90.",
                ));
            }
        }
        if let Some(valor) = longitud {
            if !valor.is_finite() || !(-180.0..=180.0).contains(&valor) {
                return Err(ApiError::dominio(
                    "UBICACION_INVALIDA",
                    "La longitud debe estar entre -180 y 180.",
                ));
            }
        }

        let id = texto(&tienda, "id");
        let mut tx = self.db.transaccion().await.map_err(crate::db::interno)?;
        let fila = sqlx::query(&format!(
            "UPDATE stores.tiendas SET
               nombre=$1, descripcion=$2, correo_contacto=$3, telefono=$4,
               direccion=$5, ciudad=$6, departamento=$7, pais=$8,
               latitud=$9::double precision, longitud=$10::double precision,
               actualizado_en=NOW()
             WHERE id=$11::uuid RETURNING {CAMPOS_TIENDA}"
        ))
        .bind(&nombre)
        .bind(&descripcion)
        .bind(&correo_contacto)
        .bind(&telefono)
        .bind(&direccion)
        .bind(&ciudad)
        .bind(&departamento)
        .bind(&pais)
        .bind(latitud)
        .bind(longitud)
        .bind(&id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(crate::db::interno)?;
        tx.commit().await.map_err(crate::db::interno)?;
        let Some(fila) = fila else {
            return Err(ApiError::no_encontrado("Tienda", &id));
        };
        self.con_urls(&fila_a_json(&fila).map_err(crate::db::interno)?)
            .await
    }
}
