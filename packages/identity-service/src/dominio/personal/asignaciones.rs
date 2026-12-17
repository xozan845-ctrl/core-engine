use super::comunes::*;
use super::prelude::*;
use super::*;
use serde_json::json;

impl Personal {
    pub async fn asignar(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        datos: AsignarPersonal,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        self.assert_miembro(empresa_id, &datos.usuario_id).await?;
        let rol_negocio = self
            .assert_rol(empresa_id, &datos.rol_empresa_id, true)
            .await?;
        let codigo_rol = self.codigo_rol(empresa_id, &datos.rol_empresa_id).await?;
        if !contexto.empresa_global {
            if datos.usuario_id == actor.user_id {
                return Err(ApiError::acceso_denegado(
                    "Un rol de negocio no puede asignarse permisos a si mismo.",
                ));
            }
            if codigo_rol == ROL_EMPRESARIO {
                return Err(ApiError::acceso_denegado(
                    "Solo el empresario puede asignar el rol empresario.",
                ));
            }
            let permitidos = contexto.permisos_en(
                datos
                    .negocio_id
                    .as_deref()
                    .or(contexto.negocio_id.as_deref()),
            );
            for permiso in self.permisos_rol(empresa_id, &datos.rol_empresa_id).await? {
                if !permitidos.contains(&permiso) {
                    return Err(ApiError::acceso_denegado(
                        "Un rol de negocio no puede asignar permisos que no posee.",
                    ));
                }
            }
        }
        if datos.tienda_id.is_none() && datos.puesto_id.is_none() {
            return Err(ApiError::dominio(
                "ALCANCE_REQUERIDO",
                "La asignación debe incluir tienda o puesto.",
            ));
        }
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
        validar_alcance_negocio(negocio_id.as_deref(), rol_negocio.as_deref(), "rol")?;
        validar_alcance_negocio(negocio_id.as_deref(), puesto_negocio.as_deref(), "puesto")?;
        let participacion = datos
            .participacion_porcentaje
            .map(validar_participacion)
            .transpose()?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let fila = sqlx::query(
            "INSERT INTO identity.asignaciones_personal AS a
               (empresa_id, usuario_id, rol_empresa_id, tienda_id, puesto_id,
                negocio_id, participacion_porcentaje, metadata, creado_por)
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid,
                     $7, COALESCE($8::jsonb, '{}'::jsonb), $9::uuid)
             RETURNING to_jsonb(a) AS datos",
        )
        .bind(empresa_id)
        .bind(&datos.usuario_id)
        .bind(&datos.rol_empresa_id)
        .bind(datos.tienda_id.as_deref())
        .bind(datos.puesto_id.as_deref())
        .bind(negocio_id.as_deref())
        .bind(participacion)
        .bind(datos.metadata.clone())
        .bind(&actor.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| {
            ApiError::dominio("ASIGNACION_FALLIDA", "No se pudo crear la asignación.")
        })?;
        if participacion.is_some() {
            sqlx::query(
                "UPDATE identity.usuarios
                    SET participacion_porcentaje = $2, actualizado_en = NOW()
                  WHERE id = $1::uuid",
            )
            .bind(&datos.usuario_id)
            .bind(participacion)
            .execute(&mut *tx)
            .await
            .map_err(interno)?;
        }
        let datos_fila: Value = fila.try_get("datos").map_err(interno)?;
        let asignacion_id = texto(&datos_fila, "id");
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_id.as_deref(),
            "asignacion.creada",
            "asignacion_personal",
            Some(&asignacion_id),
            json!({
                "usuario_id": datos.usuario_id,
                "rol_empresa_id": datos.rol_empresa_id,
                "participacion_porcentaje": participacion,
            }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        Ok(normalizar_fechas(
            datos_fila,
            &["inicia_en", "termina_en", "creado_en"],
        ))
    }

