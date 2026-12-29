//! Dominio y repositorio de comisiones (RN-04 y RN-06).
//!
//! Réplica de `comisiones.service.ts`: cálculo inmutable, idempotencia por
//! `(order_id, linea_clave)`, compensación de devoluciones y pago simulado.

use crate::db::{centavos_i32, error_db, parsear_uuid, timestamp, uuid_opcional, uuid_texto, Db};
use crate::errors::ApiError;
use crate::money;
use async_trait::async_trait;
use serde::Serialize;
use sqlx::postgres::PgRow;
use sqlx::{Postgres, Row, Transaction};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Calculo {
    pub comision_cents: i64,
    pub monto_vendedor_cents: i64,
    pub monto_empresario_cents: i64,
    pub participacion_empresa_cents: i64,
}

pub struct Comision {
    pub id: String,
    pub order_id: String,
    pub linea_clave: Option<String>,
    pub empresa_id: Option<String>,
    pub negocio_id: Option<String>,
    pub tienda_id: Option<String>,
    pub vendedor_id: String,
    pub venta_cents: i64,
    pub comision_cents: i64,
    pub monto_vendedor_cents: i64,
    pub monto_empresario_cents: Option<i64>,
    /// Transferencia separada de la comisión de plataforma, calculada sobre
    /// el margen de reventa neto de descuentos y antes de impuestos.
    pub participacion_empresa_cents: i64,
    /// Porcentaje efectivo aplicado al margen de reventa (7–35 %).
    pub participacion_empresa_porcentaje: Option<i64>,
    pub estado: String,
    pub creado_en: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pago {
    pub id: String,
    pub order_id: String,
    pub monto_cents: i64,
    pub estado: String,
    pub metodo: String,
    pub proveedor: String,
    pub moneda: String,
    pub comision_pasarela_cents: i64,
    pub impuesto_pasarela_cents: i64,
    pub retencion_cents: i64,
    pub monto_liquidado_cents: i64,
    pub moneda_liquidacion: String,
    pub creado_en: String,
}

/// Datos de pago que llegan en `payment.procesado`. Los campos de liquidación
/// son opcionales para no romper eventos antiguos.
#[derive(Debug, Clone, Default)]
pub struct DatosPago {
    pub order_id: String,
    pub monto_cents: i64,
    pub metodo: String,
    pub proveedor: String,
    pub moneda: String,
    pub comision_pasarela_cents: i64,
    pub impuesto_pasarela_cents: i64,
    pub retencion_cents: i64,
    pub monto_liquidado_cents: i64,
    pub moneda_liquidacion: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatosLinea {
    pub order_id: String,
    pub linea_clave: String,
    pub empresa_id: String,
    pub negocio_id: Option<String>,
    pub tienda_id: String,
    pub vendedor_id: String,
    pub venta_cents: i64,
    /// Precio base del principal por toda la línea (unitario × cantidad).
    pub base_cents: i64,
    /// Porcentaje efectivo de participación empresarial congelado en la línea.
    pub participacion_empresa_porcentaje: Option<i64>,
    pub cantidad: i64,
}

impl Comision {
    pub(crate) fn desde_fila(fila: &PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: uuid_texto(fila, "id")?,
            order_id: uuid_texto(fila, "order_id")?,
            linea_clave: fila.try_get::<Option<String>, _>("linea_clave")?,
            empresa_id: uuid_opcional(fila, "empresa_id")?,
            negocio_id: uuid_opcional(fila, "negocio_id")?,
            tienda_id: uuid_opcional(fila, "tienda_id")?,
            vendedor_id: uuid_texto(fila, "vendedor_id")?,
            venta_cents: i64::from(fila.try_get::<i32, _>("venta_cents")?),
            comision_cents: i64::from(fila.try_get::<i32, _>("comision_cents")?),
            monto_vendedor_cents: i64::from(fila.try_get::<i32, _>("monto_vendedor_cents")?),
            monto_empresario_cents: fila
                .try_get::<Option<i32>, _>("monto_empresario_cents")?
                .map(i64::from),
            participacion_empresa_cents: fila
                .try_get::<Option<i32>, _>("participacion_empresa_cents")?
                .unwrap_or(0)
                .into(),
            participacion_empresa_porcentaje: fila
                .try_get::<Option<i32>, _>("participacion_empresa_porcentaje")?
                .map(i64::from),
            estado: fila.try_get::<String, _>("estado")?,
            creado_en: timestamp(fila, "creado_en")?,
        })
    }
}

