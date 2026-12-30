use super::comunes::*;
use super::prelude::*;
use super::*;
use crate::auth::validar_contrasena;
use crate::crypto::hmac_sha256_hex;
use serde_json::json;

const TOKEN_TTL_HORAS_TIENDA: i64 = 168;
const ROL_VENDEDOR: &str = "vendedor";

fn firma_token(secreto: &str, id: &str) -> String {
    hmac_sha256_hex(
        secreto.as_bytes(),
        format!("invitacion-tienda:{id}").as_bytes(),
    )
}

fn iguales(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diferencia = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diferencia |= x ^ y;
    }
    diferencia == 0
}

pub(super) fn token_tienda(secreto: &str, id: &str) -> String {
    format!("{id}.{}", firma_token(secreto, id))
}

pub(super) fn id_desde_token(secreto: &str, token: &str) -> Option<String> {
    let (id, firma) = token.split_once('.')?;
    if Uuid::parse_str(id).is_err() || firma.len() != 64 {
        return None;
    }
    let esperada = firma_token(secreto, id);
    if !iguales(firma, &esperada) {
        return None;
    }
    Some(id.to_string())
}

fn validar_vigencia_tienda(datos: &Value) -> Result<(), ApiError> {
    let estado = datos.get("estado").and_then(Value::as_str).unwrap_or("");
    let expira = datos
        .get("expira_en")
        .and_then(Value::as_str)
        .and_then(|valor| chrono::DateTime::parse_from_rfc3339(valor).ok());
    if estado != "activa" || expira.is_none_or(|fecha| fecha.with_timezone(&Utc) <= Utc::now()) {
        return Err(invitacion_no_valida());
    }
    Ok(())
}

fn con_url_y_fechas(datos: Value, secreto: &str, frontend_url: &str) -> Value {
    let id = datos.get("id").and_then(Value::as_str).map(str::to_string);
    let mut datos = normalizar_fechas(datos, &["expira_en", "creada_en", "revocada_en"]);
    if let (Some(id), Some(objeto)) = (id, datos.as_object_mut()) {
        let token = token_tienda(secreto, &id);
        objeto.insert(
            "url_invitacion".into(),
            json!(format!("{frontend_url}/crear-tienda/{token}")),
        );
    }
    datos
}

fn permisos_vendedor() -> Value {
    json!({
        "version": 1,
        "acciones": PERMISOS_VENDEDOR,
    })
}

