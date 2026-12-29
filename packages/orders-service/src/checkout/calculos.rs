use super::comunes::*;
use super::prelude::*;
use super::*;
use sqlx::Row;

impl Checkout {
    pub(super) async fn resolver_precios(
        &self,
        lineas: &[LineaAgrupada],
        por_id: &HashMap<String, OfertaExterna>,
        comando: &ComandoCrear,
    ) -> Result<HashMap<String, PrecioResuelto>, ApiError> {
        let mut resultado = HashMap::new();
        let mut por_empresa: HashMap<String, Vec<Value>> = HashMap::new();
        for linea in lineas {
            let Some(oferta) = por_id.get(&linea.oferta_id) else {
                continue;
            };
            if oferta.item_type == "alquiler" {
                continue;
            }
            por_empresa
                .entry(oferta.empresa_id.clone())
                .or_default()
                .push(json!({
                    "clave": oferta.id,
                    "item_id": oferta.item_id,
                    "cantidad": linea.cantidad,
                }));
        }

        for (empresa_id, grupo) in por_empresa {
            let respuesta = self
                .clientes
                .precios(
                    &empresa_id,
                    grupo,
                    comando.lista_precio_codigo.as_deref(),
                    comando.segmento_codigo.as_deref(),
                )
                .await;
            match respuesta {
                PreciosExternos::NoEncontrado => {
                    if comando.lista_precio_codigo.is_some() || comando.segmento_codigo.is_some() {
                        let id = comando
                            .lista_precio_codigo
                            .as_deref()
                            .or(comando.segmento_codigo.as_deref())
                            .unwrap_or("");
                        return Err(ApiError::no_encontrado("Lista de precios", id));
                    }
                }
                PreciosExternos::Error => {
                    if comando.lista_precio_codigo.is_some() || comando.segmento_codigo.is_some() {
                        return Err(ApiError::servicio_no_disponible("pricing-service"));
                    }
                }
                PreciosExternos::Ok(precios) => {
                    for precio in precios {
                        resultado.insert(
                            precio.clave,
                            PrecioResuelto {
                                origen: precio.origen,
                                precio_unitario_cents: precio.precio_unitario_cents,
                                promocion: precio.promocion,
                            },
                        );
                    }
                }
            }
        }
        Ok(resultado)
    }

    /// Asigna el porcentaje efectivo de participación empresarial por línea.
    ///
    /// Solo aplica a productos con vendedor (reventa). Si la oferta trae un
    /// override manual válido (7–35 %) se usa; si no, se calcula según las
    /// unidades vendidas del producto en los últimos 30 días. El resultado se
    /// congela en `participacion_empresa_bps`.
    pub(super) async fn asignar_participacion_empresa(
        &self,
        items: &mut [ItemOrden],
        ofertas: &HashMap<String, OfertaExterna>,
    ) {
        let mut pendientes: Vec<(String, String)> = Vec::new();
        let mut vistos: HashSet<(String, String)> = HashSet::new();
        for item in items.iter() {
            if item.item_type != "producto" || item.vendedor_id.is_none() {
                continue;
            }
            let override_valido = ofertas
                .get(&item.oferta_id)
                .and_then(|oferta| oferta.participacion_empresa_porcentaje)
                .filter(|valor| {
                    (money::PARTICIPACION_EMPRESA_PORCENTAJE_MIN
                        ..=money::PARTICIPACION_EMPRESA_PORCENTAJE_MAX)
                        .contains(valor)
                });
            if override_valido.is_none() {
                let clave = (item.empresa_id.clone(), item.item_id.clone());
                if vistos.insert(clave.clone()) {
                    pendientes.push(clave);
                }
            }
        }
        let rotacion = if pendientes.is_empty() {
            HashMap::new()
        } else {
            self.rotacion_unidades_30d(&pendientes).await
        };
        for item in items.iter_mut() {
            if item.item_type != "producto" || item.vendedor_id.is_none() {
                item.participacion_empresa_bps = 0;
                item.participacion_empresa_cents = 0;
                continue;
            }
            let override_valido = ofertas
                .get(&item.oferta_id)
                .and_then(|oferta| oferta.participacion_empresa_porcentaje)
                .filter(|valor| {
                    (money::PARTICIPACION_EMPRESA_PORCENTAJE_MIN
                        ..=money::PARTICIPACION_EMPRESA_PORCENTAJE_MAX)
                        .contains(valor)
                });
            let porcentaje = match override_valido {
                Some(valor) => valor,
                None => {
                    let unidades = rotacion
                        .get(&(item.empresa_id.clone(), item.item_id.clone()))
                        .copied()
                        .unwrap_or(0);
                    money::porcentaje_participacion_empresa_por_rotacion(unidades)
                }
            };
            item.participacion_empresa_bps = porcentaje * 100;
        }
    }

