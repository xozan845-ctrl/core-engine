use super::*;

impl Envios {
    async fn listar_filas(
        &self,
        empresa_obligatoria: Option<&str>,
        filtro: &FiltroEnvios,
    ) -> Result<Vec<EnvioConMonto>, ApiError> {
        let empresa = match empresa_obligatoria.or(filtro.empresa_id.as_deref()) {
            Some(valor) => Some(parsear_uuid(valor)?),
            None => None,
        };
        let negocio = filtro.negocio_id.as_deref().map(parsear_uuid).transpose()?;
        let cursor = filtro.cursor.as_deref().map(parsear_uuid).transpose()?;
        let limite = filtro.limite.clamp(1, 200);

        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let filas = sqlx::query(
            "SELECT * FROM logistics.envios
              WHERE ($1::uuid IS NULL OR empresa_id = $1)
                AND ($2::text IS NULL OR estado = $2)
                AND ($3::uuid IS NULL OR negocio_id = $3)
                AND ($4::uuid IS NULL OR (creado_en, id) < (
                      SELECT creado_en, id FROM logistics.envios WHERE id = $4
                    ))
              ORDER BY creado_en DESC, id DESC
              LIMIT $5",
        )
        .bind(empresa)
        .bind(filtro.estado.as_deref())
        .bind(negocio)
        .bind(cursor)
        .bind(limite)
        .fetch_all(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;
        filas
            .iter()
            .map(|fila| fila_envio(fila).map(EnvioConMonto::from))
            .collect()
    }

    pub async fn de_empresa(
        &self,
        empresa_id: &str,
        filtro: &FiltroEnvios,
    ) -> Result<Vec<Envio>, ApiError> {
        Ok(self
            .listar_filas(Some(empresa_id), filtro)
            .await?
            .into_iter()
            .map(|con_monto| con_monto.envio)
            .collect())
    }

    /// Entrega un envío a partir de una parada completada en `field-service`
    /// dentro de la transacción que reclama el `event_id` (R-DI-4).
    ///
    /// El evento es la evidencia operativa de la entrega: registra receptor y
    /// evidencia POD (si viene), avanza el envío a `entregada`, audita la
    /// transición y propaga la orden cuando todos sus envíos quedan entregados.
    /// Es idempotente frente a envíos ya finalizados o sin flota asignada.
    #[allow(clippy::too_many_arguments)]
    pub async fn entregar_por_parada_en_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        envio_id: &str,
        empresa_id: &str,
        receptor: &str,
        foto_objeto_id: Option<&str>,
        firma_objeto_id: Option<&str>,
        notas: Option<&str>,
        actor_usuario_id: Option<&str>,
    ) -> Result<Option<Envio>, ApiError> {
        let envio_uuid = parsear_uuid(envio_id)?;
        let empresa_uuid = parsear_uuid(empresa_id)?;
        let receptor = receptor.trim();
        if receptor.is_empty() {
            return Err(ApiError::validacion(json!([
                {"campo": "receptor", "restricciones": ["isNotEmpty"]}
            ])));
        }
        let foto = foto_objeto_id
            .filter(|valor| !valor.trim().is_empty())
            .map(parsear_uuid)
            .transpose()?;
        let firma = firma_objeto_id
            .filter(|valor| !valor.trim().is_empty())
            .map(parsear_uuid)
            .transpose()?;
        let notas = notas.map(str::trim).filter(|valor| !valor.is_empty());

        let fila = sqlx::query(
            "SELECT * FROM logistics.envios
              WHERE id = $1 AND empresa_id = $2
              FOR UPDATE",
        )
        .bind(envio_uuid)
        .bind(empresa_uuid)
        .fetch_optional(&mut **tx)
        .await
        .map_err(error_db)?;
        let Some(fila) = fila else {
            return Ok(None);
        };
        let envio = fila_envio(&fila)?;
        if matches!(envio.estado.as_str(), "entregada" | "cancelada") {
            return Ok(None);
        }
        if !transicion_envio_valida(&envio.estado, "entregada") {
            return Err(ApiError::dominio(
                "TRANSICION_INVALIDA",
                format!(
                    "Transicion invalida de estado \"{}\" a \"entregada\" para envio.",
                    envio.estado
                ),
            ));
        }
        let Some(proveedor_tenant) = envio.proveedor_tenant_id.clone() else {
            return Ok(None);
        };
        let fila = sqlx::query(
            "UPDATE logistics.envios
                SET pod_receptor = $1,
                    pod_notas = COALESCE($2, pod_notas),
                    pod_foto_objeto_id = COALESCE($3, pod_foto_objeto_id),
                    pod_firma_objeto_id = COALESCE($4, pod_firma_objeto_id),
                    pod_capturado_en = COALESCE(pod_capturado_en, NOW())
              WHERE id = $5 AND empresa_id = $6 AND proveedor_tenant_id = $7
              RETURNING *",
        )
        .bind(receptor)
        .bind(notas)
        .bind(foto)
        .bind(firma)
        .bind(envio_uuid)
        .bind(empresa_uuid)
        .bind(parsear_uuid(&proveedor_tenant)?)
        .fetch_optional(&mut **tx)
        .await
        .map_err(error_db)?;
        let Some(fila) = fila else {
            return Ok(None);
        };
        let envio = fila_envio(&fila)?;
        let fila = sqlx::query(
            "UPDATE logistics.envios SET estado = $1
             WHERE id = $2 AND proveedor_tenant_id = $3
             RETURNING *",
        )
        .bind("entregada")
        .bind(envio_uuid)
        .bind(parsear_uuid(&proveedor_tenant)?)
        .fetch_optional(&mut **tx)
        .await
        .map_err(error_db)?
        .ok_or_else(|| {
            ApiError::dominio(
                "ENVIO_NO_ENCONTRADO",
                "El envío no pertenece a la flota activa.",
            )
        })?;
        let actor = match actor_usuario_id {
            Some(valor) => Some(parsear_uuid(valor)?),
            None => None,
        };
        let motivo = "parada completada en field-service";
        sqlx::query(
            "INSERT INTO logistics.envio_eventos
                (envio_id, estado_anterior, estado_nuevo, motivo, actor_usuario_id)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(envio_uuid)
        .bind(&envio.estado)
        .bind("entregada")
        .bind(Some(motivo))
        .bind(actor)
        .execute(&mut **tx)
        .await
        .map_err(error_db)?;

        let aceptados = estados_aceptados("entregada");
        let pendientes = sqlx::query(
            "SELECT COUNT(*)::int AS total FROM logistics.envios
             WHERE order_id = $1 AND NOT (estado = ANY($2::text[]))",
        )
        .bind(parsear_uuid(&envio.order_id)?)
        .bind(&aceptados)
        .fetch_optional(&mut **tx)
        .await
        .map_err(error_db)?;
        let total = pendientes
            .as_ref()
            .and_then(|fila| fila.try_get::<i32, _>("total").ok())
            .unwrap_or(1);
        if total == 0 {
            self.orders
                .avanzar(&envio.order_id, "entregada", Some(motivo), actor_usuario_id)
                .await?;
            logs::info(
                "envios",
                crate::campos! {
                    "msg": "Estado de orden avanzado",
                    "order_id": envio.order_id,
                    "estado": "entregada",
                },
            );
        }
        Ok(Some(fila_envio(&fila)?))
    }

    /// Avanza un envío de la flota y, si todos los envíos de la orden alcanzan
    /// el estado, propaga la transición a orders.
    /// Registra la prueba de entrega (POD) del envío. No cambia el estado;
    /// el paso a `entregada` la exige cuando la capacidad está activa.
    pub async fn registrar_pod(
        &self,
        envio_id: &str,
        proveedor_tenant_id: &str,
        receptor: &str,
        foto_objeto_id: Option<&str>,
        firma_objeto_id: Option<&str>,
        notas: Option<&str>,
    ) -> Result<Envio, ApiError> {
        let receptor = receptor.trim();
        if receptor.is_empty() {
            return Err(ApiError::validacion(json!([
                {"campo": "receptor", "restricciones": ["isNotEmpty"]}
            ])));
        }
        if foto_objeto_id.is_none() && firma_objeto_id.is_none() {
            return Err(ApiError::validacion(json!([
                {"campo": "evidencia", "restricciones": ["required"]}
            ])));
        }
        let foto = foto_objeto_id.map(parsear_uuid).transpose()?;
        let firma = firma_objeto_id.map(parsear_uuid).transpose()?;
        for (campo, objeto) in [("foto_objeto_id", &foto), ("firma_objeto_id", &firma)] {
            let Some(objeto_id) = objeto else {
                continue;
            };
            match self
                .storage
                .objeto_activo(proveedor_tenant_id, &objeto_id.to_string())
                .await
            {
                Ok(true) => {}
                Ok(false) => {
                    return Err(ApiError::dominio(
                        "EVIDENCIA_INVALIDA",
                        format!("La evidencia {campo} no existe o no pertenece al tenant activo."),
                    ));
                }
                Err(()) => return Err(ApiError::servicio_no_disponible("storage-service")),
            }
        }
        let envio_uuid = parsear_uuid(envio_id)?;
        let tenant_uuid = parsear_uuid(proveedor_tenant_id)?;
        let mut tx = self.db.transaccion().await.map_err(error_db)?;

        let actual = sqlx::query(
            "SELECT * FROM logistics.envios
              WHERE id = $1 AND proveedor_tenant_id = $2
              FOR UPDATE",
        )
        .bind(envio_uuid)
        .bind(tenant_uuid)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error_db)?
        .ok_or_else(|| {
            ApiError::dominio(
                "ENVIO_NO_ENCONTRADO",
                "El envío no pertenece a la flota activa.",
            )
        })?;
        let actual = fila_envio(&actual)?;
        if actual.estado == "entregada" || actual.estado == "cancelada" {
            return Err(ApiError::dominio(
                "ENVIO_FINALIZADO",
                "No se puede registrar POD de un envio finalizado.",
            ));
        }
        if actual.pod_capturado_en.is_some() {
            return Err(ApiError::dominio(
                "POD_YA_REGISTRADO",
                "La prueba de entrega del envio ya fue registrada.",
            ));
        }

        let fila = sqlx::query(
            "UPDATE logistics.envios
                SET pod_receptor = $1,
                    pod_notas = $2,
                    pod_foto_objeto_id = $3,
                    pod_firma_objeto_id = $4,
                    pod_capturado_en = NOW()
              WHERE id = $5 AND proveedor_tenant_id = $6
              RETURNING *",
        )
        .bind(receptor)
        .bind(notas.unwrap_or(""))
        .bind(foto)
        .bind(firma)
        .bind(envio_uuid)
        .bind(tenant_uuid)
        .fetch_optional(&mut *tx)
        .await
        .map_err(error_db)?
        .ok_or_else(|| {
            ApiError::dominio(
                "ENVIO_NO_ENCONTRADO",
                "El envío no pertenece a la flota activa.",
            )
        })?;
        tx.commit().await.map_err(error_db)?;
        fila_envio(&fila)
    }