impl Pago {
    pub(crate) fn desde_fila(fila: &PgRow) -> Result<Self, sqlx::Error> {
        Ok(Self {
            id: uuid_texto(fila, "id")?,
            order_id: uuid_texto(fila, "order_id")?,
            monto_cents: i64::from(fila.try_get::<i32, _>("monto_cents")?),
            estado: fila.try_get("estado")?,
            metodo: fila.try_get("metodo")?,
            proveedor: fila.try_get("proveedor")?,
            moneda: fila.try_get("moneda")?,
            comision_pasarela_cents: i64::from(fila.try_get::<i32, _>("comision_pasarela_cents")?),
            impuesto_pasarela_cents: i64::from(fila.try_get::<i32, _>("impuesto_pasarela_cents")?),
            retencion_cents: i64::from(fila.try_get::<i32, _>("retencion_cents")?),
            monto_liquidado_cents: i64::from(fila.try_get::<i32, _>("monto_liquidado_cents")?),
            moneda_liquidacion: fila.try_get("moneda_liquidacion")?,
            creado_en: timestamp(fila, "creado_en")?,
        })
    }
}

/// Cálculo puro del reparto económico (RN-04).
///
/// La comisión de plataforma se cobra primero sobre el **margen de reventa**
/// (`venta − precio base`). El empresario recibe el precio base más la
/// participación empresarial del margen; el vendedor recibe el remanente del
/// margen. Si la venta no supera el precio base, se reparte lo cobrado sin
/// montos negativos.
pub fn calcular_con_tasa(
    venta_cents: i64,
    base_cents: i64,
    participacion_empresa_cents: i64,
    tasa: f64,
) -> Result<Calculo, ApiError> {
    let venta = money::validar_centavos(venta_cents)?;
    let base = money::validar_centavos(base_cents)?;
    let participacion_solicitada = money::validar_centavos(participacion_empresa_cents)?;
    let margen = venta.saturating_sub(base);
    let comision = money::comision(margen, tasa)?;
    let remanente_margen = margen.saturating_sub(comision);
    let participacion_empresa = participacion_solicitada.min(remanente_margen);
    let vendedor = remanente_margen - participacion_empresa;
    let empresario = venta
        .saturating_sub(comision)
        .saturating_sub(participacion_empresa)
        .saturating_sub(vendedor);
    Ok(Calculo {
        comision_cents: comision,
        monto_vendedor_cents: vendedor,
        monto_empresario_cents: empresario,
        participacion_empresa_cents: participacion_empresa,
    })
}

/// Redondeo proporcional entero (medio hacia arriba), acotado a `total_parte`.
fn proporcional(total: i64, parte: i64, total_parte: i64) -> i64 {
    if total <= 0 || parte <= 0 || total_parte <= 0 {
        return 0;
    }
    let parte = parte.min(total_parte);
    ((i128::from(total) * i128::from(parte) + i128::from(total_parte) / 2)
        / i128::from(total_parte)) as i64
}

#[async_trait]
pub trait ComisionesPort: Send + Sync {
    fn calcular(
        &self,
        venta_cents: i64,
        base_cents: i64,
        participacion_empresa_cents: i64,
    ) -> Result<Calculo, ApiError>;
    fn tasa(&self) -> f64;
    async fn comisiones_de(&self, vendedor_id: &str) -> Result<Vec<Comision>, ApiError>;
    async fn comisiones_por_orden(&self, order_id: &str) -> Result<Vec<Comision>, ApiError>;
}

pub struct Comisiones {
    db: Arc<Db>,
    tasa: f64,
}

impl Comisiones {
    pub fn nueva(db: Arc<Db>, tasa: f64) -> Self {
        Self { db, tasa }
    }

    pub fn calcular(
        &self,
        venta_cents: i64,
        base_cents: i64,
        participacion_empresa_cents: i64,
    ) -> Result<Calculo, ApiError> {
        calcular_con_tasa(
            venta_cents,
            base_cents,
            participacion_empresa_cents,
            self.tasa,
        )
    }