    async fn rotacion_unidades_30d(
        &self,
        claves: &[(String, String)],
    ) -> HashMap<(String, String), i64> {
        let mut item_ids: Vec<String> = claves.iter().map(|(_, item)| item.clone()).collect();
        item_ids.sort();
        item_ids.dedup();
        let mut salida = HashMap::new();
        let Ok(mut tx) = self.db.transaccion_servicio().await else {
            return salida;
        };
        let filas = sqlx::query(
            "SELECT item->>'empresa_id' AS empresa_id,
                    item->>'item_id' AS item_id,
                    COALESCE(SUM(CASE
                      WHEN COALESCE(item->>'cantidad', '0') ~ '^[0-9]+$'
                      THEN (item->>'cantidad')::bigint ELSE 0 END), 0)::bigint AS unidades
               FROM orders.orden_vista o
               CROSS JOIN LATERAL jsonb_array_elements(o.items_json) AS item
              WHERE o.estado IN ('pagada', 'en_preparacion', 'enviada', 'aceptada', 'entregada')
                AND o.creado_en >= NOW() - ($1::int * INTERVAL '1 day')
                AND item->>'item_id' = ANY($2::text[])
              GROUP BY 1, 2",
        )
        .bind(money::ROTACION_VENTANA_DIAS)
        .bind(&item_ids)
        .fetch_all(&mut *tx)
        .await;
        let filas = match filas {
            Ok(filas) => filas,
            Err(_) => return salida,
        };
        let _ = tx.commit().await;
        for fila in filas {
            let empresa: Option<String> = fila.try_get("empresa_id").ok();
            let item: Option<String> = fila.try_get("item_id").ok();
            let unidades: i64 = fila.try_get("unidades").unwrap_or(0);
            if let (Some(empresa), Some(item)) = (empresa, item) {
                salida.insert((empresa, item), unidades);
            }
        }
        salida
    }

    pub(super) async fn validar_capacidades(
        &self,
        items: &[ItemOrden],
        tipo_orden: &str,
        metodo_pago: &str,
    ) -> Result<HashMap<String, ConfiguracionOperativa>, ApiError> {
        let mut grupos: HashMap<(String, Option<String>), Vec<&ItemOrden>> = HashMap::new();
        for item in items {
            grupos
                .entry((item.empresa_id.clone(), item.negocio_id.clone()))
                .or_default()
                .push(item);
        }
        let empresas: Vec<String> = grupos
            .keys()
            .map(|(empresa, _)| empresa.clone())
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();
        for ((empresa, negocio), grupo) in grupos {
            let mut requeridas: HashSet<&str> = HashSet::new();
            if tipo_orden == "cotizacion" {
                requeridas.insert("cotizaciones");
            }
            if metodo_pago == "credito" {
                requeridas.insert("ventas_credito");
            }
            for item in &grupo {
                match item.fulfillment.as_deref() {
                    Some("delivery") => {
                        requeridas.insert("fulfillment_delivery");
                    }
                    Some("pickup") => {
                        requeridas.insert("fulfillment_pickup");
                    }
                    Some("onsite") => {
                        requeridas.insert("fulfillment_onsite");
                    }
                    Some("digital") => {
                        requeridas.insert("fulfillment_digital");
                    }
                    _ => {}
                }
            }
            if requeridas.is_empty() {
                continue;
            }
            let capacidades: Vec<String> = requeridas.iter().map(|c| c.to_string()).collect();
            let filas = self
                .clientes
                .capacidades(
                    std::slice::from_ref(&empresa),
                    negocio.as_deref(),
                    &capacidades,
                )
                .await
                .ok_or_else(|| ApiError::servicio_no_disponible("identity-service"))?;
            let activas: HashSet<&str> = filas
                .iter()
                .filter(|fila| fila.activo && fila.empresa_id == empresa)
                .map(|fila| fila.capacidad_codigo.as_str())
                .collect();
            let faltantes: Vec<String> = capacidades
                .iter()
                .filter(|capacidad| !activas.contains(capacidad.as_str()))
                .cloned()
                .collect();
            if !faltantes.is_empty() {
                return Err(ApiError::capacidad_no_activa(&faltantes, &empresa));
            }
        }
        let mut configuraciones = HashMap::new();
        for empresa in &empresas {
            let config = match self.clientes.configuracion(empresa).await {
                ConfiguracionExterna::Ok(config) => config,
                ConfiguracionExterna::SinConfiguracion => continue,
                ConfiguracionExterna::Error => {
                    return Err(ApiError::servicio_no_disponible("identity-service"))
                }
            };
            if !config.fulfillment.is_empty() {
                for item in items.iter().filter(|item| &item.empresa_id == empresa) {
                    let fulfillment = item.fulfillment.as_deref();
                    if !fulfillment_permitido(&config, fulfillment) {
                        return Err(ApiError::dominio(
                            "FULFILLMENT_NO_PERMITIDO",
                            format!(
                                "El modelo operativo de la empresa no permite fulfillment \"{}\".",
                                fulfillment.unwrap_or("none")
                            ),
                        ));
                    }
                }
            }
            configuraciones.insert(empresa.clone(), config);
        }
        Ok(configuraciones)
    }