    pub async fn avanzar_estado_envio(
        &self,
        envio_id: &str,
        proveedor_tenant_id: &str,
        estado: &str,
        motivo: Option<&str>,
        actor_usuario_id: Option<&str>,
    ) -> Result<Envio, ApiError> {
        let mut __rls_tx_3 = self.db.transaccion().await.map_err(error_db)?;

        let actual = sqlx::query(
            "SELECT * FROM logistics.envios
              WHERE id = $1 AND proveedor_tenant_id = $2",
        )
        .bind(parsear_uuid(envio_id)?)
        .bind(parsear_uuid(proveedor_tenant_id)?)
        .fetch_optional(&mut *__rls_tx_3)
        .await
        .map_err(error_db)?
        .ok_or_else(|| {
            ApiError::dominio(
                "ENVIO_NO_ENCONTRADO",
                "El envío no pertenece a la flota activa.",
            )
        })?;
        __rls_tx_3.commit().await.map_err(error_db)?;
        let actual = fila_envio(&actual)?;
        if !transicion_envio_valida(&actual.estado, estado) {
            return Err(ApiError::dominio(
                "TRANSICION_INVALIDA",
                format!(
                    "Transicion invalida de estado \"{}\" a \"{}\" para envio.",
                    actual.estado, estado
                ),
            ));
        }
        let mut __rls_tx_4 = self.db.transaccion().await.map_err(error_db)?;

        if estado == "entregada"
            && actual.pod_capturado_en.is_none()
            && self
                .pod_requerido(&actual.empresa_id, actual.negocio_id.as_deref())
                .await
        {
            return Err(ApiError::dominio(
                "POD_REQUERIDO",
                "La entrega requiere prueba de entrega (receptor y evidencia).",
            ));
        }
        let fila = sqlx::query(
            "UPDATE logistics.envios SET estado = $1
             WHERE id = $2 AND proveedor_tenant_id = $3
             RETURNING *",
        )
        .bind(estado)
        .bind(parsear_uuid(envio_id)?)
        .bind(parsear_uuid(proveedor_tenant_id)?)
        .fetch_optional(&mut *__rls_tx_4)
        .await
        .map_err(error_db)?
        .ok_or_else(|| {
            ApiError::dominio(
                "ENVIO_NO_ENCONTRADO",
                "El envío no pertenece a la flota activa.",
            )
        })?;
        let actor = match actor_usuario_id {
            Some(valor) => Some(parsear_uuid(valor)?),
            None => None,
        };
        sqlx::query(
            "INSERT INTO logistics.envio_eventos
                (envio_id, estado_anterior, estado_nuevo, motivo, actor_usuario_id)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(parsear_uuid(envio_id)?)
        .bind(&actual.estado)
        .bind(estado)
        .bind(motivo)
        .bind(actor)
        .execute(&mut *__rls_tx_4)
        .await
        .map_err(error_db)?;
        __rls_tx_4.commit().await.map_err(error_db)?;
        let envio = fila_envio(&fila)?;

        let aceptados = estados_aceptados(estado);
        let mut __rls_tx_5 = self.db.transaccion().await.map_err(error_db)?;

        let pendientes = sqlx::query(
            "SELECT COUNT(*)::int AS total FROM logistics.envios
             WHERE order_id = $1 AND NOT (estado = ANY($2::text[]))",
        )
        .bind(parsear_uuid(&envio.order_id)?)
        .bind(&aceptados)
        .fetch_optional(&mut *__rls_tx_5)
        .await
        .map_err(error_db)?;
        __rls_tx_5.commit().await.map_err(error_db)?;
        let total = pendientes
            .as_ref()
            .and_then(|fila| fila.try_get::<i32, _>("total").ok())
            .unwrap_or(1);
        if total == 0 {
            self.avanzar_estado_orden(&envio.order_id, estado, motivo, None, actor_usuario_id)
                .await?;
        }
        Ok(envio)
    }

    async fn pod_requerido(&self, empresa_id: &str, negocio_id: Option<&str>) -> bool {
        self.capacidades
            .activas_en(empresa_id, negocio_id, &["logistica_pod"])
            .await
            .map(|filas| {
                filas
                    .iter()
                    .any(|fila| fila.activo && fila.capacidad_codigo == "logistica_pod")
            })
            .unwrap_or(false)
    }

    pub async fn de_orden(&self, order_id: &str) -> Result<Option<Envio>, ApiError> {
        let mut __rls_tx_6 = self.db.transaccion().await.map_err(error_db)?;

        let fila = sqlx::query(
            "SELECT * FROM logistics.envios WHERE order_id = $1
             ORDER BY creado_en LIMIT 1",
        )
        .bind(parsear_uuid(order_id)?)
        .fetch_optional(&mut *__rls_tx_6)
        .await
        .map_err(error_db)?;
        __rls_tx_6.commit().await.map_err(error_db)?;
        fila.as_ref().map(fila_envio).transpose()
    }

    pub async fn listar(&self, filtro: &FiltroEnvios) -> Result<Vec<EnvioConMonto>, ApiError> {
        self.listar_filas(None, filtro).await
    }

    /// `PATCH /orders/:id/estado`: avanza el ciclo de vida en orders (Tabla 13).
    pub async fn avanzar_estado_orden(
        &self,
        order_id: &str,
        estado_nuevo: &str,
        motivo: Option<&str>,
        empresa_id: Option<&str>,
        actor_usuario_id: Option<&str>,
    ) -> Result<OrdenExterna, ApiError> {
        if estado_nuevo == "entregada" {
            let mut __rls_tx_8 = self.db.transaccion().await.map_err(error_db)?;

            let envios = sqlx::query("SELECT * FROM logistics.envios WHERE order_id = $1")
                .bind(parsear_uuid(order_id)?)
                .fetch_all(&mut *__rls_tx_8)
                .await
                .map_err(error_db)?;
            __rls_tx_8.commit().await.map_err(error_db)?;
            for envio in &envios {
                let envio = fila_envio(envio)?;
                if envio.estado != "entregada" {
                    return Err(ApiError::dominio(
                        "ENVIOS_PENDIENTES",
                        "La orden tiene envios pendientes de entrega.",
                    ));
                }
                if envio.pod_capturado_en.is_none()
                    && self
                        .pod_requerido(&envio.empresa_id, envio.negocio_id.as_deref())
                        .await
                {
                    return Err(ApiError::dominio(
                        "POD_REQUERIDO",
                        "La entrega requiere prueba de entrega (receptor y evidencia).",
                    ));
                }
            }
        }
        if let Some(empresa_id) = empresa_id {
            let orden = self
                .consultar_orden(order_id)
                .await?
                .ok_or_else(|| ApiError::no_encontrado("Orden", order_id))?;
            if !orden.items.iter().any(|item| item.empresa_id == empresa_id) {
                return Err(ApiError::acceso_denegado(
                    "La orden no pertenece a la empresa activa.",
                ));
            }
        }

        let orden = self
            .orders
            .avanzar(order_id, estado_nuevo, motivo, actor_usuario_id)
            .await?;
        logs::info(
            "envios",
            crate::campos! {
                "msg": "Estado de orden avanzado",
                "order_id": order_id,
                "estado": estado_nuevo,
            },
        );
        Ok(orden)
    }

    /// Consulta una orden; `Ok(None)` solo si orders responde 404. Si el
    /// servicio no está disponible devuelve 503 para no disfrazar el fallo de
    /// una orden inexistente (R-AR-5).
    pub async fn consultar_orden(&self, order_id: &str) -> Result<Option<OrdenExterna>, ApiError> {
        match self.orders.consultar(order_id).await {
            Ok(orden) => Ok(orden),
            Err(()) => Err(ApiError::servicio_no_disponible("orders-service")),
        }
    }
}