    /// TC-08: registra la comisión de una línea entregada. None si ya existía.
    pub async fn acreditar_linea(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        datos: &DatosLinea,
    ) -> Result<Option<Comision>, ApiError> {
        self.acreditar_linea_con_participacion(tx, datos, 0, true)
            .await
    }

    /// Acredita la comisión de plataforma y registra separadamente la
    /// participación del principal sobre el margen neto de reventa.
    pub async fn acreditar_linea_con_participacion(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        datos: &DatosLinea,
        participacion_empresa_cents: i64,
        aplicar_comision: bool,
    ) -> Result<Option<Comision>, ApiError> {
        let tasa = if aplicar_comision { self.tasa } else { 0.0 };
        let calculo = calcular_con_tasa(
            datos.venta_cents,
            datos.base_cents,
            participacion_empresa_cents,
            tasa,
        )?;
        let transferencia = calculo.participacion_empresa_cents;
        let order_id = parsear_uuid(&datos.order_id)?;
        let existente = sqlx::query(
            "SELECT * FROM commissions.comisiones WHERE order_id = $1 AND linea_clave = $2",
        )
        .bind(order_id)
        .bind(&datos.linea_clave)
        .fetch_optional(&mut **tx)
        .await
        .map_err(error_db)?;
        if existente.is_some() {
            return Ok(None);
        }

        let fila = sqlx::query(
            "INSERT INTO commissions.comisiones
                (id, order_id, linea_clave, empresa_id, negocio_id, tienda_id, vendedor_id, venta_cents,
                 comision_cents, monto_vendedor_cents, monto_empresario_cents,
                 participacion_empresa_cents, participacion_empresa_porcentaje, cantidad, estado)
             VALUES (gen_random_uuid(), $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,'acreditada')
             RETURNING *",
        )
        .bind(order_id)
        .bind(&datos.linea_clave)
        .bind(parsear_uuid(&datos.empresa_id)?)
        .bind(
            datos
                .negocio_id
                .as_deref()
                .map(parsear_uuid)
                .transpose()?,
        )
        .bind(parsear_uuid(&datos.tienda_id)?)
        .bind(parsear_uuid(&datos.vendedor_id)?)
        .bind(centavos_i32(datos.venta_cents)?)
        .bind(centavos_i32(calculo.comision_cents)?)
        .bind(centavos_i32(calculo.monto_vendedor_cents)?)
        .bind(centavos_i32(calculo.monto_empresario_cents)?)
        .bind(centavos_i32(transferencia)?)
        .bind(datos.participacion_empresa_porcentaje)
        .bind(datos.cantidad as i32)
        .fetch_optional(&mut **tx)
        .await
        .map_err(error_db)?;
        let Some(fila) = fila else {
            return Err(ApiError::dominio(
                "COMISION_FALLIDA",
                "No se pudo acreditar la comision.",
            ));
        };
        Comision::desde_fila(&fila).map(Some).map_err(error_db)
    }

