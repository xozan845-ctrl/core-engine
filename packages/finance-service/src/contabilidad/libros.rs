use super::*;

impl Contabilidad {
    pub async fn libro_diario(
        &self,
        desde: Option<DateTime<Utc>>,
        hasta: Option<DateTime<Utc>>,
        limite: i64,
    ) -> Result<Vec<Asiento>, ApiError> {
        let limite = limite.clamp(1, 500);
        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let filas = sqlx::query(
            "SELECT a.id, a.fecha, a.concepto, a.tipo, a.referencia_tipo, a.referencia_id,
                    a.moneda, a.estado, a.creado_por, a.creado_en,
                    COALESCE(SUM(d.debe_cents), 0)::int AS debe_cents,
                    COALESCE(SUM(d.haber_cents), 0)::int AS haber_cents,
                    COALESCE(
                      jsonb_agg(jsonb_build_object(
                        'cuenta_codigo', d.cuenta_codigo,
                        'debe_cents', d.debe_cents,
                        'haber_cents', d.haber_cents,
                        'concepto', d.concepto,
                        'orden', d.orden
                      ) ORDER BY d.orden) FILTER (WHERE d.id IS NOT NULL),
                      '[]'::jsonb
                    ) AS detalles
               FROM finance.asientos a
               LEFT JOIN finance.asiento_detalles d ON d.asiento_id = a.id
              WHERE ($1::timestamptz IS NULL OR a.fecha >= $1)
                AND ($2::timestamptz IS NULL OR a.fecha <= $2)
              GROUP BY a.id
              ORDER BY a.fecha DESC, a.id
              LIMIT $3",
        )
        .bind(desde)
        .bind(hasta)
        .bind(limite)
        .fetch_all(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;

        Ok(filas
            .iter()
            .map(|fila| {
                let detalles: Value = jsonb(fila, "detalles").unwrap_or_else(|_| json!([]));
                Asiento {
                    id: uuid_texto(fila, "id").unwrap_or_default(),
                    fecha: timestamp(fila, "fecha").unwrap_or_default(),
                    concepto: fila.try_get("concepto").unwrap_or_default(),
                    tipo: fila.try_get("tipo").unwrap_or_default(),
                    referencia_tipo: fila.try_get("referencia_tipo").unwrap_or(None),
                    referencia_id: fila.try_get("referencia_id").unwrap_or(None),
                    moneda: fila.try_get("moneda").unwrap_or_default(),
                    estado: fila.try_get("estado").unwrap_or_default(),
                    creado_por: fila.try_get("creado_por").unwrap_or(None),
                    creado_en: timestamp(fila, "creado_en").unwrap_or_default(),
                    debe_cents: i64::from(fila.try_get::<i32, _>("debe_cents").unwrap_or(0)),
                    haber_cents: i64::from(fila.try_get::<i32, _>("haber_cents").unwrap_or(0)),
                    detalles: serde_json::from_value(detalles).unwrap_or_default(),
                }
            })
            .collect())
    }

    /// Libro mayor: saldo inicial + movimientos + saldo final por cuenta.
    /// Se calcula sobre `asientos`/`asiento_detalles` (protegidos por RLS de
    /// tenant) en lugar de `libro_mayor_mv`, que agrega todos los tenants.
    pub async fn libro_mayor(
        &self,
        cuenta_codigo: &str,
        hasta: Option<DateTime<Utc>>,
    ) -> Result<LibroMayor, ApiError> {
        let cuenta = self.cuenta(cuenta_codigo).await?;
        let Some(cuenta) = cuenta else {
            return Err(ApiError::dominio(
                "CUENTA_INEXISTENTE",
                format!("La cuenta {cuenta_codigo} no existe en el plan."),
            ));
        };
        let fin = hasta.unwrap_or_else(Utc::now);
        let inicio_mes = format!("{}-01", iso_ms(fin).get(0..7).unwrap_or("2026-01"));
        let saldo_en = |debe: i64, haber: i64| {
            if cuenta.naturaleza == "DEUDORA" {
                debe - haber
            } else {
                haber - debe
            }
        };

        let mut tx = self.db.transaccion().await.map_err(error_db)?;
        let saldo_previo: i64 = sqlx::query_scalar(
            "SELECT COALESCE(SUM(
                      CASE WHEN c.naturaleza = 'DEUDORA'
                           THEN d.debe_cents - d.haber_cents
                           ELSE d.haber_cents - d.debe_cents END
                    ), 0)::bigint
               FROM finance.asiento_detalles d
               JOIN finance.asientos a ON a.id = d.asiento_id
               JOIN finance.plan_cuentas c ON c.codigo = d.cuenta_codigo
              WHERE d.cuenta_codigo = $1
                AND a.estado = 'REGISTRADO'
                AND a.fecha < $2::date",
        )
        .bind(cuenta_codigo)
        .bind(&inicio_mes)
        .fetch_one(&mut *tx)
        .await
        .map_err(error_db)?;
        let saldo_inicial = saldo_en(saldo_previo, 0);

