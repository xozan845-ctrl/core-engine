use super::helpers::*;
use super::*;

impl Comercio {
    pub async fn crear_cliente(
        &self,
        dto: ClienteComercio,
        usuario: &UsuarioContexto,
    ) -> Result<Registro, ApiError> {
        self.crear_cliente_con_source(dto, usuario, None).await
    }

    async fn crear_cliente_con_source(
        &self,
        dto: ClienteComercio,
        usuario: &UsuarioContexto,
        source: Option<&str>,
    ) -> Result<Registro, ApiError> {
        validar_texto(&dto.name, "name", 1)?;
        if let Some(email) = &dto.email {
            validar_email(email, "email")?;
        }
        let ambito = Self::ambito("clientes", usuario, None)?;
        let mut payload = json!(dto);
        if let Some(source) = source {
            payload["source"] = json!(source);
        }
        let Some(tenant) = ambito.tenant_id.as_deref() else {
            return self.crear("clientes", payload, usuario).await;
        };
        let mut datos = Self::normalizar("clientes", payload)?;
        let nombre = datos
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let nombre_comercial = datos
            .get("company")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        datos["name"] = json!(nombre);
        let tipo = if nombre_comercial.is_empty() {
            "persona"
        } else {
            "organizacion"
        };
        let parte_respuesta = self
            .partes
            .crear_parte(&payload_cliente(
                tenant,
                &usuario.user_id,
                tipo,
                &nombre,
                &nombre_comercial,
            ))
            .await?;
        let parte_id = Uuid::parse_str(parte_respuesta.trim())
            .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
        datos["buyerId"] = json!(parte_id.to_string());
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let fila = sqlx::query(
            "INSERT INTO finance.workspace_registros
               (tenant_id, propietario_id, tienda_id, recurso, datos, parte_id)
             VALUES ($1::uuid, $2::uuid, $3::uuid, 'clientes', $4::jsonb, $5::uuid)
             RETURNING id, datos, creado_en, actualizado_en",
        )
        .bind(ambito.tenant_id.as_deref())
        .bind(ambito.propietario_id.as_deref())
        .bind(ambito.tienda_id.as_deref())
        .bind(sqlx::types::Json(&datos))
        .bind(parte_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error_db)?
        .ok_or_else(|| ApiError::dominio("REGISTRO_NO_CREADO", "No se pudo crear el registro."))?;
        tx.commit().await.map_err(error_db)?;
        Ok(a_registro(&fila))
    }

    pub async fn importar_clientes(
        &self,
        dto: ImportarClientes,
        usuario: &UsuarioContexto,
    ) -> Result<ImportacionClientes, ApiError> {
        if dto.clientes.len() > 500 {
            return Err(ApiError::dominio(
                "IMPORTACION_DEMASIADO_GRANDE",
                "El máximo es 500 clientes por importación.",
            ));
        }
        let existentes = self.listar("clientes", usuario, None).await?;
        let mut claves: HashSet<String> = existentes.iter().map(clave_cliente).collect();
        let mut imported = 0i64;
        let mut skipped = 0i64;
        let mut errors = Vec::new();
        for (indice, fila) in dto.clientes.into_iter().enumerate() {
            let nombre = fila.name.trim().to_string();
            if nombre.is_empty() {
                skipped += 1;
                errors.push(format!("Fila {}: nombre vacío.", indice + 1));
                continue;
            }
            let fila_clave = json!({"name": fila.name.clone(), "phone": fila.phone.clone()});
            let clave = clave_cliente(fila_clave.as_object().unwrap_or(&Map::new()));
            if claves.contains(&clave) {
                skipped += 1;
                continue;
            }
            match self
                .crear_cliente_con_source(fila, usuario, Some("import"))
                .await
            {
                Ok(_) => {
                    claves.insert(clave);
                    imported += 1;
                }
                Err(error) => errors.push(format!("Fila {}: {}", indice + 1, error.mensaje)),
            }
        }
        Ok(ImportacionClientes {
            imported,
            skipped,
            errors,
        })
    }

    pub async fn crear_codigo_barras(
        &self,
        dto: CodigoBarras,
        usuario: &UsuarioContexto,
    ) -> Result<Registro, ApiError> {
        validar_texto(&dto.product_name, "productName", 1)?;
        validar_texto(&dto.sku, "sku", 1)?;
        validar_in(&dto.symbology, "symbology", &SIMBOLOGIAS)?;
        validar_rango(dto.copies as f64, "copies", 1.0, 100.0)?;
        self.crear("codigos-barras", json!(dto), usuario).await
    }

    // ── helpers ────────────────────────────────────────────────────────────

    pub fn ambito(
        recurso: &str,
        usuario: &UsuarioContexto,
        empresa_id: Option<&str>,
    ) -> Result<Ambito, ApiError> {
        let acceso_tienda = recurso == "clientes"
            && usuario.tienda_id.is_some()
            && (usuario.rol == "vendedor" || usuario.permisos.iter().any(|p| p == "ordenes.leer"));
        if !ROLES_COMERCIO.contains(&usuario.rol.as_str()) && !acceso_tienda {
            return Err(ApiError::dominio(
                "ACCESO_DENEGADO",
                "El rol no tiene acceso a la operación de comercio.",
            ));
        }
        if recurso == "clientes" {
            if let Some(tienda_id) = usuario.tienda_id.as_deref() {
                return Ok(Ambito {
                    tenant_id: usuario.tenant_id.clone(),
                    propietario_id: None,
                    tienda_id: Some(tienda_id.to_string()),
                });
            }
        }
        if empresa_id.is_none()
            && usuario.rol == "vendedor"
            && RECURSOS_SOLO_EMPRESA.contains(&recurso)
        {
            return Err(ApiError::dominio(
                "ACCESO_DENEGADO",
                "Este recurso pertenece al workspace de empresa.",
            ));
        }
        if usuario.rol == "vendedor" {
            return Ok(Ambito {
                tenant_id: None,
                propietario_id: Some(usuario.user_id.clone()),
                tienda_id: None,
            });
        }
        if usuario.rol == "empresario" {
            let tenant = usuario.tenant_id.clone().ok_or_else(|| {
                ApiError::dominio(
                    "TENANT_REQUERIDO",
                    "El empresario no tiene una empresa activa.",
                )
            })?;
            return Ok(Ambito {
                tenant_id: Some(tenant),
                propietario_id: None,
                tienda_id: None,
            });
        }
        Ok(Ambito {
            tenant_id: empresa_id
                .map(str::to_string)
                .or_else(|| usuario.tenant_id.clone()),
            propietario_id: None,
            tienda_id: None,
        })
    }
}
