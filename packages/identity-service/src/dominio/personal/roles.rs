use super::comunes::*;
use super::prelude::*;
use super::*;
use serde_json::json;

fn codigo_rol_reservado(codigo: &str) -> Option<&'static str> {
    match codigo {
        "empresario" => Some("empresario"),
        "vendedor" => Some("vendedor"),
        // Roles de plataforma: nunca pueden replicarse como roles de tenant.
        "platform_admin" => Some("platform_admin"),
        "super_admin" => Some("super_admin"),
        "admin" => Some("admin"),
        _ => None,
    }
}

impl Personal {
    pub async fn crear_rol(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        datos: CrearRol,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let codigo = validar_codigo(&datos.codigo, CODIGO)?;
        if let Some(reservado) = codigo_rol_reservado(&codigo) {
            return Err(ApiError::nueva(
                "ROL_RESERVADO",
                format!(
                    "El código \"{reservado}\" está reservado para los roles base de la empresa."
                ),
                StatusCode::CONFLICT,
            ));
        }
        let nombre = datos.nombre.trim();
        if !(2..=120).contains(&nombre.chars().count()) {
            return Err(ApiError::dominio(
                "NOMBRE_INVALIDO",
                "El nombre debe tener entre 2 y 120 caracteres.",
            ));
        }
        let permisos = validar_permisos(&datos.permisos)?;
        self.validar_catalogo_permisos(&permisos).await?;
        // `None` conserva el rol transversal de la empresa cuando el actor
        // administra toda la empresa; un rol de negocio acota su alcance.
        let negocio_id = match datos.negocio_id.as_deref() {
            Some(id) => self.negocios.resolver(empresa_id, Some(id)).await?,
            None if contexto.empresa_global => None,
            None => contexto.negocio_id.clone(),
        };
        Self::exigir_gestion(&contexto, negocio_id.as_deref())?;
        if !contexto.empresa_global {
            let permitidos = contexto.permisos_en(negocio_id.as_deref());
            for accion in acciones_de(&permisos) {
                if !permitidos.contains(&accion) {
                    return Err(ApiError::acceso_denegado(
                        "Un rol de negocio no puede otorgar permisos que no posee.",
                    ));
                }
            }
        }
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let fila = sqlx::query(
            "INSERT INTO identity.roles_empresa AS r
               (empresa_id, codigo, nombre, descripcion, permisos, negocio_id, creado_por)
             VALUES ($1::uuid, $2, $3, $4, $5::jsonb, $6::uuid, $7::uuid)
             RETURNING to_jsonb(r) AS datos",
        )
        .bind(empresa_id)
        .bind(&codigo)
        .bind(nombre)
        .bind(datos.descripcion.as_deref().unwrap_or("").trim())
        .bind(&permisos)
        .bind(negocio_id.as_deref())
        .bind(&actor.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(conflicto_codigo)?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_id.as_deref(),
            "rol.creado",
            "rol_empresa",
            None,
            json!({ "codigo": codigo, "nombre": nombre, "permisos": permisos }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        let fila =
            fila.ok_or_else(|| ApiError::dominio("ROL_FALLIDO", "No se pudo crear el rol."))?;
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        Ok(normalizar_fechas(datos, &["creado_en", "actualizado_en"]))
    }

    pub async fn listar_roles(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
    ) -> Result<Vec<Value>, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        Self::exigir_lectura(&contexto)?;
        let empresa_global = contexto.empresa_global;
        let negocio_id = contexto.negocio_id.clone();
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let filas = sqlx::query(
            "SELECT to_jsonb(r) AS datos FROM identity.roles_empresa r
              WHERE r.empresa_id = $1::uuid
                AND ($2::boolean
                     OR r.negocio_id IS NULL
                     OR ($3::uuid IS NOT NULL AND r.negocio_id = $3::uuid))
              ORDER BY r.nombre",
        )
        .bind(empresa_id)
        .bind(empresa_global)
        .bind(negocio_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        filas
            .iter()
            .map(|fila| {
                let datos: Value = fila.try_get("datos").map_err(interno)?;
                Ok(normalizar_fechas(datos, &["creado_en", "actualizado_en"]))
            })
            .collect()
    }

    pub async fn actualizar_rol(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        rol_id: &str,
        datos: ActualizarRol,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let actual = sqlx::query(
            "SELECT codigo, nombre, descripcion, permisos, activo, negocio_id
               FROM identity.roles_empresa
              WHERE id = $1::uuid AND empresa_id = $2::uuid
              FOR UPDATE",
        )
        .bind(rol_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Rol", rol_id))?;
        let codigo_actual: String = actual.try_get("codigo").map_err(interno)?;
        let nombre_actual: String = actual.try_get("nombre").map_err(interno)?;
        let descripcion_actual: String = actual.try_get("descripcion").map_err(interno)?;
        let permisos_actual: Value = actual.try_get("permisos").map_err(interno)?;
        let activo_actual: bool = actual.try_get("activo").map_err(interno)?;
        let negocio_id: Option<Uuid> = actual.try_get("negocio_id").map_err(interno)?;
        let negocio_texto = negocio_id.map(|id| id.to_string());
        Self::exigir_gestion(&contexto, negocio_texto.as_deref())?;
        if codigo_actual == ROL_EMPRESARIO || codigo_actual == "vendedor" {
            return Err(ApiError::nueva(
                "ROL_PROTEGIDO",
                format!(
                    "El rol {} es base de la empresa y no se puede modificar, desactivar ni eliminar.",
                    codigo_actual
                ),
                StatusCode::CONFLICT,
            ));
        }
        let codigo = match datos.codigo.as_deref() {
            Some(valor) => {
                let nuevo = validar_codigo(valor, CODIGO)?;
                if nuevo != codigo_actual {
                    if let Some(reservado) = codigo_rol_reservado(&nuevo) {
                        return Err(ApiError::nueva(
                            "ROL_RESERVADO",
                            format!(
                                "El código \"{reservado}\" está reservado para los roles base de la empresa."
                            ),
                            StatusCode::CONFLICT,
                        ));
                    }
                }
                nuevo
            }
            None => codigo_actual,
        };
        let nombre = match datos.nombre.as_deref() {
            Some(valor) => {
                let valor = valor.trim();
                if !(2..=120).contains(&valor.chars().count()) {
                    return Err(ApiError::dominio(
                        "NOMBRE_INVALIDO",
                        "El nombre debe tener entre 2 y 120 caracteres.",
                    ));
                }
                valor.to_string()
            }
            None => nombre_actual,
        };
        let descripcion = match datos.descripcion.as_deref() {
            Some(valor) => {
                let valor = valor.trim();
                if valor.chars().count() > 500 {
                    return Err(ApiError::dominio(
                        "DESCRIPCION_INVALIDA",
                        "La descripción no puede superar los 500 caracteres.",
                    ));
                }
                valor.to_string()
            }
            None => descripcion_actual,
        };
        let permisos = match datos.permisos.as_ref() {
            Some(valor) => {
                let limpios = validar_permisos(valor)?;
                self.validar_catalogo_permisos(&limpios).await?;
                if !contexto.empresa_global {
                    let permitidos = contexto.permisos_en(negocio_texto.as_deref());
                    for accion in acciones_de(&limpios) {
                        if !permitidos.contains(&accion) {
                            return Err(ApiError::acceso_denegado(
                                "Un rol de negocio no puede otorgar permisos que no posee.",
                            ));
                        }
                    }
                }
                limpios
            }
            None => permisos_actual,
        };
        let activo = datos.activo.unwrap_or(activo_actual);
        let fila = sqlx::query(
            "UPDATE identity.roles_empresa AS r
                SET codigo = $1, nombre = $2, descripcion = $3,
                    permisos = $4::jsonb, activo = $5, actualizado_en = NOW()
              WHERE r.id = $6::uuid AND r.empresa_id = $7::uuid
              RETURNING to_jsonb(r) AS datos",
        )
        .bind(&codigo)
        .bind(&nombre)
        .bind(&descripcion)
        .bind(&permisos)
        .bind(activo)
        .bind(rol_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(conflicto_codigo)?
        .ok_or_else(|| ApiError::no_encontrado("Rol", rol_id))?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_texto.as_deref(),
            "rol.actualizado",
            "rol_empresa",
            Some(rol_id),
            json!({
                "codigo": codigo,
                "nombre": nombre,
                "activo": activo,
            }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        Ok(normalizar_fechas(datos, &["creado_en", "actualizado_en"]))
    }

    pub async fn eliminar_rol(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        rol_id: &str,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let actual = sqlx::query(
            "SELECT codigo, negocio_id FROM identity.roles_empresa
              WHERE id = $1::uuid AND empresa_id = $2::uuid
              FOR UPDATE",
        )
        .bind(rol_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Rol", rol_id))?;
        let codigo: String = actual.try_get("codigo").map_err(interno)?;
        let negocio_id: Option<Uuid> = actual.try_get("negocio_id").map_err(interno)?;
        let negocio_texto = negocio_id.map(|id| id.to_string());
        Self::exigir_gestion(&contexto, negocio_texto.as_deref())?;
        if codigo == ROL_EMPRESARIO || codigo == "vendedor" {
            return Err(ApiError::nueva(
                "ROL_PROTEGIDO",
                format!(
                    "El rol {} es base de la empresa y no se puede modificar, desactivar ni eliminar.",
                    codigo
                ),
                StatusCode::CONFLICT,
            ));
        }
        let en_uso: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                     SELECT 1 FROM identity.asignaciones_personal
                      WHERE rol_empresa_id = $1::uuid
                    )
                 OR EXISTS (
                     SELECT 1 FROM identity.invitaciones_personal
                      WHERE rol_empresa_id = $1::uuid
                    )",
        )
        .bind(rol_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(interno)?;
        if en_uso {
            return Err(ApiError::nueva(
                "ROL_EN_USO",
                "El rol tiene asignaciones o invitaciones asociadas. Desactívalo en su lugar.",
                StatusCode::CONFLICT,
            ));
        }
        sqlx::query(
            "DELETE FROM identity.roles_empresa WHERE id = $1::uuid AND empresa_id = $2::uuid",
        )
        .bind(rol_id)
        .bind(empresa_id)
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_texto.as_deref(),
            "rol.eliminado",
            "rol_empresa",
            Some(rol_id),
            json!({ "codigo": codigo }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        Ok(json!({ "ok": true, "id": rol_id }))
    }

    pub async fn crear_puesto(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        datos: CrearPuesto,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let codigo = validar_codigo(&datos.codigo, CODIGO)?;
        let tipo = validar_codigo(datos.tipo.as_deref().unwrap_or("operativo"), "tipo")?;
        let nombre = datos.nombre.trim();
        if !(2..=120).contains(&nombre.chars().count()) {
            return Err(ApiError::dominio(
                "NOMBRE_INVALIDO",
                "El nombre debe tener entre 2 y 120 caracteres.",
            ));
        }
        validar_objeto(datos.metadata.as_ref(), "metadata")?;
        let objetivo = datos
            .negocio_id
            .clone()
            .or_else(|| contexto.negocio_id.clone());
        let negocio_id = self
            .negocios
            .resolver(empresa_id, objetivo.as_deref())
            .await?;
        Self::exigir_gestion(&contexto, negocio_id.as_deref())?;
        if let Some(tienda_id) = datos.tienda_id.as_deref() {
            self.assert_tienda_en_negocio(empresa_id, tienda_id, negocio_id.as_deref())
                .await?;
        }
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let fila = sqlx::query(
            "INSERT INTO identity.puestos_empresa AS p
               (empresa_id, codigo, nombre, tipo, tienda_id, negocio_id, metadata, creado_por)
             VALUES ($1::uuid, $2, $3, $4, $5::uuid, $6::uuid,
                     COALESCE($7::jsonb, '{}'::jsonb), $8::uuid)
             RETURNING to_jsonb(p) AS datos",
        )
        .bind(empresa_id)
        .bind(&codigo)
        .bind(nombre)
        .bind(&tipo)
        .bind(datos.tienda_id.as_deref())
        .bind(negocio_id.as_deref())
        .bind(datos.metadata.clone())
        .bind(&actor.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(conflicto_codigo)?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_id.as_deref(),
            "puesto.creado",
            "puesto_empresa",
            None,
            json!({ "codigo": codigo, "nombre": nombre, "tipo": tipo }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        let fila =
            fila.ok_or_else(|| ApiError::dominio("PUESTO_FALLIDO", "No se pudo crear el puesto."))?;
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        Ok(normalizar_fechas(datos, &["creado_en", "actualizado_en"]))
    }

    pub async fn actualizar_puesto(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        puesto_id: &str,
        datos: ActualizarPuesto,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let actual = sqlx::query(
            "SELECT codigo, nombre, tipo, tienda_id, negocio_id, metadata, activo
               FROM identity.puestos_empresa
              WHERE id = $1::uuid AND empresa_id = $2::uuid
              FOR UPDATE",
        )
        .bind(puesto_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Puesto", puesto_id))?;
        let codigo_actual: String = actual.try_get("codigo").map_err(interno)?;
        let nombre_actual: String = actual.try_get("nombre").map_err(interno)?;
        let tipo_actual: String = actual.try_get("tipo").map_err(interno)?;
        let tienda_actual: Option<Uuid> = actual.try_get("tienda_id").map_err(interno)?;
        let negocio_id: Option<Uuid> = actual.try_get("negocio_id").map_err(interno)?;
        let metadata_actual: Value = actual.try_get("metadata").map_err(interno)?;
        let activo_actual: bool = actual.try_get("activo").map_err(interno)?;
        let negocio_texto = negocio_id.map(|id| id.to_string());
        Self::exigir_gestion(&contexto, negocio_texto.as_deref())?;
        let codigo = match datos.codigo.as_deref() {
            Some(valor) => validar_codigo(valor, CODIGO)?,
            None => codigo_actual,
        };
        let nombre = match datos.nombre.as_deref() {
            Some(valor) => {
                let valor = valor.trim();
                if !(2..=120).contains(&valor.chars().count()) {
                    return Err(ApiError::dominio(
                        "NOMBRE_INVALIDO",
                        "El nombre debe tener entre 2 y 120 caracteres.",
                    ));
                }
                valor.to_string()
            }
            None => nombre_actual,
        };
        let tipo = match datos.tipo.as_deref() {
            Some(valor) => validar_codigo(valor, "tipo")?,
            None => tipo_actual,
        };
        let tienda_id = match datos.tienda_id {
            Some(Some(id)) => {
                self.assert_tienda_en_negocio(empresa_id, &id, negocio_texto.as_deref())
                    .await?;
                Some(id)
            }
            Some(None) => None,
            None => tienda_actual.map(|id| id.to_string()),
        };
        let metadata = match datos.metadata.as_ref() {
            Some(valor) => {
                validar_objeto(Some(valor), "metadata")?;
                valor.clone()
            }
            None => metadata_actual,
        };
        let activo = datos.activo.unwrap_or(activo_actual);
        let fila = sqlx::query(
            "UPDATE identity.puestos_empresa AS p
                SET codigo = $1, nombre = $2, tipo = $3, tienda_id = $4::uuid,
                    metadata = $5::jsonb, activo = $6, actualizado_en = NOW()
              WHERE p.id = $7::uuid AND p.empresa_id = $8::uuid
              RETURNING to_jsonb(p) AS datos",
        )
        .bind(&codigo)
        .bind(&nombre)
        .bind(&tipo)
        .bind(tienda_id.as_deref())
        .bind(&metadata)
        .bind(activo)
        .bind(puesto_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(conflicto_codigo)?
        .ok_or_else(|| ApiError::no_encontrado("Puesto", puesto_id))?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_texto.as_deref(),
            "puesto.actualizado",
            "puesto_empresa",
            Some(puesto_id),
            json!({
                "codigo": codigo,
                "nombre": nombre,
                "tipo": tipo,
                "activo": activo,
            }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        Ok(normalizar_fechas(datos, &["creado_en", "actualizado_en"]))
    }

    pub async fn eliminar_puesto(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        puesto_id: &str,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let actual = sqlx::query(
            "SELECT codigo, negocio_id FROM identity.puestos_empresa
              WHERE id = $1::uuid AND empresa_id = $2::uuid
              FOR UPDATE",
        )
        .bind(puesto_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Puesto", puesto_id))?;
        let codigo: String = actual.try_get("codigo").map_err(interno)?;
        let negocio_id: Option<Uuid> = actual.try_get("negocio_id").map_err(interno)?;
        let negocio_texto = negocio_id.map(|id| id.to_string());
        Self::exigir_gestion(&contexto, negocio_texto.as_deref())?;
        let en_uso: bool = sqlx::query_scalar(
            "SELECT EXISTS (
                     SELECT 1 FROM identity.asignaciones_personal
                      WHERE puesto_id = $1::uuid
                    )
                 OR EXISTS (
                     SELECT 1 FROM identity.invitaciones_personal
                      WHERE puesto_id = $1::uuid
                    )",
        )
        .bind(puesto_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(interno)?;
        if en_uso {
            return Err(ApiError::nueva(
                "PUESTO_EN_USO",
                "El puesto tiene asignaciones o invitaciones asociadas. Desactívalo en su lugar.",
                StatusCode::CONFLICT,
            ));
        }
        sqlx::query(
            "DELETE FROM identity.puestos_empresa WHERE id = $1::uuid AND empresa_id = $2::uuid",
        )
        .bind(puesto_id)
        .bind(empresa_id)
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_texto.as_deref(),
            "puesto.eliminado",
            "puesto_empresa",
            Some(puesto_id),
            json!({ "codigo": codigo }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        Ok(json!({ "ok": true, "id": puesto_id }))
    }

    pub async fn listar_permisos(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
    ) -> Result<Vec<Value>, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        Self::exigir_lectura(&contexto)?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let filas = sqlx::query(
            "SELECT jsonb_build_object(
                      'codigo', codigo,
                      'modulo', modulo,
                      'nombre', nombre,
                      'descripcion', descripcion
                    ) AS datos
               FROM identity.permisos
              WHERE activo = true
              ORDER BY modulo, codigo",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        filas
            .iter()
            .map(|fila| fila.try_get("datos").map_err(interno))
            .collect()
    }

    pub async fn listar_puestos(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
    ) -> Result<Vec<Value>, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        Self::exigir_lectura(&contexto)?;
        let empresa_global = contexto.empresa_global;
        let negocio_id = contexto.negocio_id.clone();
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let filas = sqlx::query(
            "SELECT to_jsonb(p) AS datos FROM identity.puestos_empresa p
              WHERE p.empresa_id = $1::uuid
                AND ($2::boolean
                     OR p.negocio_id IS NULL
                     OR ($3::uuid IS NOT NULL AND p.negocio_id = $3::uuid))
              ORDER BY p.nombre",
        )
        .bind(empresa_id)
        .bind(empresa_global)
        .bind(negocio_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        filas
            .iter()
            .map(|fila| {
                let datos: Value = fila.try_get("datos").map_err(interno)?;
                Ok(normalizar_fechas(datos, &["creado_en", "actualizado_en"]))
            })
            .collect()
    }

    pub(super) async fn assert_rol(
        &self,
        empresa_id: &str,
        rol_id: &str,
        activo: bool,
    ) -> Result<Option<String>, ApiError> {
        let sql = format!(
            "SELECT id, negocio_id FROM identity.roles_empresa
              WHERE id = $1::uuid AND empresa_id = $2::uuid{}",
            if activo { " AND activo = true" } else { "" }
        );
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let fila = sqlx::query(&sql)
            .bind(rol_id)
            .bind(empresa_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        let Some(fila) = fila else {
            return Err(ApiError::no_encontrado("Rol", rol_id));
        };
        let negocio_id: Option<Uuid> = fila.try_get("negocio_id").map_err(interno)?;
        Ok(negocio_id.map(|id| id.to_string()))
    }

    pub(super) async fn assert_puesto(
        &self,
        empresa_id: &str,
        puesto_id: &str,
        tienda_id: Option<&str>,
    ) -> Result<Option<String>, ApiError> {
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let fila = sqlx::query(
            "SELECT tienda_id, negocio_id FROM identity.puestos_empresa
              WHERE id = $1::uuid AND empresa_id = $2::uuid AND activo = true",
        )
        .bind(puesto_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Puesto", puesto_id))?;
        tx.commit().await.map_err(interno)?;
        let tienda_puesto: Option<Uuid> = fila.try_get("tienda_id").map_err(interno)?;
        if let (Some(tienda_puesto), Some(tienda)) = (tienda_puesto, tienda_id) {
            if tienda_puesto.to_string() != tienda {
                return Err(ApiError::conflicto("El puesto pertenece a otra tienda."));
            }
        }
        let negocio_id: Option<Uuid> = fila.try_get("negocio_id").map_err(interno)?;
        Ok(negocio_id.map(|id| id.to_string()))
    }

    pub(super) async fn assert_tienda_en_negocio(
        &self,
        empresa_id: &str,
        tienda_id: &str,
        negocio_id: Option<&str>,
    ) -> Result<(), ApiError> {
        let tienda = self
            .stores
            .obtener(tienda_id)
            .await?
            .ok_or_else(|| ApiError::no_encontrado("Tienda", tienda_id))?;
        if tienda.empresa_id != empresa_id {
            return Err(ApiError::no_encontrado("Tienda", tienda_id));
        }
        if let (Some(tienda_negocio), Some(negocio)) = (tienda.negocio_id.as_deref(), negocio_id) {
            if tienda_negocio != negocio {
                return Err(ApiError::dominio(
                    "NEGOCIO_INCOHERENTE",
                    "La tienda pertenece a otro negocio.",
                ));
            }
        }
        Ok(())
    }

    async fn validar_catalogo_permisos(&self, permisos: &Value) -> Result<(), ApiError> {
        let acciones: Vec<String> = permisos
            .get("acciones")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let encontrados = sqlx::query_scalar::<_, String>(
            "SELECT codigo FROM identity.permisos
              WHERE codigo = ANY($1::text[]) AND activo = true",
        )
        .bind(&acciones)
        .fetch_all(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        let faltantes: Vec<&str> = acciones
            .iter()
            .map(String::as_str)
            .filter(|accion| !encontrados.iter().any(|codigo| codigo == accion))
            .collect();
        if !faltantes.is_empty() {
            return Err(ApiError::dominio(
                "PERMISO_INVALIDO",
                format!(
                    "Acciones no registradas en el catálogo: {}.",
                    faltantes.join(", ")
                ),
            ));
        }
        Ok(())
    }
}