    /// RN-06 parcial: compensa de forma proporcional la comisión, el reparto
    /// de la empresa y la participación de reventa. Varias devoluciones nunca
    /// superan las cantidades originalmente acreditadas.
    pub async fn compensar_linea(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order_id: &str,
        linea_clave: &str,
        cantidad: i64,
        motivo: &str,
    ) -> Result<(), ApiError> {
        if cantidad <= 0 {
            return Ok(());
        }
        let order_uuid = parsear_uuid(order_id)?;
        let fila = sqlx::query(
            "SELECT * FROM commissions.comisiones
              WHERE order_id = $1 AND linea_clave = $2 FOR UPDATE",
        )
        .bind(order_uuid)
        .bind(linea_clave)
        .fetch_optional(&mut **tx)
        .await
        .map_err(error_db)?;
        let Some(fila) = fila else {
            return Ok(());
        };
        let comision = Comision::desde_fila(&fila).map_err(error_db)?;
        if comision.estado == "compensada" {
            return Ok(());
        }
        let cantidad_original = i64::from(fila.try_get::<i32, _>("cantidad").unwrap_or(1).max(1));
        let fila_comision = parsear_uuid(&comision.id)?;

        let previa: (i64, i64, i64, i64, i64) = sqlx::query_as(
            "SELECT COALESCE(SUM(cantidad), 0)::bigint,
                    COALESCE(-SUM(monto_cents), 0)::bigint,
                    COALESCE(-SUM(monto_empresario_cents), 0)::bigint,
                    COALESCE(-SUM(monto_comision_cents), 0)::bigint,
                    COALESCE(-SUM(monto_participacion_empresa_cents), 0)::bigint
               FROM commissions.compensaciones_devoluciones
              WHERE comision_id = $1",
        )
        .bind(fila_comision)
        .fetch_one(&mut **tx)
        .await
        .map_err(error_db)?;
        let nueva = (previa.0 + cantidad).min(cantidad_original);
        if nueva <= previa.0 {
            return Ok(());
        }
        let delta_vendedor =
            proporcional(comision.monto_vendedor_cents, nueva, cantidad_original) - previa.1;
        let delta_empresario = proporcional(
            comision.monto_empresario_cents.unwrap_or(0),
            nueva,
            cantidad_original,
        ) - previa.2;
        let delta_comision =
            proporcional(comision.comision_cents, nueva, cantidad_original) - previa.3;
        let delta_participacion = proporcional(
            comision.participacion_empresa_cents,
            nueva,
            cantidad_original,
        ) - previa.4;
        if delta_vendedor <= 0
            && delta_empresario <= 0
            && delta_comision <= 0
            && delta_participacion <= 0
        {
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO commissions.compensaciones_devoluciones
                (id, comision_id, order_id, vendedor_id, empresa_id, negocio_id, monto_cents,
                 monto_empresario_cents, monto_comision_cents, monto_participacion_empresa_cents,
                 cantidad, motivo, creado_en)
             VALUES (gen_random_uuid(), $1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,NOW())",
        )
        .bind(fila_comision)
        .bind(order_uuid)
        .bind(parsear_uuid(&comision.vendedor_id)?)
        .bind(
            comision
                .empresa_id
                .as_deref()
                .map(parsear_uuid)
                .transpose()?,
        )
        .bind(
            comision
                .negocio_id
                .as_deref()
                .map(parsear_uuid)
                .transpose()?,
        )
        .bind(centavos_i32(-delta_vendedor)?)
        .bind(centavos_i32(-delta_empresario)?)
        .bind(centavos_i32(-delta_comision)?)
        .bind(centavos_i32(-delta_participacion)?)
        .bind((nueva - previa.0) as i32)
        .bind(motivo)
        .execute(&mut **tx)
        .await
        .map_err(error_db)?;
        if nueva >= cantidad_original {
            sqlx::query("UPDATE commissions.comisiones SET estado = 'compensada' WHERE id = $1")
                .bind(fila_comision)
                .execute(&mut **tx)
                .await
                .map_err(error_db)?;
        }
        Ok(())
    }

    /// RN-06: la devolución total compensa lo que aún quede pendiente en cada
    /// línea. Las devoluciones parciales previas ya descontaron su parte.
    pub async fn compensar(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        order_id: &str,
        motivo: &str,
    ) -> Result<(), ApiError> {
        let order_uuid = parsear_uuid(order_id)?;
        let filas = sqlx::query(
            "SELECT linea_clave, cantidad FROM commissions.comisiones WHERE order_id = $1",
        )
        .bind(order_uuid)
        .fetch_all(&mut **tx)
        .await
        .map_err(error_db)?;
        for fila in filas {
            let Some(linea_clave) = fila
                .try_get::<Option<String>, _>("linea_clave")
                .ok()
                .flatten()
            else {
                continue;
            };
            let cantidad = i64::from(fila.try_get::<i32, _>("cantidad").unwrap_or(1).max(1));
            self.compensar_linea(tx, order_id, &linea_clave, cantidad, motivo)
                .await?;
        }
        Ok(())
    }