fn acciones_de_permisos(permisos: &Value) -> Vec<String> {
    permisos
        .get("acciones")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

impl Personal {
    pub async fn crear_invitacion_tienda(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        datos: CrearInvitacionTienda,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let objetivo = datos.negocio_id.or_else(|| contexto.negocio_id.clone());
        let negocio_id = self
            .negocios
            .resolver(empresa_id, objetivo.as_deref())
            .await?
            .ok_or_else(|| {
                ApiError::dominio(
                    "NEGOCIO_REQUERIDO",
                    "La empresa no tiene un negocio activo para asociar el enlace.",
                )
            })?;
        Self::exigir_gestion(&contexto, Some(&negocio_id))?;
        let expira = Utc::now() + Duration::hours(TOKEN_TTL_HORAS_TIENDA);
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        // Serializa la regeneración por negocio: siempre queda un único enlace
        // activo aunque dos personas generen uno a la vez.
        let bloqueado = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM identity.negocios WHERE id = $1::uuid FOR UPDATE",
        )
        .bind(&negocio_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?;
        if bloqueado.is_none() {
            return Err(ApiError::dominio(
                "NEGOCIO_REQUERIDO",
                "La empresa no tiene un negocio activo para asociar el enlace.",
            ));
        }
        sqlx::query(
            "UPDATE identity.invitaciones_tienda
                SET estado = 'revocada', revocada_en = NOW()
              WHERE empresa_id = $1::uuid AND negocio_id = $2::uuid
                AND estado = 'activa'",
        )
        .bind(empresa_id)
        .bind(&negocio_id)
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        let fila = sqlx::query(
            "INSERT INTO identity.invitaciones_tienda
               (empresa_id, negocio_id, creada_por_usuario_id, expira_en)
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4)
             RETURNING to_jsonb(invitaciones_tienda) AS datos",
        )
        .bind(empresa_id)
        .bind(&negocio_id)
        .bind(&actor.user_id)
        .bind(expira)
        .fetch_one(&mut *tx)
        .await
        .map_err(interno)?;
        let datos_invitacion: Value = fila.try_get("datos").map_err(interno)?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            empresa_id,
            Some(&negocio_id),
            "invitacion_tienda.creada",
            "invitacion_tienda",
            datos_invitacion.get("id").and_then(Value::as_str),
            json!({ "negocio_id": negocio_id }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        Ok(con_url_y_fechas(
            datos_invitacion,
            &self.token_secret,
            &self.frontend_url,
        ))
    }

    pub async fn listar_invitaciones_tienda(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        negocio_id: Option<&str>,
    ) -> Result<Vec<Value>, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        Self::exigir_lectura(&contexto)?;
        let filtro = match negocio_id {
            Some(id) if contexto.empresa_global => Some(
                self.negocios
                    .resolver(empresa_id, Some(id))
                    .await?
                    .ok_or_else(|| ApiError::no_encontrado("Negocio", id))?,
            ),
            Some(id) => {
                let resuelto = self
                    .negocios
                    .resolver(empresa_id, Some(id))
                    .await?
                    .ok_or_else(|| ApiError::no_encontrado("Negocio", id))?;
                if contexto.negocio_id.as_deref() != Some(resuelto.as_str()) {
                    return Err(ApiError::acceso_denegado(
                        "Tu rol no permite consultar los enlaces de otro negocio.",
                    ));
                }
                Some(resuelto)
            }
            None if !contexto.empresa_global => contexto.negocio_id.clone(),
            None => None,
        };
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let filas = sqlx::query(
            "SELECT to_jsonb(i) AS datos
               FROM identity.invitaciones_tienda i
              WHERE i.empresa_id = $1::uuid
                AND i.estado = 'activa'
                AND i.expira_en > NOW()
                AND ($2::uuid IS NULL OR i.negocio_id = $2::uuid)
              ORDER BY i.creada_en DESC
              LIMIT 20",
        )
        .bind(empresa_id)
        .bind(filtro.as_deref())
        .fetch_all(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        filas
            .iter()
            .map(|fila| {
                let datos: Value = fila.try_get("datos").map_err(interno)?;
                Ok(con_url_y_fechas(
                    datos,
                    &self.token_secret,
                    &self.frontend_url,
                ))
            })
            .collect()
    }

    pub async fn revocar_invitacion_tienda(
        &self,
        actor: &UsuarioContexto,
        empresa_id: &str,
        invitacion_id: &str,
    ) -> Result<Value, ApiError> {
        let contexto = self.contexto(actor, empresa_id).await?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let fila = sqlx::query(
            "SELECT negocio_id FROM identity.invitaciones_tienda
              WHERE id = $1::uuid AND empresa_id = $2::uuid
              FOR UPDATE",
        )
        .bind(invitacion_id)
        .bind(empresa_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Invitación de tienda", invitacion_id))?;
        let negocio_id: Uuid = fila.try_get("negocio_id").map_err(interno)?;
        let negocio_texto = negocio_id.to_string();
        Self::exigir_gestion(&contexto, Some(&negocio_texto))?;
        sqlx::query(
            "UPDATE identity.invitaciones_tienda
                SET estado = 'revocada', revocada_en = COALESCE(revocada_en, NOW())
              WHERE id = $1::uuid AND empresa_id = $2::uuid AND estado = 'activa'",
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
            Some(&negocio_texto),
            "invitacion_tienda.revocada",
            "invitacion_tienda",
            Some(invitacion_id),
            json!({}),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        Ok(json!({ "ok": true, "id": invitacion_id }))
    }

    pub async fn consultar_invitacion_tienda(&self, token: &str) -> Result<Value, ApiError> {
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let datos = self.buscar_vigente_tienda(&mut tx, token, false).await?;
        tx.commit().await.map_err(interno)?;
        Ok(json!({
            "valida": true,
            "empresa_nombre": datos.get("empresa_nombre"),
            "negocio_nombre": datos.get("negocio_nombre"),
            "expira_en": normalizar_fechas(datos, &["expira_en"])["expira_en"],
        }))
    }

    pub async fn aceptar_invitacion_tienda(
        &self,
        token: &str,
        datos: AceptarInvitacionTienda,
    ) -> Result<Value, ApiError> {
        let correo = validar_correo_invitacion(&datos.correo)?;
        let nombre = datos.nombre.trim();
        if !(2..=120).contains(&nombre.chars().count()) {
            return Err(ApiError::dominio(
                "NOMBRE_INVALIDO",
                "El nombre debe tener entre 2 y 120 caracteres.",
            ));
        }
        validar_contrasena(&datos.contrasena, &correo, nombre)?;
        let hash = hash_contrasena(&datos.contrasena)?;
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let invitacion = self.buscar_vigente_tienda(&mut tx, token, true).await?;
        let empresa_id = texto(&invitacion, "empresa_id");
        let negocio_id = texto(&invitacion, "negocio_id");
        let invitacion_id = texto(&invitacion, "id");
        let creada_por = texto(&invitacion, "creada_por_usuario_id");
        let existente =
            sqlx::query("SELECT 1 FROM identity.usuarios WHERE LOWER(correo) = LOWER($1)")
                .bind(&correo)
                .fetch_optional(&mut *tx)
                .await
                .map_err(interno)?;
        if existente.is_some() {
            return Err(ApiError::nueva(
                "CORREO_YA_REGISTRADO",
                "El correo ya tiene una cuenta. Inicia sesión para continuar con el enlace.",
                StatusCode::CONFLICT,
            ));
        }
        let (rol_vendedor_id, permisos) =
            Self::rol_vendedor_en_tx(&mut tx, &empresa_id, &creada_por).await?;
        let fila = sqlx::query(
            "INSERT INTO identity.usuarios
               (nombre, correo, contrasena_hash, rol, tenant_id)
             VALUES ($1, $2, $3, 'vendedor', $4::uuid)
             RETURNING id, creado_en",
        )
        .bind(nombre)
        .bind(&correo)
        .bind(hash)
        .bind(&empresa_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(conflicto_correo_registrado)?;
        let usuario_id: Uuid = fila.try_get("id").map_err(interno)?;
        let creado_en: DateTime<Utc> = fila.try_get("creado_en").map_err(interno)?;
        let usuario_texto = usuario_id.to_string();
        Self::insertar_asignacion_vendedor_en_tx(
            &mut tx,
            &empresa_id,
            &usuario_texto,
            &negocio_id,
            &rol_vendedor_id,
        )
        .await?;
        sqlx::query(
            "UPDATE identity.invitaciones_tienda
                SET usos = usos + 1
              WHERE id = $1::uuid",
        )
        .bind(&invitacion_id)
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        auditoria::registrar(
            &mut tx,
            &usuario_texto,
            &empresa_id,
            Some(&negocio_id),
            "invitacion_tienda.aceptada",
            "invitacion_tienda",
            Some(&invitacion_id),
            json!({ "correo": correo }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;

        let usuario = Usuario {
            id: usuario_texto.clone(),
            nombre: nombre.to_string(),
            correo: correo.clone(),
            telefono: None,
            rol: ROL_VENDEDOR.to_string(),
            tenant_id: Some(empresa_id),
            personal_id: None,
            rol_empresa_id: Some(rol_vendedor_id.clone()),
            negocio_id: Some(negocio_id.clone()),
            tienda_id: None,
            logistics_company_id: None,
            permisos: permisos.clone(),
            avatar_objeto_id: None,
            avatar_url: None,
            creado_en: iso_ms(creado_en),
        };
        // Aceptar el enlace prueba el control del correo con el que se crea.
        self.auth.marcar_correo_verificado(&usuario_texto).await?;
        let sesion = self.auth.crear_sesion(&usuario).await?;
        let mut salida = serde_json::to_value(&sesion).map_err(|_| ApiError::interno())?;
        if let Some(objeto) = salida.get_mut("usuario").and_then(Value::as_object_mut) {
            objeto.insert("rol_empresa_id".into(), json!(rol_vendedor_id));
            objeto.insert("negocio_id".into(), json!(negocio_id));
            objeto.insert("tienda_id".into(), Value::Null);
        }
        Ok(salida)
    }

    pub async fn aceptar_invitacion_tienda_existente(
        &self,
        token: &str,
        actor: &UsuarioContexto,
    ) -> Result<Value, ApiError> {
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let invitacion = self.buscar_vigente_tienda(&mut tx, token, true).await?;
        let empresa_id = texto(&invitacion, "empresa_id");
        let negocio_id = texto(&invitacion, "negocio_id");
        let invitacion_id = texto(&invitacion, "id");
        let creada_por = texto(&invitacion, "creada_por_usuario_id");
        let actual = sqlx::query(
            "SELECT id, rol, tenant_id FROM identity.usuarios
              WHERE id = $1::uuid FOR UPDATE",
        )
        .bind(&actor.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_autorizado("El usuario de la sesión ya no existe."))?;
        let rol_actual: String = actual.try_get("rol").map_err(interno)?;
        let tenant_actual: Option<Uuid> = actual.try_get("tenant_id").map_err(interno)?;
        if let Some(tenant) = tenant_actual {
            if tenant.to_string() != empresa_id {
                return Err(ApiError::nueva(
                    "CUENTA_OTRA_EMPRESA",
                    "Tu cuenta pertenece a otra empresa. Crea una cuenta nueva para este enlace.",
                    StatusCode::CONFLICT,
                ));
            }
        }

        let mut asignacion_nueva = false;
        if rol_actual != "empresario" {
            let (rol_vendedor_id, _) =
                Self::rol_vendedor_en_tx(&mut tx, &empresa_id, &creada_por).await?;
            sqlx::query(
                "UPDATE identity.usuarios
                    SET tenant_id = COALESCE(tenant_id, $2::uuid),
                        rol = 'vendedor',
                        actualizado_en = NOW()
                  WHERE id = $1::uuid",
            )
            .bind(&actor.user_id)
            .bind(&empresa_id)
            .execute(&mut *tx)
            .await
            .map_err(interno)?;
            asignacion_nueva = Self::insertar_asignacion_vendedor_si_falta_en_tx(
                &mut tx,
                &empresa_id,
                &actor.user_id,
                &negocio_id,
                &rol_vendedor_id,
            )
            .await?;
        } else if tenant_actual.is_none() {
            sqlx::query(
                "UPDATE identity.usuarios
                    SET tenant_id = $2::uuid, actualizado_en = NOW()
                  WHERE id = $1::uuid",
            )
            .bind(&actor.user_id)
            .bind(&empresa_id)
            .execute(&mut *tx)
            .await
            .map_err(interno)?;
        }
        if asignacion_nueva {
            sqlx::query(
                "UPDATE identity.invitaciones_tienda SET usos = usos + 1
                  WHERE id = $1::uuid",
            )
            .bind(&invitacion_id)
            .execute(&mut *tx)
            .await
            .map_err(interno)?;
        }
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            &empresa_id,
            Some(&negocio_id),
            "invitacion_tienda.aceptada_existente",
            "invitacion_tienda",
            Some(&invitacion_id),
            json!({}),
        )
        .await?;
        tx.commit().await.map_err(interno)?;
        self.auth.marcar_correo_verificado(&actor.user_id).await?;
        let sesion = self.auth.crear_sesion_para(&actor.user_id).await?;
        let mut salida = serde_json::to_value(&sesion).map_err(|_| ApiError::interno())?;
        if let Some(objeto) = salida.get_mut("usuario").and_then(Value::as_object_mut) {
            objeto.insert("negocio_id".into(), json!(negocio_id));
        }
        Ok(salida)
    }

    async fn buscar_vigente_tienda(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        token: &str,
        bloqueo: bool,
    ) -> Result<Value, ApiError> {
        let Some(id) = id_desde_token(&self.token_secret, token) else {
            return Err(invitacion_no_valida());
        };
        let sufijo = if bloqueo { " FOR UPDATE OF i" } else { "" };
        let sql = format!(
            "SELECT to_jsonb(i) || jsonb_build_object(
                      'empresa_nombre', e.nombre,
                      'negocio_nombre', n.nombre
                    ) AS datos
               FROM identity.invitaciones_tienda i
               JOIN identity.empresas e ON e.id = i.empresa_id AND e.estado = 'activa'
               JOIN identity.negocios n ON n.id = i.negocio_id AND n.estado = 'activo'
              WHERE i.id = $1::uuid{sufijo}"
        );
        let fila = sqlx::query(&sql)
            .bind(&id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(interno)?;
        let Some(fila) = fila else {
            return Err(invitacion_no_valida());
        };
        let datos: Value = fila.try_get("datos").map_err(interno)?;
        validar_vigencia_tienda(&datos)?;
        Ok(datos)
    }

    async fn rol_vendedor_en_tx(
        tx: &mut Transaction<'_, Postgres>,
        empresa_id: &str,
        creado_por: &str,
    ) -> Result<(String, Vec<String>), ApiError> {
        let existente = sqlx::query(
            "SELECT id, permisos FROM identity.roles_empresa
              WHERE empresa_id = $1::uuid AND codigo = 'vendedor' AND negocio_id IS NULL
              LIMIT 1",
        )
        .bind(empresa_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(interno)?;
        if let Some(fila) = existente {
            let id: Uuid = fila.try_get("id").map_err(interno)?;
            let permisos: Value = fila.try_get("permisos").map_err(interno)?;
            return Ok((id.to_string(), acciones_de_permisos(&permisos)));
        }
        let permisos = permisos_vendedor();
        let fila = sqlx::query(
            "INSERT INTO identity.roles_empresa
               (empresa_id, codigo, nombre, permisos, creado_por)
             VALUES ($1::uuid, 'vendedor', 'Vendedor', $2::jsonb, $3::uuid)
             ON CONFLICT DO NOTHING
             RETURNING id",
        )
        .bind(empresa_id)
        .bind(&permisos)
        .bind(creado_por)
        .fetch_optional(&mut **tx)
        .await
        .map_err(interno)?;
        if let Some(fila) = fila {
            let id: Uuid = fila.try_get("id").map_err(interno)?;
            return Ok((id.to_string(), acciones_de_permisos(&permisos)));
        }
        let existente = sqlx::query(
            "SELECT id, permisos FROM identity.roles_empresa
              WHERE empresa_id = $1::uuid AND codigo = 'vendedor' AND negocio_id IS NULL
              LIMIT 1",
        )
        .bind(empresa_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(interno)?;
        let id: Uuid = existente.try_get("id").map_err(interno)?;
        let permisos: Value = existente.try_get("permisos").map_err(interno)?;
        Ok((id.to_string(), acciones_de_permisos(&permisos)))
    }

    async fn insertar_asignacion_vendedor_en_tx(
        tx: &mut Transaction<'_, Postgres>,
        empresa_id: &str,
        usuario_id: &str,
        negocio_id: &str,
        rol_vendedor_id: &str,
    ) -> Result<(), ApiError> {
        sqlx::query(
            "INSERT INTO identity.asignaciones_personal
               (empresa_id, usuario_id, rol_empresa_id, negocio_id, estado, creado_por)
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, 'activa', $2::uuid)",
        )
        .bind(empresa_id)
        .bind(usuario_id)
        .bind(rol_vendedor_id)
        .bind(negocio_id)
        .execute(&mut **tx)
        .await
        .map_err(interno)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn insertar_asignacion_vendedor_si_falta_en_tx(
        tx: &mut Transaction<'_, Postgres>,
        empresa_id: &str,
        usuario_id: &str,
        negocio_id: &str,
        rol_vendedor_id: &str,
    ) -> Result<bool, ApiError> {
        let existente = sqlx::query(
            "SELECT 1 FROM identity.asignaciones_personal
              WHERE empresa_id = $1::uuid AND usuario_id = $2::uuid
                AND rol_empresa_id = $3::uuid AND negocio_id = $4::uuid
                AND estado = 'activa'
              LIMIT 1",
        )
        .bind(empresa_id)
        .bind(usuario_id)
        .bind(rol_vendedor_id)
        .bind(negocio_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(interno)?;
        if existente.is_some() {
            return Ok(false);
        }
        Self::insertar_asignacion_vendedor_en_tx(
            tx,
            empresa_id,
            usuario_id,
            negocio_id,
            rol_vendedor_id,
        )
        .await?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::{id_desde_token, token_tienda};

    #[test]
    fn debe_firmar_y_validar_el_token_de_tienda() {
        let id = "11111111-1111-4111-8111-111111111111";
        let token = token_tienda("secreto", id);
        assert_eq!(id_desde_token("secreto", &token).as_deref(), Some(id));
        assert!(id_desde_token("otro", &token).is_none());
        assert!(id_desde_token("secreto", "no-es-token").is_none());
        assert!(id_desde_token("secreto", &format!("{id}.{}", "0".repeat(64))).is_none());
        assert!(id_desde_token("secreto", "no-uuid.abc").is_none());
    }
}
