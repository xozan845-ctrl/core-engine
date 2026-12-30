//! Sincronización automática de ofertas para todas las tiendas del negocio.

use super::*;

impl Ofertas {
    /// Garantiza las ofertas automáticas del item en todas las tiendas del
    /// negocio (o de la empresa si el item no tiene negocio) y devuelve la
    /// primera oferta creada/reutilizada. Precio por defecto: +15 % de reventa.
    pub async fn asegurar_oferta_empresa(
        &self,
        empresa_id: &str,
        item_id: &str,
    ) -> Result<Value, ApiError> {
        let Some(item) = self.catalogo.item(item_id).await else {
            return Err(ApiError::no_encontrado("Item", item_id));
        };
        if item.empresa_id != empresa_id {
            return Err(ApiError::dominio(
                "ITEM_OTRA_EMPRESA",
                "La tienda solo puede publicar items de su empresa.",
            ));
        }
        let tiendas = self
            .tiendas_para_item(empresa_id, item.negocio_id.as_deref())
            .await?;
        let Some(primera_tienda) = tiendas.first() else {
            return Err(ApiError::dominio(
                "TIENDA_REQUERIDA",
                "La empresa no tiene una tienda para publicar el item.",
            ));
        };
        let mut primera = None;
        for tienda_id in &tiendas {
            let oferta = self
                .publicar_item_en_tienda(
                    tienda_id, empresa_id, &item, None, "NIO", None, true, true,
                )
                .await?;
            if tienda_id == primera_tienda {
                primera = Some(oferta);
            }
        }
        Ok(primera.unwrap_or(Value::Null))
    }