    /// Pago confirmado por la pasarela (`payment.procesado`).
    pub async fn registrar_pago(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        datos: &DatosPago,
    ) -> Result<Pago, ApiError> {
        let order_uuid = parsear_uuid(&datos.order_id)?;
        let existente = sqlx::query(
            "SELECT id, order_id, monto_cents, estado, metodo, proveedor, moneda,
                    comision_pasarela_cents, impuesto_pasarela_cents, retencion_cents,
                    monto_liquidado_cents, moneda_liquidacion, creado_en
             FROM commissions.pagos WHERE order_id = $1",
        )
        .bind(order_uuid)
        .fetch_optional(&mut **tx)
        .await
        .map_err(error_db)?;
        if let Some(fila) = existente {
            return Pago::desde_fila(&fila).map_err(error_db);
        }
        let metodo = if datos.metodo.trim().is_empty() {
            "simulado"
        } else {
            datos.metodo.as_str()
        };
        let fila = sqlx::query(
            "INSERT INTO commissions.pagos
               (id, order_id, monto_cents, estado, metodo, proveedor, moneda,
                comision_pasarela_cents, impuesto_pasarela_cents, retencion_cents,
                monto_liquidado_cents, moneda_liquidacion)
             VALUES (gen_random_uuid(), $1, $2, 'procesado', $3, $4, $5, $6, $7, $8, $9, $10)
             RETURNING id, order_id, monto_cents, estado, metodo, proveedor, moneda,
                       comision_pasarela_cents, impuesto_pasarela_cents, retencion_cents,
                       monto_liquidado_cents, moneda_liquidacion, creado_en",
        )
        .bind(order_uuid)
        .bind(centavos_i32(datos.monto_cents)?)
        .bind(metodo)
        .bind(&datos.proveedor)
        .bind(&datos.moneda)
        .bind(centavos_i32(datos.comision_pasarela_cents)?)
        .bind(centavos_i32(datos.impuesto_pasarela_cents)?)
        .bind(centavos_i32(datos.retencion_cents)?)
        .bind(centavos_i32(datos.monto_liquidado_cents)?)
        .bind(&datos.moneda_liquidacion)
        .fetch_optional(&mut **tx)
        .await
        .map_err(error_db)?;
        let Some(fila) = fila else {
            return Err(ApiError::dominio(
                "PAGO_FALLIDO",
                "No se pudo registrar el pago.",
            ));
        };
        Pago::desde_fila(&fila).map_err(error_db)
    }

    async fn listar(&self, sql: &str, valor: &str) -> Result<Vec<Comision>, ApiError> {
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let filas = sqlx::query(sql)
            .bind(parsear_uuid(valor)?)
            .fetch_all(&mut *tx)
            .await
            .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;
        filas
            .iter()
            .map(Comision::desde_fila)
            .collect::<Result<Vec<_>, _>>()
            .map_err(error_db)
    }
}

#[async_trait]
impl ComisionesPort for Comisiones {
    fn calcular(
        &self,
        venta_cents: i64,
        base_cents: i64,
        participacion_empresa_cents: i64,
    ) -> Result<Calculo, ApiError> {
        Comisiones::calcular(self, venta_cents, base_cents, participacion_empresa_cents)
    }

    fn tasa(&self) -> f64 {
        self.tasa
    }

    async fn comisiones_de(&self, vendedor_id: &str) -> Result<Vec<Comision>, ApiError> {
        self.listar(
            "SELECT id, order_id, linea_clave, empresa_id, negocio_id, tienda_id, vendedor_id, venta_cents,
                    comision_cents, monto_vendedor_cents, monto_empresario_cents,
                    participacion_empresa_cents, participacion_empresa_porcentaje, estado, creado_en
             FROM commissions.comisiones WHERE vendedor_id = $1
             ORDER BY creado_en DESC LIMIT 200",
            vendedor_id,
        )
        .await
    }

    async fn comisiones_por_orden(&self, order_id: &str) -> Result<Vec<Comision>, ApiError> {
        self.listar(
            "SELECT id, order_id, linea_clave, empresa_id, negocio_id, tienda_id, vendedor_id, venta_cents,
                    comision_cents, monto_vendedor_cents, monto_empresario_cents,
                    participacion_empresa_cents, participacion_empresa_porcentaje, estado, creado_en
             FROM commissions.comisiones WHERE order_id = $1",
            order_id,
        )
        .await
    }
}

/// Implementación para tests: el repositorio no está disponible.
pub struct ComisionesNoDisponible;