    pub async fn listar_asignaciones(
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
            "SELECT to_jsonb(a) || jsonb_build_object(
                      'usuario_nombre', u.nombre,
                      'usuario_correo', u.correo,
                      'rol_codigo', r.codigo,
                      'rol_nombre', r.nombre,
                      'puesto_nombre', p.nombre
                    ) AS datos
               FROM identity.asignaciones_personal a
               JOIN identity.usuarios u ON u.id = a.usuario_id
               JOIN identity.roles_empresa r ON r.id = a.rol_empresa_id
               LEFT JOIN identity.puestos_empresa p
                 ON p.id = a.puesto_id AND p.empresa_id = a.empresa_id
              WHERE a.empresa_id = $1::uuid
                AND ($2::boolean
                     OR a.negocio_id IS NULL
                     OR ($3::uuid IS NOT NULL AND a.negocio_id = $3::uuid))
              ORDER BY a.creado_en DESC",
        )
        .bind(empresa_id)
        .bind(empresa_global)
        .bind(negocio_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        let mut asignaciones: Vec<Value> = filas
            .iter()
            .map(|fila| {
                let datos: Value = fila.try_get("datos").map_err(interno)?;
                Ok(normalizar_fechas(
                    datos,
                    &["inicia_en", "termina_en", "creado_en"],
                ))
            })
            .collect::<Result<_, _>>()?;
        let ids: Vec<String> = asignaciones
            .iter()
            .filter_map(|fila| fila.get("tienda_id").and_then(Value::as_str))
            .map(str::to_string)
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        if ids.is_empty() {
            return Ok(asignaciones);
        }
        let tiendas = self.stores.por_ids(&ids).await?;
        let nombres: HashMap<String, String> = tiendas
            .unwrap_or_default()
            .into_iter()
            .map(|tienda| (tienda.id, tienda.nombre))
            .collect();
        for asignacion in &mut asignaciones {
            let tienda_id = asignacion
                .get("tienda_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            if let Some(tienda_id) = tienda_id {
                if let Some(objeto) = asignacion.as_object_mut() {
                    objeto.insert("tienda_nombre".into(), json!(nombres.get(&tienda_id)));
                }
            }
        }
        Ok(asignaciones)
    }

    pub async fn actualizar_asignacion(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        asignacion_id: &str,
        datos: ActualizarAsignacion,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let actualizar_participacion = datos.participacion_porcentaje.is_some();
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let actual = sqlx::query(
            "SELECT a.usuario_id, a.rol_empresa_id, a.tienda_id, a.puesto_id,
                    a.negocio_id, a.participacion_porcentaje, a.estado,
                    r.codigo AS rol_codigo, r.negocio_id AS rol_negocio_id
               FROM identity.asignaciones_personal a
               JOIN identity.roles_empresa r ON r.id = a.rol_empresa_id
              WHERE a.id = $1::uuid AND a.empresa_id = $2::uuid
              FOR UPDATE OF a",
        )
        .bind(asignacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Asignación", asignacion_id))?;
        let usuario_id: Uuid = actual.try_get("usuario_id").map_err(interno)?;
        let usuario_texto = usuario_id.to_string();
        let rol_actual_id: Uuid = actual.try_get("rol_empresa_id").map_err(interno)?;
        let tienda_actual: Option<Uuid> = actual.try_get("tienda_id").map_err(interno)?;
        let puesto_actual: Option<Uuid> = actual.try_get("puesto_id").map_err(interno)?;
        let negocio_id: Option<Uuid> = actual.try_get("negocio_id").map_err(interno)?;
        let participacion_actual: Option<i32> = actual
            .try_get("participacion_porcentaje")
            .map_err(interno)?;
        let estado_actual: String = actual.try_get("estado").map_err(interno)?;
        let rol_codigo_actual: String = actual.try_get("rol_codigo").map_err(interno)?;
        let rol_negocio_actual: Option<Uuid> = actual.try_get("rol_negocio_id").map_err(interno)?;
        let negocio_texto = negocio_id.map(|id| id.to_string());
        Self::exigir_gestion(&contexto, negocio_texto.as_deref())?;
        if usuario_texto == actor.user_id {
            return Err(ApiError::acceso_denegado(
                "No puedes modificar tu propia asignación.",
            ));
        }
        if estado_actual == "finalizada" {
            return Err(ApiError::nueva(
                "ASIGNACION_FINALIZADA",
                "La asignación está finalizada y no se puede modificar.",
                StatusCode::CONFLICT,
            ));
        }
        if !contexto.empresa_global && rol_codigo_actual == ROL_EMPRESARIO {
            return Err(ApiError::acceso_denegado(
                "Solo el empresario puede administrar asignaciones con rol empresario.",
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
            if !contexto.empresa_global {
                if rol_codigo == ROL_EMPRESARIO {
                    return Err(ApiError::acceso_denegado(
                        "Solo el empresario puede asignar el rol empresario.",
                    ));
                }
                let permitidos = contexto.permisos_en(negocio_texto.as_deref());
                for permiso in self.permisos_rol(empresa_id, &rol_deseado_id).await? {
                    if !permitidos.contains(&permiso) {
                        return Err(ApiError::acceso_denegado(
                            "Un rol de negocio no puede asignar permisos que no posee.",
                        ));
                    }
                }
            }
            (rol_codigo, rol_negocio)
        } else {
            (
                rol_codigo_actual.clone(),
                rol_negocio_actual.map(|id| id.to_string()),
            )
        };
        if negocio_id.is_none() && rol_negocio.is_some() {
            return Err(ApiError::dominio(
                "NEGOCIO_INCOHERENTE",
                "El rol pertenece a un negocio y la asignación es transversal.",
            ));
        }
        validar_alcance_negocio(negocio_texto.as_deref(), rol_negocio.as_deref(), "rol")?;
        let estado = datos
            .estado
            .clone()
            .unwrap_or_else(|| estado_actual.clone());
        if !["activa", "suspendida", "finalizada"].contains(&estado.as_str()) {
            return Err(ApiError::dominio(
                "ESTADO_INVALIDO",
                "El estado de la asignación no es válido.",
            ));
        }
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
                "El puesto pertenece a un negocio y la asignación es transversal.",
            ));
        }
        validar_alcance_negocio(
            negocio_texto.as_deref(),
            puesto_negocio.as_deref(),
            "puesto",
        )?;
        let participacion = match datos.participacion_porcentaje {
            Some(Some(valor)) => Some(validar_participacion(valor)?),
            Some(None) => None,
            None => participacion_actual,
        };
        let era_empresario_activo = rol_codigo_actual == ROL_EMPRESARIO
            && rol_negocio_actual.is_none()
            && estado_actual == "activa";
        let sigue_empresario_activo =
            rol_codigo == ROL_EMPRESARIO && rol_negocio.is_none() && estado == "activa";
        if era_empresario_activo && !sigue_empresario_activo {
            let otros = self
                .otros_empresarios_activos(&mut tx, empresa_id, asignacion_id)
                .await?;
            if otros == 0 {
                return Err(ApiError::nueva(
                    "ULTIMO_EMPRESARIO",
                    "No se puede quitar o degradar al último empresario activo de la empresa.",
                    StatusCode::CONFLICT,
                ));
            }
        }
        let fila = sqlx::query(
            "UPDATE identity.asignaciones_personal AS a
                SET rol_empresa_id = $1::uuid, tienda_id = $2::uuid,
                    puesto_id = $3::uuid, participacion_porcentaje = $4,
                    estado = $5,
                    termina_en = CASE
                      WHEN $5 = 'finalizada' THEN COALESCE(a.termina_en, NOW())
                      ELSE NULL
                    END
              WHERE a.id = $6::uuid AND a.empresa_id = $7::uuid
              RETURNING to_jsonb(a) AS datos",
        )
        .bind(&rol_deseado_id)
        .bind(tienda_deseada.as_deref())
        .bind(puesto_deseado.as_deref())
        .bind(participacion)
        .bind(&estado)
        .bind(asignacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Asignación", asignacion_id))?;
        if actualizar_participacion {
            sqlx::query(
                "UPDATE identity.usuarios
                    SET participacion_porcentaje = $2, actualizado_en = NOW()
                  WHERE id = $1::uuid",
            )
            .bind(&usuario_texto)
            .bind(participacion)
            .execute(&mut *tx)
            .await
            .map_err(interno)?;
        }
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_texto.as_deref(),
            "asignacion.actualizada",
            "asignacion_personal",
            Some(asignacion_id),
            json!({
                "usuario_id": usuario_texto,
                "rol_empresa_id": rol_deseado_id,
                "estado": estado,
                "participacion_porcentaje": participacion,
            }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        Ok(normalizar_fechas(
            datos,
            &["inicia_en", "termina_en", "creado_en"],
        ))
    }

    pub async fn finalizar_asignacion(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        asignacion_id: &str,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let actual = sqlx::query(
            "SELECT a.usuario_id, a.negocio_id, a.estado,
                    r.codigo AS rol_codigo, r.negocio_id AS rol_negocio_id
               FROM identity.asignaciones_personal a
               JOIN identity.roles_empresa r ON r.id = a.rol_empresa_id
              WHERE a.id = $1::uuid AND a.empresa_id = $2::uuid
              FOR UPDATE OF a",
        )
        .bind(asignacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Asignación", asignacion_id))?;
        let usuario_id: Uuid = actual.try_get("usuario_id").map_err(interno)?;
        let usuario_texto = usuario_id.to_string();
        let negocio_id: Option<Uuid> = actual.try_get("negocio_id").map_err(interno)?;
        let estado: String = actual.try_get("estado").map_err(interno)?;
        let rol_codigo: String = actual.try_get("rol_codigo").map_err(interno)?;
        let rol_negocio_id: Option<Uuid> = actual.try_get("rol_negocio_id").map_err(interno)?;
        let negocio_texto = negocio_id.map(|id| id.to_string());
        Self::exigir_gestion(&contexto, negocio_texto.as_deref())?;
        if usuario_texto == actor.user_id {
            return Err(ApiError::acceso_denegado(
                "No puedes quitar tu propia asignación.",
            ));
        }
        if estado == "finalizada" {
            return Err(ApiError::nueva(
                "ASIGNACION_FINALIZADA",
                "La asignación ya está finalizada.",
                StatusCode::CONFLICT,
            ));
        }
        if !contexto.empresa_global && rol_codigo == ROL_EMPRESARIO {
            return Err(ApiError::acceso_denegado(
                "Solo el empresario puede quitar asignaciones con rol empresario.",
            ));
        }
        if rol_codigo == ROL_EMPRESARIO && rol_negocio_id.is_none() && estado == "activa" {
            let otros = self
                .otros_empresarios_activos(&mut tx, empresa_id, asignacion_id)
                .await?;
            if otros == 0 {
                return Err(ApiError::nueva(
                    "ULTIMO_EMPRESARIO",
                    "No se puede quitar al último empresario activo de la empresa.",
                    StatusCode::CONFLICT,
                ));
            }
        }
        sqlx::query(
            "UPDATE identity.asignaciones_personal
                SET estado = 'finalizada', termina_en = NOW()
              WHERE id = $1::uuid AND empresa_id = $2::uuid",
        )
        .bind(asignacion_id)
        .bind(empresa_id)
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            negocio_texto.as_deref(),
            "asignacion.finalizada",
            "asignacion_personal",
            Some(asignacion_id),
            json!({ "usuario_id": usuario_texto, "rol_codigo": rol_codigo }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        Ok(json!({ "ok": true, "id": asignacion_id }))
    }

    pub async fn transferir(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        datos: TransferirPersonal,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        if !contexto.empresa_global {
            return Err(ApiError::acceso_denegado(
                "Solo un empresario transversal puede transferir personal entre negocios.",
            ));
        }
        let rol_negocio = self
            .assert_rol(empresa_id, &datos.rol_empresa_id, true)
            .await?;
        let destino = self
            .negocios
            .resolver(empresa_id, Some(&datos.destino_id))
            .await?;
        let origen = self
            .negocios
            .resolver(empresa_id, Some(&datos.origen_id))
            .await?;
        validar_alcance_negocio(destino.as_deref(), rol_negocio.as_deref(), "rol")?;
        let puesto_negocio = if let Some(puesto_id) = datos.puesto_id.as_deref() {
            self.assert_puesto(empresa_id, puesto_id, datos.tienda_id.as_deref())
                .await?
        } else {
            None
        };
        validar_alcance_negocio(destino.as_deref(), puesto_negocio.as_deref(), "puesto")?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let fila = sqlx::query(
            "UPDATE identity.asignaciones_personal AS a
                SET negocio_id = $1::uuid, rol_empresa_id = $2::uuid,
                    tienda_id = $3::uuid, puesto_id = $4::uuid
              WHERE a.empresa_id = $5::uuid AND a.usuario_id = $6::uuid
                AND a.negocio_id = $7::uuid AND a.estado = 'activa'
              RETURNING to_jsonb(a) AS datos",
        )
        .bind(destino.as_deref())
        .bind(&datos.rol_empresa_id)
        .bind(datos.tienda_id.as_deref())
        .bind(datos.puesto_id.as_deref())
        .bind(empresa_id)
        .bind(&datos.usuario_id)
        .bind(origen.as_deref())
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| {
            ApiError::no_encontrado(
                "Asignacion",
                &format!("{}:{}", datos.usuario_id, datos.origen_id),
            )
        })?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            destino.as_deref(),
            "personal.transferido",
            "asignacion_personal",
            Some(&datos.usuario_id),
            json!({ "origen_id": datos.origen_id, "destino_id": datos.destino_id }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        fila.try_get("datos").map_err(interno)
    }

    async fn otros_empresarios_activos(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        empresa_id: &str,
        asignacion_id: &str,
    ) -> Result<i64, ApiError> {
        sqlx::query_scalar(
            "SELECT COUNT(*)
               FROM identity.asignaciones_personal a
               JOIN identity.roles_empresa r ON r.id = a.rol_empresa_id
              WHERE a.empresa_id = $1::uuid AND a.id <> $2::uuid
                AND a.estado = 'activa'
                AND r.codigo = 'empresario' AND r.negocio_id IS NULL",
        )
        .bind(empresa_id)
        .bind(asignacion_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(interno)
    }

    async fn assert_miembro(&self, empresa_id: &str, usuario_id: &str) -> Result<(), ApiError> {
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let fila = sqlx::query(
            "SELECT 1 FROM identity.asignaciones_personal
              WHERE empresa_id = $1::uuid AND usuario_id = $2::uuid AND estado = 'activa'",
        )
        .bind(empresa_id)
        .bind(usuario_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        if fila.is_none() {
            return Err(ApiError::no_encontrado("Miembro", usuario_id));
        }
        Ok(())
    }

    pub(super) async fn codigo_rol(
        &self,
        empresa_id: &str,
        rol_id: &str,
    ) -> Result<String, ApiError> {
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let codigo: Option<String> = sqlx::query_scalar(
            "SELECT codigo FROM identity.roles_empresa
              WHERE id = $1::uuid AND empresa_id = $2::uuid AND activo = true",
        )
        .bind(rol_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        codigo.ok_or_else(|| ApiError::no_encontrado("Rol", rol_id))
    }

    pub(super) async fn permisos_rol(
        &self,
        empresa_id: &str,
        rol_id: &str,
    ) -> Result<Vec<String>, ApiError> {
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let permisos: Option<Value> = sqlx::query_scalar(
            "SELECT permisos FROM identity.roles_empresa
              WHERE id = $1::uuid AND empresa_id = $2::uuid AND activo = true",
        )
        .bind(rol_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        permisos
            .map(|valor| acciones_de(&valor))
            .ok_or_else(|| ApiError::no_encontrado("Rol", rol_id))
    }
}