    /// Aplica IVA por línea con la configuración fiscal efectiva del tenant.
    /// Devuelve `(total de la orden, impuesto total)`. El descuento de cupón se
    /// reparte proporcionalmente para que el desglose por línea sea coherente.
    pub(super) async fn calcular_impuestos(
        &self,
        items: &mut [ItemOrden],
        descuento_cupon: i64,
        total_bruto: i64,
    ) -> Result<(i64, i64), ApiError> {
        let mut configs: HashMap<(String, Option<String>), Option<ConfiguracionFiscal>> =
            HashMap::new();
        for item in items.iter() {
            let clave = (item.empresa_id.clone(), item.negocio_id.clone());
            if let std::collections::hash_map::Entry::Vacant(entrada) = configs.entry(clave) {
                let config = self
                    .clientes
                    .configuracion_fiscal(&item.empresa_id, item.negocio_id.as_deref())
                    .await;
                entrada.insert(config);
            }
        }

        let ultimo = items.len().saturating_sub(1);
        let mut cupon_restante = descuento_cupon.max(0);
        let mut impuesto_total = 0i64;
        let mut total = 0i64;
        for (indice, item) in items.iter_mut().enumerate() {
            let neto = item
                .precio_unitario_cents
                .saturating_mul(item.cantidad)
                .saturating_sub(item.descuento_cents)
                .max(0);
            let cupon_linea = if total_bruto > 0 && cupon_restante > 0 {
                let calculado = if indice == ultimo {
                    cupon_restante
                } else {
                    ((descuento_cupon as f64 * neto as f64) / total_bruto as f64).round() as i64
                };
                calculado.clamp(0, neto.min(cupon_restante))
            } else {
                0
            };
            cupon_restante = (cupon_restante - cupon_linea).max(0);
            let neto_final = (neto - cupon_linea).max(0);
            item.descuento_cupon_cents = cupon_linea;
            let costo_linea = item
                .precio_base_unitario_cents
                .saturating_mul(item.cantidad)
                .max(0);
            let margen_linea = neto_final.saturating_sub(costo_linea).max(0);
            item.participacion_empresa_cents = if item.participacion_empresa_bps > 0 {
                money::participacion_empresa(margen_linea, item.participacion_empresa_bps)?
            } else {
                0
            };
            let config = configs
                .get(&(item.empresa_id.clone(), item.negocio_id.clone()))
                .and_then(|config| config.as_ref());
            let (tasa, exenta) = match config {
                Some(config) if config.impuesto_activo => config
                    .tasa(item.impuesto_codigo.as_deref())
                    .ok_or_else(|| {
                        ApiError::dominio(
                            "IMPUESTO_NO_DISPONIBLE",
                            format!(
                                "La región no tiene configurada la tasa {}.",
                                item.impuesto_codigo
                                    .as_deref()
                                    .unwrap_or(config.tasa_default_codigo.as_str())
                            ),
                        )
                    })?,
                Some(_) | None => (0.0, false),
            };
            let activo = config
                .map(|config| config.impuesto_activo && !exenta && tasa > 0.0)
                .unwrap_or(false);
            let tasa_bps = (tasa * 10_000.0).round().max(0.0) as i64;
            let (impuesto, total_linea) = if activo {
                if config
                    .map(|config| config.precios_con_impuesto)
                    .unwrap_or(true)
                {
                    let base = if tasa > 0.0 {
                        ((neto_final as f64) / (1.0 + tasa)).round().max(0.0) as i64
                    } else {
                        neto_final
                    };
                    ((neto_final - base).max(0), neto_final)
                } else {
                    let impuesto = ((neto_final as f64) * tasa).round().max(0.0) as i64;
                    (impuesto, neto_final + impuesto)
                }
            } else {
                (0, neto_final)
            };
            item.impuesto_cents = impuesto;
            item.tasa_impuesto_bps = if activo { tasa_bps } else { 0 };
            item.total_linea_cents = total_linea;
            impuesto_total = impuesto_total.saturating_add(impuesto);
            total = total.saturating_add(total_linea);
        }
        Ok((total, impuesto_total))
    }