#[async_trait]
impl ComisionesPort for ComisionesNoDisponible {
    fn calcular(
        &self,
        venta_cents: i64,
        base_cents: i64,
        participacion_empresa_cents: i64,
    ) -> Result<Calculo, ApiError> {
        calcular_con_tasa(venta_cents, base_cents, participacion_empresa_cents, 0.12)
    }

    fn tasa(&self) -> f64 {
        0.12
    }

    async fn comisiones_de(&self, _vendedor_id: &str) -> Result<Vec<Comision>, ApiError> {
        Err(ApiError::servicio_no_disponible("commissions-service"))
    }

    async fn comisiones_por_orden(&self, _order_id: &str) -> Result<Vec<Comision>, ApiError> {
        Err(ApiError::servicio_no_disponible("commissions-service"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_cobrar_plataforma_sobre_margen_y_repartir_base_mas_participacion() {
        assert_eq!(
            calcular_con_tasa(115_000, 100_000, 1_050, 0.12).expect("calculo"),
            Calculo {
                comision_cents: 1_800,
                monto_vendedor_cents: 12_150,
                monto_empresario_cents: 100_000,
                participacion_empresa_cents: 1_050,
            }
        );
    }

    #[test]
    fn debe_asignar_todo_lo_cobrado_al_empresario_si_no_alcanza_la_base() {
        assert_eq!(
            calcular_con_tasa(10_000, 10_000, 0, 0.12).expect("calculo"),
            Calculo {
                comision_cents: 0,
                monto_vendedor_cents: 0,
                monto_empresario_cents: 10_000,
                participacion_empresa_cents: 0,
            }
        );
    }

    #[test]
    fn debe_cubrir_base_y_participacion_sin_montos_negativos() {
        // Venta mínima del 115 %: margen 15 %, comisión 12 % del margen y 7 % del margen.
        let calculo = calcular_con_tasa(115_000, 100_000, 1_050, 0.12).expect("calculo");
        assert_eq!(calculo.comision_cents, 1_800);
        assert_eq!(calculo.monto_vendedor_cents, 12_150);
        assert_eq!(calculo.monto_empresario_cents, 100_000);
        assert_eq!(calculo.participacion_empresa_cents, 1_050);
        assert_eq!(
            calculo.comision_cents
                + calculo.monto_vendedor_cents
                + calculo.monto_empresario_cents
                + calculo.participacion_empresa_cents,
            115_000
        );
    }

    #[test]
    fn debe_limitar_la_participacion_al_neto_disponible() {
        let calculo = calcular_con_tasa(1, 0, 1, 0.12).expect("calculo");
        assert_eq!(calculo.comision_cents, 0);
        assert_eq!(calculo.monto_vendedor_cents, 0);
        assert_eq!(calculo.monto_empresario_cents, 0);
        assert_eq!(calculo.participacion_empresa_cents, 1);
    }

    #[test]
    fn debe_mantener_la_suma_del_reparto_igual_al_neto() {
        for venta in [1_i64, 2, 99, 100, 10_000, 115_000, 1_000_000] {
            for base in [0_i64, venta / 2, venta] {
                for participacion in [0_i64, 1, 7, 700, 5_000] {
                    for tasa in [0.05_f64, 0.12, 0.25, 0.5, 0.9] {
                        let calculo =
                            calcular_con_tasa(venta, base, participacion, tasa).expect("calculo");
                        let neto = venta - calculo.comision_cents;
                        assert_eq!(
                            calculo.monto_vendedor_cents
                                + calculo.monto_empresario_cents
                                + calculo.participacion_empresa_cents,
                            neto
                        );
                        assert!(calculo.monto_vendedor_cents >= 0);
                        assert!(calculo.monto_empresario_cents >= 0);
                    }
                }
            }
        }
    }

    #[test]
    fn debe_rechazar_montos_negativos() {
        let error = calcular_con_tasa(10_000, -1, 0, 0.12).expect_err("base invalida");
        assert_eq!(error.codigo, "MONTO_INVALIDO");
        let error = calcular_con_tasa(10_000, 0, -1, 0.12).expect_err("participacion invalida");
        assert_eq!(error.codigo, "MONTO_INVALIDO");
    }
}
