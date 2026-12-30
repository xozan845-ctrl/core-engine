use super::comunes::*;
use super::prelude::*;
use super::*;
use crate::auth::validar_contrasena;

impl Personal {
    pub async fn aceptar_invitacion(
        &self,
        token: &str,
        datos: AceptarInvitacion,
    ) -> Result<Value, ApiError> {
        let nombre = datos.nombre.trim();
        if !(2..=120).contains(&nombre.chars().count()) {
            return Err(ApiError::dominio(
                "NOMBRE_INVALIDO",
                "El nombre debe tener entre 2 y 120 caracteres.",
            ));
        }
        let nombre_usuario = nombre.to_string();
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let invitacion = self.buscar_vigente(&mut tx, token, true).await?;
        let correo = texto(&invitacion, "correo");
        validar_contrasena(&datos.contrasena, &correo, nombre)?;
        let hash = hash_contrasena(&datos.contrasena)?;
        let existente =
            sqlx::query("SELECT 1 FROM identity.usuarios WHERE LOWER(correo) = LOWER($1)")
                .bind(&correo)
                .fetch_optional(&mut *tx)
                .await
                .map_err(interno)?;
        if existente.is_some() {
            return Err(ApiError::nueva(
                "CORREO_YA_REGISTRADO",
                "El correo ya tiene una cuenta. Inicia sesión para aceptar la incorporación.",
                StatusCode::CONFLICT,
            ));
        }
        let empresa_id = texto(&invitacion, "empresa_id");
        let rol_empresa_id = texto(&invitacion, "rol_empresa_id");
        let tienda_id = invitacion
            .get("tienda_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let puesto_id = invitacion
            .get("puesto_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let negocio_id = invitacion
            .get("negocio_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let metadata = invitacion
            .get("metadata")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let permisos = invitacion
            .get("rol_permisos")
            .and_then(|valor| valor.get("acciones"))
            .and_then(Value::as_array)
            .map(|acciones| {
                acciones
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let fila = sqlx::query(
            "INSERT INTO identity.usuarios
               (nombre, correo, contrasena_hash, rol, tenant_id)
             VALUES ($1, $2, $3, 'operativo', $4::uuid)
             RETURNING id, nombre, correo, rol, tenant_id, creado_en",
        )
        .bind(nombre)
        .bind(&correo)
        .bind(hash)
        .bind(&empresa_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(conflicto_correo_registrado)?;
        let usuario_id: Uuid = fila.try_get("id").map_err(interno)?;
        sqlx::query(
            "INSERT INTO identity.asignaciones_personal AS a
               (empresa_id, usuario_id, rol_empresa_id, tienda_id, puesto_id,
                negocio_id, metadata, creado_por)
             VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid,
                     COALESCE($7::jsonb, '{}'::jsonb), $2::uuid)",
        )
        .bind(&empresa_id)
        .bind(usuario_id.to_string())
        .bind(&rol_empresa_id)
        .bind(tienda_id.as_deref())
        .bind(puesto_id.as_deref())
        .bind(negocio_id.as_deref())
        .bind(metadata)
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        sqlx::query(
            "UPDATE identity.invitaciones_personal
                SET estado = 'aceptada', aceptada_en = NOW(), aceptada_por_usuario_id = $1::uuid
              WHERE id = $2::uuid",
        )
        .bind(usuario_id.to_string())
        .bind(texto(&invitacion, "id"))
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        auditoria::registrar(
            &mut tx,
            &usuario_id.to_string(),
            &empresa_id,
            negocio_id.as_deref(),
            "invitacion.aceptada",
            "invitacion_personal",
            Some(&texto(&invitacion, "id")),
            json!({ "correo": correo }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;

        let creado_en: DateTime<Utc> = fila.try_get("creado_en").map_err(interno)?;
        let usuario = Usuario {
            id: usuario_id.to_string(),
            nombre: nombre_usuario,
            correo: correo.clone(),
            telefono: None,
            rol: "operativo".to_string(),
            tenant_id: Some(empresa_id),
            personal_id: None,
            rol_empresa_id: Some(rol_empresa_id.clone()),
            negocio_id: negocio_id.clone(),
            tienda_id: tienda_id.clone(),
            logistics_company_id: None,
            permisos,
            avatar_objeto_id: None,
            avatar_url: None,
            creado_en: iso_ms(creado_en),
        };
        // Aceptar la invitación prueba el control del correo.
        self.auth
            .marcar_correo_verificado(&usuario_id.to_string())
            .await?;
        let sesion = self.auth.crear_sesion(&usuario).await?;
        let mut salida = serde_json::to_value(&sesion).map_err(|_| ApiError::interno())?;
        if let Some(usuario_salida) = salida.get_mut("usuario").and_then(Value::as_object_mut) {
            usuario_salida.insert("rol_empresa_id".into(), json!(rol_empresa_id));
            usuario_salida.insert("tienda_id".into(), json!(tienda_id));
            usuario_salida.insert("puesto_id".into(), json!(puesto_id));
        }
        Ok(salida)
    }

    /// Acepta una invitación vigente con una cuenta ya autenticada.
    ///
    /// Solo usa el enlace quien controla el correo invitado (la sesión debe
    /// corresponder a ese correo) y la cuenta no puede pertenecer a otro tenant.
    pub async fn aceptar_invitacion_existente(
        &self,
        actor: &UsuarioContexto,
        token: &str,
    ) -> Result<Value, ApiError> {
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let invitacion = self.buscar_vigente(&mut tx, token, true).await?;
        let empresa_id = texto(&invitacion, "empresa_id");
        let correo_invitacion = texto(&invitacion, "correo");
        let usuario = sqlx::query(
            "SELECT correo, tenant_id
               FROM identity.usuarios
              WHERE id = $1::uuid
              FOR UPDATE",
        )
        .bind(&actor.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?
        .ok_or_else(|| ApiError::no_encontrado("Usuario", &actor.user_id))?;
        let correo_usuario: String = usuario.try_get("correo").map_err(interno)?;
        if !correo_usuario.eq_ignore_ascii_case(&correo_invitacion) {
            return Err(ApiError::acceso_denegado(
                "La invitación pertenece a otro correo electrónico.",
            ));
        }
        let tenant_actual: Option<Uuid> = usuario.try_get("tenant_id").map_err(interno)?;
        if let Some(tenant) = tenant_actual {
            if tenant.to_string() != empresa_id {
                return Err(ApiError::nueva(
                    "CUENTA_EN_OTRA_EMPRESA",
                    "La cuenta pertenece a otra empresa; no se puede incorporar a esta.",
                    StatusCode::CONFLICT,
                ));
            }
        } else {
            sqlx::query(
                "UPDATE identity.usuarios
                    SET tenant_id = $1::uuid,
                        rol = CASE WHEN rol = 'empresario' THEN rol ELSE 'operativo' END,
                        actualizado_en = NOW()
                  WHERE id = $2::uuid",
            )
            .bind(&empresa_id)
            .bind(&actor.user_id)
            .execute(&mut *tx)
            .await
            .map_err(interno)?;
        }
        let rol_empresa_id = texto(&invitacion, "rol_empresa_id");
        let tienda_id = invitacion
            .get("tienda_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let puesto_id = invitacion
            .get("puesto_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let negocio_id = invitacion
            .get("negocio_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let metadata = invitacion
            .get("metadata")
            .cloned()
            .unwrap_or_else(|| json!({}));
        let existente_asignacion = sqlx::query(
            "SELECT 1 FROM identity.asignaciones_personal
              WHERE empresa_id = $1::uuid AND usuario_id = $2::uuid
                AND rol_empresa_id = $3::uuid
                AND negocio_id IS NOT DISTINCT FROM $4::uuid
                AND tienda_id IS NOT DISTINCT FROM $5::uuid
                AND puesto_id IS NOT DISTINCT FROM $6::uuid
                AND estado = 'activa'
              LIMIT 1",
        )
        .bind(&empresa_id)
        .bind(&actor.user_id)
        .bind(&rol_empresa_id)
        .bind(negocio_id.as_deref())
        .bind(tienda_id.as_deref())
        .bind(puesto_id.as_deref())
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?;
        if existente_asignacion.is_none() {
            sqlx::query(
                "INSERT INTO identity.asignaciones_personal AS a
                   (empresa_id, usuario_id, rol_empresa_id, tienda_id, puesto_id,
                    negocio_id, metadata, creado_por)
                 VALUES ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid,
                         COALESCE($7::jsonb, '{}'::jsonb), $2::uuid)",
            )
            .bind(&empresa_id)
            .bind(&actor.user_id)
            .bind(&rol_empresa_id)
            .bind(tienda_id.as_deref())
            .bind(puesto_id.as_deref())
            .bind(negocio_id.as_deref())
            .bind(metadata)
            .execute(&mut *tx)
            .await
            .map_err(interno)?;
        }
        sqlx::query(
            "UPDATE identity.invitaciones_personal
                SET estado = 'aceptada', aceptada_en = NOW(),
                    aceptada_por_usuario_id = $1::uuid
              WHERE id = $2::uuid",
        )
        .bind(&actor.user_id)
        .bind(texto(&invitacion, "id"))
        .execute(&mut *tx)
        .await
        .map_err(interno)?;
        auditoria::registrar(
            &mut tx,
            &actor.user_id,
            &empresa_id,
            negocio_id.as_deref(),
            "invitacion.aceptada",
            "invitacion_personal",
            Some(&texto(&invitacion, "id")),
            json!({ "correo": correo_invitacion, "cuenta_existente": true }),
        )
        .await?;
        tx.commit().await.map_err(interno)?;

        self.auth.marcar_correo_verificado(&actor.user_id).await?;
        let sesion = self.auth.crear_sesion_para(&actor.user_id).await?;
        let mut salida = serde_json::to_value(&sesion).map_err(|_| ApiError::interno())?;
        if let Some(usuario_salida) = salida.get_mut("usuario").and_then(Value::as_object_mut) {
            usuario_salida.insert("rol_empresa_id".into(), json!(rol_empresa_id));
            usuario_salida.insert("tienda_id".into(), json!(tienda_id));
            usuario_salida.insert("puesto_id".into(), json!(puesto_id));
        }
        Ok(salida)
    }
}
