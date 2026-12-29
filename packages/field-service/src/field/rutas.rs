use super::*;

impl FieldService {
    pub async fn listar_rutas(
        &self,
        tenant: &str,
        personal_id: Option<&str>,
    ) -> Result<Vec<Value>, ApiError> {
        let mut rutas = match personal_id {
            Some(personal_id) => {
                let sql = "SELECT * FROM field.rutas WHERE tenant_id = $1::uuid AND personal_asignado_ids ?| array[$2] AND deleted_at IS NULL ORDER BY created_at DESC LIMIT 2000";
                self.ejecutar_filas(
                    sql,
                    vec![
                        Valor::Texto(tenant.to_string()),
                        Valor::Texto(personal_id.to_string()),
                    ],
                )
                .await?
            }
            None => {
                self.listar(&TABLA_RUTAS, tenant, Vec::new(), "created_at")
                    .await?
            }
        };

        let paradas = self
            .ejecutar_filas(
                "SELECT * FROM field.paradas WHERE tenant_id = $1::uuid AND deleted_at IS NULL",
                vec![Valor::Texto(tenant.to_string())],
            )
            .await?;
        let mut por_ruta: HashMap<String, Vec<Value>> = HashMap::new();
        for parada in paradas {
            if let Some(ruta_id) = parada.get("ruta_id").and_then(Value::as_str) {
                por_ruta
                    .entry(ruta_id.to_string())
                    .or_default()
                    .push(parada);
            }
        }
        for ruta in &mut rutas {
            let id = ruta
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let mut paradas = por_ruta.remove(&id).unwrap_or_default();
            ordenar_paradas(&mut paradas);
            if let Some(objeto) = ruta.as_object_mut() {
                objeto.insert("paradas".into(), Value::Array(paradas));
            }
        }
        Ok(rutas)
    }

    pub async fn obtener_ruta(&self, tenant: &str, id: &str) -> Result<Value, ApiError> {
        let mut ruta = self.obtener(&TABLA_RUTAS, tenant, id).await?;
        let mut paradas = self
            .ejecutar_filas(
                "SELECT * FROM field.paradas WHERE tenant_id = $1::uuid AND ruta_id = $2::uuid AND deleted_at IS NULL",
                vec![Valor::Texto(tenant.to_string()), Valor::Texto(id.to_string())],
            )
            .await?;
        ordenar_paradas(&mut paradas);
        if let Some(objeto) = ruta.as_object_mut() {
            objeto.insert("paradas".into(), Value::Array(paradas));
        }
        Ok(ruta)
    }

    pub async fn crear_ruta(&self, tenant: &str, cuerpo: &Value) -> Result<Value, ApiError> {
        self.insertar(&TABLA_RUTAS, tenant, None, cuerpo, false)
            .await
    }

    pub async fn actualizar_ruta(
        &self,
        tenant: &str,
        id: &str,
        cuerpo: &Value,
    ) -> Result<Value, ApiError> {
        self.actualizar(&TABLA_RUTAS, tenant, id, cuerpo).await
    }

    pub async fn eliminar_ruta(&self, tenant: &str, id: &str) -> Result<(), ApiError> {
        self.eliminar(&TABLA_RUTAS, tenant, id).await
    }

    pub async fn agregar_parada(
        &self,
        tenant: &str,
        ruta_id: &str,
        cuerpo: &Value,
    ) -> Result<Value, ApiError> {
        self.obtener(&TABLA_RUTAS, tenant, ruta_id).await?;
        let mut objeto = cuerpo.as_object().cloned().unwrap_or_default();
        objeto.insert("rutaId".into(), Value::String(ruta_id.to_string()));
        self.insertar(&TABLA_PARADAS, tenant, None, &Value::Object(objeto), false)
            .await
    }