        let filas = sqlx::query(
            "SELECT jsonb_build_object(
                      'asiento_id', a.id,
                      'fecha', a.fecha,
                      'concepto', COALESCE(d.concepto, a.concepto),
                      'debe_cents', d.debe_cents,
                      'haber_cents', d.haber_cents,
                      'orden', d.orden
                    ) AS movimiento
               FROM finance.asiento_detalles d
               JOIN finance.asientos a ON a.id = d.asiento_id
              WHERE d.cuenta_codigo = $1
                AND a.estado = 'REGISTRADO'
                AND a.fecha >= $2::date
                AND a.fecha <= $3
              ORDER BY a.fecha, a.id, d.orden",
        )
        .bind(cuenta_codigo)
        .bind(&inicio_mes)
        .bind(fin)
        .fetch_all(&mut *tx)
        .await
        .map_err(error_db)?;
        tx.commit().await.map_err(error_db)?;

        let movimientos: Vec<Value> = filas
            .iter()
            .map(|fila| jsonb(fila, "movimiento").unwrap_or(Value::Null))
            .collect();
        let flujo: i64 = movimientos
            .iter()
            .map(|movimiento| {
                let debe = movimiento
                    .get("debe_cents")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let haber = movimiento
                    .get("haber_cents")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                saldo_en(debe, haber)
            })
            .sum();

        Ok(LibroMayor {
            cuenta: Some(cuenta),
            saldo_inicial_cents: saldo_inicial,
            saldo_final_cents: saldo_inicial + flujo,
            movimientos,
        })
    }

    /// Suma de ingresos del periodo (declaraciones de IR/IVA, cap. 4.4).
    pub async fn ingresos_del_periodo(
        &self,
        desde: DateTime<Utc>,
        hasta: DateTime<Utc>,
    ) -> Result<i64, ApiError> {
        let mut __rls_tx_7 = self.db.transaccion().await.map_err(error_db)?;

        let total: Option<i64> = sqlx::query_scalar(
            "SELECT COALESCE(SUM(d.debe_cents - d.haber_cents), 0)::bigint AS total
             FROM finance.asiento_detalles d
             JOIN finance.asientos a ON a.id = d.asiento_id
             JOIN finance.plan_cuentas c ON c.codigo = d.cuenta_codigo
             WHERE a.estado = 'REGISTRADO'
               AND c.tipo = 'INGRESO'
               AND a.fecha >= date_trunc('month', $1::timestamptz)
               AND a.fecha < date_trunc('month', $2::timestamptz) + INTERVAL '1 month'",
        )
        .bind(desde)
        .bind(hasta)
        .fetch_one(&mut *__rls_tx_7)
        .await
        .map_err(error_db)?;
        __rls_tx_7.commit().await.map_err(error_db)?;
        Ok(total.unwrap_or(0) as i64)
    }

    /// Suma de gastos y costos del periodo (base de la renta gravable).
    pub async fn gastos_del_periodo(
        &self,
        desde: DateTime<Utc>,
        hasta: DateTime<Utc>,
    ) -> Result<i64, ApiError> {
        let mut __rls_tx_8 = self.db.transaccion().await.map_err(error_db)?;

        let total: Option<i64> = sqlx::query_scalar(
            "SELECT COALESCE(SUM(d.haber_cents - d.debe_cents), 0)::bigint AS total
             FROM finance.asiento_detalles d
             JOIN finance.asientos a ON a.id = d.asiento_id
             JOIN finance.plan_cuentas c ON c.codigo = d.cuenta_codigo
             WHERE a.estado = 'REGISTRADO'
               AND c.tipo IN ('GASTO', 'COSTO')
               AND a.fecha >= date_trunc('month', $1::timestamptz)
               AND a.fecha < date_trunc('month', $2::timestamptz) + INTERVAL '1 month'",
        )
        .bind(desde)
        .bind(hasta)
        .fetch_one(&mut *__rls_tx_8)
        .await
        .map_err(error_db)?;
        __rls_tx_8.commit().await.map_err(error_db)?;
        Ok(total.unwrap_or(0) as i64)
    }
}