    pub(super) async fn verificar_stock(&self, items: &[ItemOrden]) -> Result<(), ApiError> {
        let productos: Vec<&ItemOrden> = items
            .iter()
            .filter(|item| {
                item.item_type == "producto" && item.fulfillment.as_deref() != Some("digital")
            })
            .collect();
        if productos.is_empty() {
            return Ok(());
        }
        let skus: Vec<String> = {
            let mut vistos = HashSet::new();
            productos
                .iter()
                .filter(|item| vistos.insert(item.sku.to_lowercase()))
                .map(|item| item.sku.clone())
                .collect()
        };
        let Some(productos_catalogo) = self.clientes.items_lote(&skus).await else {
            return Ok(());
        };
        let por_clave: HashMap<String, &crate::clients::ItemStock> = productos_catalogo
            .iter()
            .map(|p| (format!("{}:{}", p.empresa_id, p.sku.to_lowercase()), p))
            .collect();
        let mut stock_por_ubicacion: HashMap<
            (String, String),
            Vec<crate::clients::StockUbicacion>,
        > = HashMap::new();
        for item in productos {
            let producto =
                por_clave.get(&format!("{}:{}", item.empresa_id, item.sku.to_lowercase()));
            let disponible = if let Some(ubicacion_id) = item.ubicacion_id.as_deref() {
                let clave = (item.empresa_id.clone(), ubicacion_id.to_string());
                if !stock_por_ubicacion.contains_key(&clave) {
                    let Some(stocks) = self
                        .clientes
                        .stock_ubicacion(
                            &item.empresa_id,
                            ubicacion_id,
                            std::slice::from_ref(&item.sku),
                        )
                        .await
                    else {
                        return Err(ApiError::servicio_no_disponible("inventory-service"));
                    };
                    stock_por_ubicacion.insert(clave.clone(), stocks);
                }
                let linea = stock_por_ubicacion.get(&clave).and_then(|lineas| {
                    lineas
                        .iter()
                        .find(|linea| linea.sku.eq_ignore_ascii_case(&item.sku))
                });
                let stock = linea.map(|linea| linea.stock).unwrap_or(0);
                let seriales = linea.map(|linea| linea.seriales_disponibles).unwrap_or(0);
                match producto {
                    Some(p) if p.track_serial => stock.min(seriales),
                    _ => stock,
                }
            } else {
                match producto {
                    Some(p) if p.track_serial => p.stock.min(p.seriales_disponibles),
                    Some(p) => p.stock,
                    None => 0,
                }
            };
            if producto.is_none() || disponible < item.cantidad {
                return Err(ApiError::nueva(
                    "CONFLICTO",
                    "Stock insuficiente (RN-03): se rechaza la orden.",
                    axum::http::StatusCode::CONFLICT,
                )
                .con_detalles(json!({
                    "sku": item.sku,
                    "cantidad_solicitada": item.cantidad,
                    "ubicacion_id": item.ubicacion_id,
                })));
            }
        }
        Ok(())
    }
}