    /// Tiendas que deben recibir una oferta automática para un item.
    async fn tiendas_para_item(
        &self,
        empresa_id: &str,
        negocio_id: Option<&str>,
    ) -> Result<Vec<String>, ApiError> {
        let mut tx = self
            .db
            .transaccion_servicio()
            .await
            .map_err(crate::db::interno)?;
        let filas = sqlx::query(
            "SELECT id::text AS id FROM stores.tiendas
              WHERE empresa_id = $1::uuid
                AND ($2::uuid IS NULL OR negocio_id = $2::uuid OR negocio_id IS NULL)
              ORDER BY creado_en ASC, id ASC",
        )
        .bind(empresa_id)
        .bind(negocio_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(crate::db::interno)?;
        tx.commit().await.map_err(crate::db::interno)?;
        Ok(filas
            .iter()
            .map(|fila| fila.get::<String, _>("id"))
            .collect())
    }

    /// Sincroniza las ofertas automáticas de una tienda con los productos
    /// activos de su negocio. Es idempotente: solo crea las ofertas ausentes.
    pub async fn sincronizar_tienda(&self, tienda_id: &str) -> Result<(), ApiError> {
        if Uuid::parse_str(tienda_id).is_err() {
            return Ok(());
        }
        let mut tx = self
            .db
            .transaccion_servicio()
            .await
            .map_err(crate::db::interno)?;
        let fila = sqlx::query(
            "SELECT empresa_id::text AS empresa_id, negocio_id::text AS negocio_id
               FROM stores.tiendas WHERE id = $1::uuid",
        )
        .bind(tienda_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(crate::db::interno)?;
        tx.commit().await.map_err(crate::db::interno)?;
        let Some(fila) = fila else {
            return Ok(());
        };
        let empresa_id: String = fila
            .get::<Option<String>, _>("empresa_id")
            .unwrap_or_default();
        if empresa_id.is_empty() {
            return Ok(());
        }
        let negocio_id: Option<String> = fila.get("negocio_id");
        let Some(items) = self
            .catalogo
            .productos_activos(&empresa_id, negocio_id.as_deref())
            .await
        else {
            return Ok(());
        };
        let mut tx = self
            .db
            .transaccion_servicio()
            .await
            .map_err(crate::db::interno)?;
        let existentes = sqlx::query(
            "SELECT item_id::text AS item_id FROM stores.ofertas
              WHERE tienda_id = $1::uuid AND item_type = 'producto'",
        )
        .bind(tienda_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(crate::db::interno)?;
        tx.commit().await.map_err(crate::db::interno)?;
        let existentes: std::collections::HashSet<String> = existentes
            .iter()
            .map(|fila| fila.get::<String, _>("item_id"))
            .collect();
        for item in items {
            if item.tipo != "producto"
                || item.estado != "activo"
                || item.empresa_id != empresa_id
                || existentes.contains(&item.item_id)
            {
                continue;
            }
            if let Err(error) = self
                .publicar_item_en_tienda(
                    tienda_id,
                    &empresa_id,
                    &item,
                    None,
                    "NIO",
                    None,
                    true,
                    true,
                )
                .await
            {
                crate::logs::warn(
                    "stores.ofertas",
                    crate::campos! {
                        "msg": "No se pudo crear la oferta automática",
                        "tienda_id": tienda_id,
                        "item_id": item.item_id,
                        "error": error.mensaje,
                    },
                );
            }
        }
        Ok(())
    }

    /// Sincroniza las tiendas operables por un usuario (vendedor propietario o
    /// personal asignado) para que las ofertas automáticas aparezcan al cargar
    /// su panel.
    pub async fn sincronizar_ofertas_usuario(&self, usuario_id: &str) -> Result<(), ApiError> {
        if Uuid::parse_str(usuario_id).is_err() {
            return Ok(());
        }
        let mut tx = self
            .db
            .transaccion_servicio()
            .await
            .map_err(crate::db::interno)?;
        let filas = sqlx::query(
            "SELECT DISTINCT t.id::text AS id
               FROM stores.tiendas t
              WHERE t.vendedor_id = $1::uuid
                 OR t.propietario_usuario_id = $1::uuid
                 OR EXISTS (
                   SELECT 1 FROM identity.asignaciones_personal ap
                    WHERE ap.usuario_id = $1::uuid
                      AND ap.tienda_id = t.id
                      AND ap.estado = 'activa'
                 )",
        )
        .bind(usuario_id)
        .fetch_all(&mut *tx)
        .await
        .map_err(crate::db::interno)?;
        tx.commit().await.map_err(crate::db::interno)?;
        for fila in filas {
            let tienda_id: String = fila.get("id");
            let _ = self.sincronizar_tienda(&tienda_id).await;
        }
        Ok(())
    }

    pub(super) async fn publicar_en_tienda(
        &self,
        tienda_id: &str,
        empresa_id: &str,
        item_id: &str,
        precio_venta_solicitado: Option<Money>,
        moneda: &str,
        participacion_empresa_porcentaje: Option<i64>,
    ) -> Result<Value, ApiError> {
        let Some(item) = self.catalogo.item(item_id).await else {
            return Err(ApiError::no_encontrado("Item", item_id));
        };
        self.publicar_item_en_tienda(
            tienda_id,
            empresa_id,
            &item,
            precio_venta_solicitado,
            moneda,
            participacion_empresa_porcentaje,
            false,
            false,
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn publicar_item_en_tienda(
        &self,
        tienda_id: &str,
        empresa_id: &str,
        item: &ItemExterno,
        precio_venta_solicitado: Option<Money>,
        moneda: &str,
        participacion_empresa_porcentaje: Option<i64>,
        permitir_agotado: bool,
        reutilizar_existente: bool,
    ) -> Result<Value, ApiError> {
        if item.empresa_id != empresa_id {
            return Err(ApiError::dominio(
                "ITEM_OTRA_EMPRESA",
                "La tienda solo puede publicar items de su empresa.",
            ));
        }
        if item.estado != "activo" {
            return Err(ApiError::conflicto(
                "No se puede publicar un item inactivo.",
            ));
        }
        if item.track_inventory && item.stock.unwrap_or(0) < 1 && !permitir_agotado {
            return Err(ApiError::conflicto(
                "No se puede publicar un item sin stock disponible.",
            ));
        }

        let precio_base = Money::parsear(&item.precio)?;
        let precio_venta = match precio_venta_solicitado {
            Some(precio) => precio_base.validar_precio_reventa(precio)?,
            None => precio_base.precio_minimo_reventa()?,
        };
        let mut tx = if reutilizar_existente {
            self.db
                .transaccion_servicio()
                .await
                .map_err(crate::db::interno)?
        } else {
            self.db.transaccion().await.map_err(crate::db::interno)?
        };
        let existente = sqlx::query(
            "SELECT id FROM stores.ofertas WHERE tienda_id = $1::uuid AND item_type = $2 AND item_id = $3::uuid",
        )
        .bind(tienda_id)
        .bind(&item.tipo)
        .bind(&item.item_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(crate::db::interno)?;
        if let Some(existente) = existente {
            let existente_id: Uuid = existente.get("id");
            if reutilizar_existente {
                let fila = sqlx::query(&format!(
                    "SELECT {COLUMNAS_OFERTA}
                       FROM stores.ofertas o
                       JOIN stores.tiendas t ON t.id = o.tienda_id
                      WHERE o.id = $1::uuid"
                ))
                .bind(existente_id.to_string())
                .fetch_one(&mut *tx)
                .await
                .map_err(crate::db::interno)?;
                tx.commit().await.map_err(crate::db::interno)?;
                let valor = fila_a_json(&fila).map_err(crate::db::interno)?;
                return serializar(&valor);
            }
            let _ = tx.rollback().await;
            return Err(ApiError::conflicto(
                "Este item ya esta publicado en tu tienda.",
            ));
        }

        let id = Uuid::new_v4();
        let atributos = if item.atributos.is_null() {
            json!({})
        } else {
            item.atributos.clone()
        };
        let stock_oferta = if item.track_inventory {
            Some(item.stock.unwrap_or(0).max(0))
        } else {
            None
        };
        let estado = if stock_oferta == Some(0) {
            "agotada"
        } else {
            "activa"
        };
        let fila = sqlx::query(
            "INSERT INTO stores.ofertas
               (id, tienda_id, item_type, item_id, sku,
                producto_nombre, atributos, imagen_objeto_id, precio_base_cents,
                precio_venta_cents, participacion_empresa_porcentaje, stock, estado, moneda)
             VALUES ($1, $2::uuid, $3, $4::uuid, $5, $6, $7::jsonb, NULL, $8::int, $9::int, $10, $11::int, $12, $13)
             RETURNING id",
        )
        .bind(id)
        .bind(tienda_id)
        .bind(&item.tipo)
        .bind(&item.item_id)
        .bind(&item.codigo)
        .bind(&item.nombre)
        .bind(atributos.to_string())
        .bind(precio_base.centavos)
        .bind(precio_venta.centavos)
        .bind(participacion_empresa_porcentaje)
        .bind(stock_oferta)
        .bind(estado)
        .bind(moneda)
        .fetch_optional(&mut *tx)
        .await
        .map_err(crate::db::interno)?;
        let Some(fila) = fila else {
            let _ = tx.rollback().await;
            return Err(ApiError::dominio(
                "OFERTA_FALLIDA",
                "No se pudo publicar el item.",
            ));
        };
        let oferta_id: Uuid = fila.get("id");
        sqlx::query(
            "INSERT INTO stores.historico_precios (oferta_id, precio_anterior_cents, precio_nuevo_cents, vigente_desde)
             VALUES ($1::uuid, NULL, $2::int, NOW())",
        )
        .bind(oferta_id)
        .bind(precio_venta.centavos)
        .execute(&mut *tx)
        .await
        .map_err(crate::db::interno)?;
        let fila = sqlx::query(&format!(
            "SELECT {COLUMNAS_OFERTA}
               FROM stores.ofertas o
               JOIN stores.tiendas t ON t.id = o.tienda_id
              WHERE o.id = $1::uuid"
        ))
        .bind(oferta_id.to_string())
        .fetch_one(&mut *tx)
        .await
        .map_err(crate::db::interno)?;
        tx.commit().await.map_err(crate::db::interno)?;
        let valor = fila_a_json(&fila).map_err(crate::db::interno)?;
        serializar(&valor)
    }
}