    pub async fn actualizar_parada(
        &self,
        tenant: &str,
        ruta_id: &str,
        parada_id: &str,
        cuerpo: &Value,
    ) -> Result<Value, ApiError> {
        self.validar_parte(tenant, &TABLA_PARADAS, cuerpo).await?;
        let mut tx = self.db.transaccion().await.map_err(Self::interno)?;
        let actual = consulta(
            "SELECT * FROM field.paradas
              WHERE tenant_id = $1::uuid AND id = $2::uuid AND deleted_at IS NULL
              FOR UPDATE",
            &[
                Valor::Texto(tenant.to_string()),
                Valor::Texto(parada_id.to_string()),
            ],
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::interno)?
        .ok_or_else(|| ApiError::no_encontrado("parada", parada_id))?;
        let actual = fila_a_json(&actual).map_err(Self::interno)?;
        let ruta_actual = actual
            .get("ruta_id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if ruta_actual != ruta_id {
            return Err(ApiError::parada_invalida(
                "La parada no pertenece a la ruta indicada.",
            ));
        }

        let objeto = cuerpo.as_object();
        let mut sets: Vec<(String, TipoColumna, Valor)> = Vec::new();
        for campo in TABLA_PARADAS.campos {
            let Some(valor) = objeto.and_then(|objeto| objeto.get(campo.json)) else {
                continue;
            };
            let tipo = tipo_columna(campo.col);
            sets.push((
                format!("{} = ${}{}", campo.col, sets.len() + 1, cast(tipo)),
                tipo,
                Valor::desde_json(valor, tipo),
            ));
        }
        if sets.is_empty() {
            tx.commit().await.map_err(Self::interno)?;
            return Ok(actual);
        }
        let indice_tenant = sets.len() + 1;
        let indice_id = sets.len() + 2;
        let mut sql = String::from("UPDATE field.paradas SET ");
        sql.push_str(
            &sets
                .iter()
                .map(|(set, _, _)| set.clone())
                .collect::<Vec<_>>()
                .join(", "),
        );
        sql.push_str(&format!(
            ", updated_at = NOW() WHERE tenant_id = ${indice_tenant}::uuid AND id = ${indice_id}::uuid AND deleted_at IS NULL RETURNING *"
        ));
        let mut valores = sets
            .into_iter()
            .map(|(_, _, valor)| valor)
            .collect::<Vec<_>>();
        valores.push(Valor::Texto(tenant.to_string()));
        valores.push(Valor::Texto(parada_id.to_string()));
        let actualizada = consulta(&sql, &valores)
            .fetch_optional(&mut *tx)
            .await
            .map_err(Self::interno)?
            .ok_or_else(|| ApiError::no_encontrado("parada", parada_id))?;
        let actualizada = fila_a_json(&actualizada).map_err(Self::interno)?;

        let completada_antes = actual.get("completada").and_then(Value::as_bool) == Some(true);
        let completada_ahora = actualizada.get("completada").and_then(Value::as_bool) == Some(true);
        if !completada_antes && completada_ahora {
            let receptor = actualizada
                .get("pod_receptor")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|valor| !valor.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    actualizada
                        .get("nombre")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| "Receptor en ruta".to_string());
            self.outbox
                .insertar_en_transaccion(
                    &mut tx,
                    crate::outbox::PARADA_COMPLETADA,
                    json!({
                        "empresa_id": tenant,
                        "ruta_id": ruta_id,
                        "parada_id": parada_id,
                        "envio_id": actualizada.get("envio_id").cloned().unwrap_or(Value::Null),
                        "pedido_id": actualizada.get("pedido_id").cloned().unwrap_or(Value::Null),
                        "parte_id": actualizada.get("parte_id").cloned().unwrap_or(Value::Null),
                        "receptor": receptor,
                        "pod_foto_objeto_id": actualizada
                            .get("pod_foto_objeto_id")
                            .cloned()
                            .unwrap_or(Value::Null),
                        "pod_firma_objeto_id": actualizada
                            .get("pod_firma_objeto_id")
                            .cloned()
                            .unwrap_or(Value::Null),
                        "pod_notas": actualizada.get("pod_notas").cloned().unwrap_or(Value::Null),
                        "completada_en": crate::metrics::ahora_iso(),
                    }),
                )
                .await?;
        }
        tx.commit().await.map_err(Self::interno)?;
        Ok(actualizada)
    }

    pub async fn asignar_ruta(
        &self,
        tenant: &str,
        ruta_id: &str,
        cuerpo: &Value,
    ) -> Result<Value, ApiError> {
        let objeto = cuerpo.as_object();
        let mut sets: Vec<(String, TipoColumna, Valor)> = Vec::new();
        if let Some(valor) = objeto.and_then(|objeto| objeto.get("personalIds")) {
            sets.push((
                format!(
                    "personal_asignado_ids = ${}{}",
                    sets.len() + 1,
                    cast(TipoColumna::Jsonb)
                ),
                TipoColumna::Jsonb,
                Valor::desde_json(valor, TipoColumna::Jsonb),
            ));
        }
        if let Some(valor) = objeto.and_then(|objeto| objeto.get("vehiculoId")) {
            sets.push((
                format!(
                    "vehiculo_asignado_id = ${}{}",
                    sets.len() + 1,
                    cast(TipoColumna::Uuid)
                ),
                TipoColumna::Uuid,
                Valor::desde_json(valor, TipoColumna::Uuid),
            ));
        }
        let indice_tenant = sets.len() + 1;
        let indice_id = sets.len() + 2;
        let mut sql = String::from("UPDATE field.rutas SET ");
        if !sets.is_empty() {
            sql.push_str(
                &sets
                    .iter()
                    .map(|(set, _, _)| set.clone())
                    .collect::<Vec<_>>()
                    .join(", "),
            );
            sql.push_str(", ");
        }
        sql.push_str(&format!(
            "updated_at = NOW() WHERE tenant_id = ${indice_tenant}::uuid AND id = ${indice_id}::uuid RETURNING *"
        ));
        let mut valores = sets
            .into_iter()
            .map(|(_, _, valor)| valor)
            .collect::<Vec<_>>();
        valores.push(Valor::Texto(tenant.to_string()));
        valores.push(Valor::Texto(ruta_id.to_string()));
        self.ejecutar_uno(&sql, valores)
            .await?
            .ok_or_else(|| ApiError::no_encontrado("ruta", ruta_id))
    }

    // ── pedidos ───────────────────────────────────────────────────────────
}
