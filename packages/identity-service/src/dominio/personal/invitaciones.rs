use super::comunes::*;
use super::prelude::*;
use super::*;
use serde_json::json;

impl Personal {
    pub async fn crear_invitacion(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        datos: CrearInvitacion,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let correo = validar_correo_invitacion(&datos.correo)?;
        let rol_negocio = self
            .assert_rol(empresa_id, &datos.rol_empresa_id, true)
            .await?;
        let rol_codigo = self.codigo_rol(empresa_id, &datos.rol_empresa_id).await?;
        if let Some(tienda_id) = datos.tienda_id.as_deref() {
            self.assert_tienda(empresa_id, tienda_id).await?;
        }
        let puesto_negocio = if let Some(puesto_id) = datos.puesto_id.as_deref() {
            self.assert_puesto(empresa_id, puesto_id, datos.tienda_id.as_deref())
                .await?
        } else {
            None
        };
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
        if !contexto.empresa_global {
            if rol_codigo == ROL_EMPRESARIO {
                return Err(ApiError::acceso_denegado(
                    "Solo el empresario puede invitar con el rol empresario.",
                ));
            }
            let permitidos = contexto.permisos_en(negocio_id.as_deref());
            for permiso in self.permisos_rol(empresa_id, &datos.rol_empresa_id).await? {
                if !permitidos.contains(&permiso) {
                    return Err(ApiError::acceso_denegado(
                        "Un rol de negocio no puede invitar con permisos que no posee.",
                    ));
                }
            }
        }
        validar_alcance_negocio(negocio_id.as_deref(), rol_negocio.as_deref(), "rol")?;
        validar_alcance_negocio(negocio_id.as_deref(), puesto_negocio.as_deref(), "puesto")?;
        let participacion = datos
            .participacion_porcentaje
            .map(validar_participacion)
            .transpose()?;
        let mut metadata = datos.metadata.clone().unwrap_or_else(|| json!({}));
        if let Some(porcentaje) = participacion {
            if let Some(objeto) = metadata.as_object_mut() {
                objeto.insert("participacion_porcentaje".into(), json!(porcentaje));
            }
        }
        let token = token_aleatorio();
        let expira = Utc::now() + Duration::hours(TOKEN_TTL_HORAS);
        let tipo = datos.tipo.as_deref().unwrap_or("invitacion");
        if tipo != "invitacion" && tipo != "contratacion" {
            return Err(ApiError::validacion(json!([
                {"campo": "tipo", "restricciones": ["isIn"]}
            ])));
        }
        let canal = datos.canal.as_deref().unwrap_or("email");
        if canal != "email" && canal != "whatsapp" {
            return Err(ApiError::validacion(json!([
                {"campo": "canal", "restricciones": ["isIn"]}
            ])));
        }
        if let Some(objeto) = metadata.as_object_mut() {
            objeto.insert("canal".into(), json!(canal));
        }
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let cuenta: Option<Option<Uuid>> = sqlx::query_scalar(
            "SELECT tenant_id FROM identity.usuarios WHERE LOWER(correo) = LOWER($1)",
        )
        .bind(&correo)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?;
        if let Some(Some(tenant)) = cuenta {
            if tenant.to_string() != empresa_id {
                return Err(ApiError::nueva(
                    "CUENTA_EN_OTRA_EMPRESA",
                    "El correo pertenece a una cuenta de otra empresa.",
                    StatusCode::CONFLICT,
                ));
            }
        }
        marcar_invitaciones_expiradas(&mut tx, empresa_id).await?;
        let fila = sqlx::query(
            "WITH creada AS (
               INSERT INTO identity.invitaciones_personal
                 (empresa_id, correo, nombre, tipo, rol_empresa_id, tienda_id,
                  puesto_id, negocio_id, metadata, token_hash, expira_en,
                  creada_por_usuario_id)
               VALUES ($1::uuid, $2, $3, $4, $5::uuid, $6::uuid, $7::uuid,
                       $8::uuid, COALESCE($9::jsonb, '{}'::jsonb), $10, $11, $12::uuid)
               RETURNING id, empresa_id, correo, nombre, tipo, rol_empresa_id,
                         tienda_id, puesto_id, negocio_id, estado, expira_en,
                         metadata
             )
             SELECT to_jsonb(c) || jsonb_build_object(
                      'rol_nombre', r.nombre,
                      'empresa_nombre', e.nombre
                    ) AS datos
               FROM creada c
               JOIN identity.roles_empresa r ON r.id = c.rol_empresa_id
               JOIN identity.empresas e ON e.id = c.empresa_id",
        )
        .bind(empresa_id)
        .bind(&correo)
        .bind(
            datos
                .nombre
                .as_deref()
                .map(str::trim)
                .filter(|v| !v.is_empty()),
        )
        .bind(tipo)
        .bind(&datos.rol_empresa_id)
        .bind(datos.tienda_id.as_deref())
        .bind(datos.puesto_id.as_deref())
        .bind(negocio_id.as_deref())
        .bind(metadata)
        .bind(hash_token(&token))
        .bind(expira)
        .bind(&actor.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(conflicto_invitacion)?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_id.as_deref(),
            "invitacion.creada",
            "invitacion_personal",
            None,
            json!({
                "correo": correo,
                "rol_empresa_id": datos.rol_empresa_id,
                "tipo": tipo,
                "canal": canal,
            }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        let fila = fila
            .ok_or_else(|| ApiError::conflicto("No se pudo generar el enlace de incorporación."))?;
        let datos_invitacion: Value = fila.try_get("datos").map_err(interno)?;
        let datos_invitacion = con_participacion_invitacion(datos_invitacion);
        let mut datos_invitacion = con_canal_invitacion(datos_invitacion);
        let url = format!("{}/incorporacion/{token}", self.frontend_url);
        let correo_enviado = if canal == "email" {
            self.enviar_invitacion(&datos_invitacion, &url).await
        } else {
            false
        };
        if let Some(objeto) = datos_invitacion.as_object_mut() {
            objeto.insert("url_invitacion".into(), json!(url));
            objeto.insert("correo_enviado".into(), json!(correo_enviado));
        }
        Ok(normalizar_fechas(datos_invitacion, &["expira_en"]))
    }

    pub async fn listar_invitaciones(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
    ) -> Result<Vec<Value>, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        Self::exigir_lectura(&contexto)?;
        let empresa_global = contexto.empresa_global;
        let negocio_id = contexto.negocio_id.clone();
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        marcar_invitaciones_expiradas(&mut tx, empresa_id).await?;
        let filas = sqlx::query(
            "SELECT to_jsonb(i) || jsonb_build_object('rol_nombre', r.nombre) AS datos
               FROM identity.invitaciones_personal i
               JOIN identity.roles_empresa r ON r.id = i.rol_empresa_id
              WHERE i.empresa_id = $1::uuid
                AND ($2::boolean
                     OR i.negocio_id IS NULL
                     OR ($3::uuid IS NOT NULL AND i.negocio_id = $3::uuid))
              ORDER BY i.creada_en DESC",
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
                let datos = con_participacion_invitacion(datos);
                let datos = con_canal_invitacion(datos);
                Ok(normalizar_fechas(datos, &["expira_en", "creada_en"]))
            })
            .collect()
    }

    pub async fn revocar_invitacion(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        invitacion_id: &str,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        marcar_invitaciones_expiradas(&mut tx, empresa_id).await?;
        let invitacion = sqlx::query(
            "SELECT negocio_id FROM identity.invitaciones_personal
              WHERE id = $1::uuid AND empresa_id = $2::uuid AND estado = 'pendiente'",
        )
        .bind(invitacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Invitación", invitacion_id))?;
        let negocio_id: Option<Uuid> = invitacion.try_get("negocio_id").map_err(interno)?;
        Self::exigir_gestion(&contexto, negocio_id.map(|id| id.to_string()).as_deref())?;
        let fila = sqlx::query(
            "UPDATE identity.invitaciones_personal
                SET estado = 'revocada', revocada_en = NOW()
              WHERE id = $1::uuid AND empresa_id = $2::uuid AND estado = 'pendiente'
              RETURNING id",
        )
        .bind(invitacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Invitación", invitacion_id))?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_id.map(|id| id.to_string()).as_deref(),
            "invitacion.revocada",
            "invitacion_personal",
            Some(invitacion_id),
            json!({}),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        let _: Uuid = fila.try_get("id").map_err(interno)?;
        Ok(json!({ "ok": true }))
    }

    pub async fn reenviar_invitacion(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        invitacion_id: &str,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        marcar_invitaciones_expiradas(&mut tx, empresa_id).await?;
        let actual = sqlx::query(
            "SELECT i.negocio_id, i.estado, r.nombre AS rol_nombre,
                    e.nombre AS empresa_nombre
               FROM identity.invitaciones_personal i
               JOIN identity.roles_empresa r ON r.id = i.rol_empresa_id
               JOIN identity.empresas e ON e.id = i.empresa_id
              WHERE i.id = $1::uuid AND i.empresa_id = $2::uuid
              FOR UPDATE OF i",
        )
        .bind(invitacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Invitación", invitacion_id))?;
        let negocio_id: Option<Uuid> = actual.try_get("negocio_id").map_err(interno)?;
        let negocio_texto = negocio_id.map(|id| id.to_string());
        Self::exigir_gestion(&contexto, negocio_texto.as_deref())?;
        let estado: String = actual.try_get("estado").map_err(interno)?;
        if estado != "pendiente" && estado != "expirada" {
            return Err(ApiError::nueva(
                "INVITACION_NO_REENVIABLE",
                "Solo se puede reenviar una invitación pendiente o expirada.",
                StatusCode::CONFLICT,
            ));
        }
        let rol_nombre: String = actual.try_get("rol_nombre").map_err(interno)?;
        let empresa_nombre: String = actual.try_get("empresa_nombre").map_err(interno)?;
        let token = token_aleatorio();
        let expira = Utc::now() + Duration::hours(TOKEN_TTL_HORAS);
        let fila = sqlx::query(
            "UPDATE identity.invitaciones_personal
                SET estado = 'pendiente', token_hash = $3, expira_en = $4,
                    revocada_en = NULL
              WHERE id = $1::uuid AND empresa_id = $2::uuid
              RETURNING to_jsonb(invitaciones_personal) ||
                jsonb_build_object('rol_nombre', $5, 'empresa_nombre', $6) AS datos",
        )
        .bind(invitacion_id)
        .bind(empresa_id)
        .bind(hash_token(&token))
        .bind(expira)
        .bind(&rol_nombre)
        .bind(&empresa_nombre)
        .fetch_optional(&mut *tx)
        .await
        .map_err(conflicto_invitacion)?
        .ok_or_else(|| ApiError::no_encontrado("Invitación", invitacion_id))?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_texto.as_deref(),
            "invitacion.reenviada",
            "invitacion_personal",
            Some(invitacion_id),
            json!({ "estado_anterior": estado }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        let datos = con_participacion_invitacion(datos);
        let mut datos = con_canal_invitacion(datos);
        let canal = datos
            .get("canal")
            .and_then(Value::as_str)
            .unwrap_or("email")
            .to_string();
        let url = format!("{}/incorporacion/{token}", self.frontend_url);
        let correo_enviado = if canal == "email" {
            self.enviar_invitacion(&datos, &url).await
        } else {
            false
        };
        if let Some(objeto) = datos.as_object_mut() {
            objeto.insert("url_invitacion".into(), json!(url));
            objeto.insert("correo_enviado".into(), json!(correo_enviado));
        }
        Ok(normalizar_fechas(datos, &["expira_en", "creada_en"]))
    }

    pub async fn actualizar_invitacion(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        invitacion_id: &str,
        datos: ActualizarInvitacion,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        marcar_invitaciones_expiradas(&mut tx, empresa_id).await?;
        let actual = sqlx::query(
            "SELECT i.correo, i.nombre, i.tipo, i.rol_empresa_id, i.tienda_id,
                    i.puesto_id, i.negocio_id, i.metadata, i.estado,
                    r.codigo AS rol_codigo, r.negocio_id AS rol_negocio_id
               FROM identity.invitaciones_personal i
               JOIN identity.roles_empresa r ON r.id = i.rol_empresa_id
              WHERE i.id = $1::uuid AND i.empresa_id = $2::uuid
              FOR UPDATE OF i",
        )
        .bind(invitacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Invitación", invitacion_id))?;
        let correo: String = actual.try_get("correo").map_err(interno)?;
        let nombre_actual: Option<String> = actual.try_get("nombre").map_err(interno)?;
        let tipo_actual: String = actual.try_get("tipo").map_err(interno)?;
        let rol_actual_id: Uuid = actual.try_get("rol_empresa_id").map_err(interno)?;
        let tienda_actual: Option<Uuid> = actual.try_get("tienda_id").map_err(interno)?;
        let puesto_actual: Option<Uuid> = actual.try_get("puesto_id").map_err(interno)?;
        let negocio_id: Option<Uuid> = actual.try_get("negocio_id").map_err(interno)?;
        let metadata_actual: Value = actual.try_get("metadata").map_err(interno)?;
        let estado: String = actual.try_get("estado").map_err(interno)?;
        let rol_codigo_actual: String = actual.try_get("rol_codigo").map_err(interno)?;
        let rol_negocio_actual: Option<Uuid> = actual.try_get("rol_negocio_id").map_err(interno)?;
        let negocio_texto = negocio_id.map(|id| id.to_string());
        Self::exigir_gestion(&contexto, negocio_texto.as_deref())?;
        if estado != "pendiente" {
            return Err(ApiError::nueva(
                "INVITACION_NO_PENDIENTE",
                "Solo se puede editar una invitación pendiente.",
                StatusCode::CONFLICT,
            ));
        }
        let rol_actual_texto = rol_actual_id.to_string();
        let rol_deseado_id = datos
            .rol_empresa_id
            .clone()
            .unwrap_or_else(|| rol_actual_texto.clone());
        let cambio_rol = rol_deseado_id != rol_actual_texto;
        let (rol_codigo, rol_negocio) = if cambio_rol {
            let rol_negocio = self.assert_rol(empresa_id, &rol_deseado_id, true).await?;
            let rol_codigo = self.codigo_rol(empresa_id, &rol_deseado_id).await?;
            (rol_codigo, rol_negocio)
        } else {
            (
                rol_codigo_actual,
                rol_negocio_actual.map(|id| id.to_string()),
            )
        };
        if !contexto.empresa_global {
            if rol_codigo == ROL_EMPRESARIO {
                return Err(ApiError::acceso_denegado(
                    "Solo el empresario puede invitar con el rol empresario.",
                ));
            }
            if cambio_rol {
                let permitidos = contexto.permisos_en(negocio_texto.as_deref());
                for permiso in self.permisos_rol(empresa_id, &rol_deseado_id).await? {
                    if !permitidos.contains(&permiso) {
                        return Err(ApiError::acceso_denegado(
                            "Un rol de negocio no puede invitar con permisos que no posee.",
                        ));
                    }
                }
            }
        }
        if negocio_id.is_none() && rol_negocio.is_some() {
            return Err(ApiError::dominio(
                "NEGOCIO_INCOHERENTE",
                "El rol pertenece a un negocio y la invitación es transversal.",
            ));
        }
        validar_alcance_negocio(negocio_texto.as_deref(), rol_negocio.as_deref(), "rol")?;
        let tipo = datos.tipo.clone().unwrap_or(tipo_actual);
        if tipo != "invitacion" && tipo != "contratacion" {
            return Err(ApiError::validacion(json!([
                {"campo": "tipo", "restricciones": ["isIn"]}
            ])));
        }
        let nombre = match datos.nombre {
            Some(Some(valor)) => {
                let limpio = valor.trim().to_string();
                if !(2..=120).contains(&limpio.chars().count()) {
                    return Err(ApiError::dominio(
                        "NOMBRE_INVALIDO",
                        "El nombre debe tener entre 2 y 120 caracteres.",
                    ));
                }
                Some(limpio)
            }
            Some(None) => None,
            None => nombre_actual,
        };
        let tienda_actual_texto = tienda_actual.map(|id| id.to_string());
        let tienda_deseada = match datos.tienda_id.clone() {
            Some(Some(id)) => Some(id),
            Some(None) => None,
            None => tienda_actual_texto.clone(),
        };
        if let Some(tienda_id) = tienda_deseada.as_deref() {
            if Some(tienda_id) != tienda_actual_texto.as_deref() {
                self.assert_tienda(empresa_id, tienda_id).await?;
            }
        }
        let puesto_actual_texto = puesto_actual.map(|id| id.to_string());
        let puesto_deseado = match datos.puesto_id.clone() {
            Some(Some(id)) => Some(id),
            Some(None) => None,
            None => puesto_actual_texto.clone(),
        };
        let puesto_negocio = if let Some(puesto_id) = puesto_deseado.as_deref() {
            if Some(puesto_id) != puesto_actual_texto.as_deref() {
                self.assert_puesto(empresa_id, puesto_id, tienda_deseada.as_deref())
                    .await?
            } else {
                None
            }
        } else {
            None
        };
        if negocio_id.is_none() && puesto_negocio.is_some() {
            return Err(ApiError::dominio(
                "NEGOCIO_INCOHERENTE",
                "El puesto pertenece a un negocio y la invitación es transversal.",
            ));
        }
        validar_alcance_negocio(
            negocio_texto.as_deref(),
            puesto_negocio.as_deref(),
            "puesto",
        )?;
        let mut metadata = metadata_actual;
        if !metadata.is_object() {
            metadata = json!({});
        }
        if let Some(cambio) = datos.participacion_porcentaje {
            if let Some(objeto) = metadata.as_object_mut() {
                match cambio {
                    Some(valor) => {
                        let valor = validar_participacion(valor)?;
                        objeto.insert("participacion_porcentaje".into(), json!(valor));
                    }
                    None => {
                        objeto.remove("participacion_porcentaje");
                    }
                }
            }
        }
        let participacion = participacion_metadata(&metadata);
        let fila = sqlx::query(
            "WITH actualizada AS (
               UPDATE identity.invitaciones_personal
                  SET nombre = $1, tipo = $2, rol_empresa_id = $3::uuid,
                      tienda_id = $4::uuid, puesto_id = $5::uuid,
                      metadata = $6::jsonb
                WHERE id = $7::uuid AND empresa_id = $8::uuid
                RETURNING *
             )
             SELECT to_jsonb(a) || jsonb_build_object(
                      'rol_nombre', r.nombre,
                      'empresa_nombre', e.nombre
                    ) AS datos
               FROM actualizada a
               JOIN identity.roles_empresa r ON r.id = a.rol_empresa_id
               JOIN identity.empresas e ON e.id = a.empresa_id",
        )
        .bind(nombre.as_deref())
        .bind(&tipo)
        .bind(&rol_deseado_id)
        .bind(tienda_deseada.as_deref())
        .bind(puesto_deseado.as_deref())
        .bind(&metadata)
        .bind(invitacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Invitación", invitacion_id))?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_texto.as_deref(),
            "invitacion.actualizada",
            "invitacion_personal",
            Some(invitacion_id),
            json!({
                "correo": correo,
                "rol_empresa_id": rol_deseado_id,
                "tipo": tipo,
                "participacion_porcentaje": participacion,
            }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        let datos = con_participacion_invitacion(datos);
        let datos = con_canal_invitacion(datos);
        Ok(normalizar_fechas(datos, &["expira_en", "creada_en"]))
    }

    pub async fn eliminar_invitacion(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        invitacion_id: &str,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        marcar_invitaciones_expiradas(&mut tx, empresa_id).await?;
        let actual = sqlx::query(
            "SELECT correo, estado, negocio_id
               FROM identity.invitaciones_personal
              WHERE id = $1::uuid AND empresa_id = $2::uuid
              FOR UPDATE",
        )
        .bind(invitacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Invitación", invitacion_id))?;
        let correo: String = actual.try_get("correo").map_err(interno)?;
        let estado: String = actual.try_get("estado").map_err(interno)?;
        let negocio_id: Option<Uuid> = actual.try_get("negocio_id").map_err(interno)?;
        let negocio_texto = negocio_id.map(|id| id.to_string());
        Self::exigir_gestion(&contexto, negocio_texto.as_deref())?;
        if estado == "pendiente" {
            return Err(ApiError::nueva(
                "INVITACION_PENDIENTE",
                "Revoca la invitación pendiente antes de eliminarla.",
                StatusCode::CONFLICT,
            ));
        }
        sqlx::query(
            "DELETE FROM identity.invitaciones_personal
              WHERE id = $1::uuid AND empresa_id = $2::uuid",
        )
        .bind(invitacion_id)
        .bind(empresa_id)
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_texto.as_deref(),
            "invitacion.eliminada",
            "invitacion_personal",
            Some(invitacion_id),
            json!({ "correo": correo, "estado": estado }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        Ok(json!({ "ok": true, "id": invitacion_id }))
    }

    pub async fn consultar_invitacion(&self, token: &str) -> Result<Value, ApiError> {
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let datos = self.buscar_vigente(&mut tx, token, false).await?;
        tx.commit().await.map_err(interno)?;
        Ok(json!({
            "valida": true,
            "correo": datos.get("correo"),
            "nombre": datos.get("nombre"),
            "tipo": datos.get("tipo"),
            "empresa_nombre": datos.get("empresa_nombre"),
            "rol_nombre": datos.get("rol_nombre"),
            "tienda_id": datos.get("tienda_id"),
            "puesto_id": datos.get("puesto_id"),
            "expira_en": normalizar_fechas(datos.clone(), &["expira_en"])["expira_en"],
        }))
    }

    async fn enviar_invitacion(&self, datos: &Value, url: &str) -> bool {
        let nombre = datos
            .get("nombre")
            .and_then(Value::as_str)
            .filter(|valor| !valor.trim().is_empty())
            .unwrap_or("Hola");
        let empresa = texto(datos, "empresa_nombre");
        let rol = texto(datos, "rol_nombre");
        let nombre_html = escapar_html(nombre);
        let empresa_html = escapar_html(&empresa);
        let rol_html = escapar_html(&rol);
        let mensaje = EmailMessage {
            to: texto(datos, "correo"),
            subject: format!("Invitación a {empresa}"),
            text: format!(
                "{nombre}, te invitaron a unirte a {empresa} como {rol}. Acepta la invitación (válida 72 horas): {url}"
            ),
            html: Some(format!(
                "<p>{nombre_html}, te invitaron a unirte a <strong>{empresa_html}</strong> como {rol_html}.</p><p><a href=\"{url}\">Aceptar invitación</a> (válida 72 horas).</p>"
            )),
        };
        let email = Arc::clone(&self.email);
        let envio = tokio::task::spawn_blocking(move || email.enviar(&mensaje)).await;
        let enviado = matches!(envio, Ok(Ok(())));
        if !enviado {
            crate::logs::error(
                "identity.personal",
                crate::campos! { "msg": "email_invitacion_fallido" },
            );
        }
        enviado
    }

    pub(super) async fn buscar_vigente(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        token: &str,
        bloqueo: bool,
    ) -> Result<Value, ApiError> {
        let sufijo = if bloqueo { " FOR UPDATE OF i" } else { "" };
        let sql = format!(
            "SELECT to_jsonb(i) || jsonb_build_object(
                      'rol_nombre', r.nombre,
                      'rol_permisos', r.permisos,
                      'empresa_nombre', e.nombre
                    ) AS datos
               FROM identity.invitaciones_personal i
               JOIN identity.roles_empresa r ON r.id = i.rol_empresa_id
               JOIN identity.empresas e ON e.id = i.empresa_id
              WHERE i.token_hash = $1 AND e.estado = 'activa'{sufijo}"
        );
        let fila = sqlx::query(&sql)
            .bind(hash_token(token))
            .fetch_optional(&mut **tx)
            .await
            .map_err(interno)?;
        let Some(fila) = fila else {
            return Err(invitacion_no_valida());
        };
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        validar_vigente(&datos)?;
        Ok(datos)
    }
}
