-- 20261228_03_finance_tenant_rls.sql — aislamiento contable por tenant.
--
-- `finance.asientos` no tenía empresa_id, por lo que un tenant no podía
-- escribir/leer sus propios asientos sin depender de claims de servicio.
-- Se añade `empresa_id` (backfill desde comprobantes/órdenes), se define RLS
-- de tenant para asientos y detalles, se permite leer el plan de cuentas
-- (catálogo) y se mantiene la proyección `fn_refrescar_mes` funcionando bajo
-- RLS (se ejecuta con claims de servicio y restaura los claims originales).
BEGIN;

ALTER TABLE finance.asientos
  ADD COLUMN IF NOT EXISTS empresa_id uuid;
CREATE INDEX IF NOT EXISTS idx_finance_asientos_empresa
  ON finance.asientos (empresa_id);

UPDATE finance.asientos a
   SET empresa_id = COALESCE(
         (SELECT c.empresa_id
            FROM finance.comprobantes c
           WHERE c.id::text = a.referencia_id
           LIMIT 1),
         (SELECT t.empresa_id
            FROM orders.orden_vista o
            JOIN stores.tiendas t ON t.id = o.tienda_id
           WHERE o.id::text = a.referencia_id
           LIMIT 1)
       )
 WHERE a.empresa_id IS NULL;

DROP POLICY IF EXISTS finance_asientos_empresa ON finance.asientos;
CREATE POLICY finance_asientos_empresa ON finance.asientos
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin')
         OR empresa_id::text = (auth.jwt() ->> 'tenant_id'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin')
              OR empresa_id::text = (auth.jwt() ->> 'tenant_id'));

DROP POLICY IF EXISTS finance_asiento_detalles_empresa ON finance.asiento_detalles;
CREATE POLICY finance_asiento_detalles_empresa ON finance.asiento_detalles
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin')
         OR EXISTS (
           SELECT 1 FROM finance.asientos a
            WHERE a.id = asiento_id
              AND a.empresa_id::text = (auth.jwt() ->> 'tenant_id')
         ))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin')
              OR EXISTS (
           SELECT 1 FROM finance.asientos a
            WHERE a.id = asiento_id
              AND a.empresa_id::text = (auth.jwt() ->> 'tenant_id')
         ));

-- El plan de cuentas es un catálogo contable global de solo lectura para
-- tenants; las mutaciones siguen reservadas a administración/servicio.
DROP POLICY IF EXISTS plan_cuentas_lectura ON finance.plan_cuentas;
CREATE POLICY plan_cuentas_lectura ON finance.plan_cuentas
  FOR SELECT TO authenticated
  USING (codigo IS NOT NULL);

-- Refresco de proyecciones: se ejecuta con claims de servicio (las proyecciones
-- agregan todos los tenants y son admin-only) y restaura los claims del
-- llamador al salir.
CREATE OR REPLACE FUNCTION finance.fn_refrescar_mes(p_mes date)
RETURNS void LANGUAGE plpgsql SECURITY DEFINER SET search_path = finance, public AS $$
DECLARE
  claims_previos text := current_setting('request.jwt.claims', true);
BEGIN
  PERFORM set_config('request.jwt.claims', '{"rol":"super_admin"}', true);
  -- Serializa refrescos concurrentes del mismo mes (race DELETE+INSERT → PK duplicado)
  PERFORM pg_advisory_xact_lock(hashtext('finance.asientos_vista:' || p_mes::text));
  DELETE FROM finance.asientos_vista WHERE periodo = p_mes;
  INSERT INTO finance.asientos_vista
    (id, fecha, concepto, tipo, referencia_tipo, referencia_id, moneda, estado,
     creado_por, creado_en, debe_cents, haber_cents, periodo, detalles_jsonb)
  SELECT a.id, a.fecha, a.concepto, a.tipo, a.referencia_tipo, a.referencia_id,
         a.moneda, a.estado, a.creado_por, a.creado_en,
         COALESCE(d.debe_cents, 0), COALESCE(d.haber_cents, 0),
         date_trunc('month', a.fecha)::date,
         COALESCE(d.aggs, '[]'::jsonb)
  FROM finance.asientos a
  LEFT JOIN (
    SELECT asiento_id,
           SUM(debe_cents) AS debe_cents, SUM(haber_cents) AS haber_cents,
           jsonb_agg(jsonb_build_object(
             'cuenta_codigo', cuenta_codigo, 'debe_cents', debe_cents,
             'haber_cents', haber_cents, 'concepto', d.concepto, 'orden', orden
           ) ORDER BY orden) AS aggs
    FROM finance.asiento_detalles d
    JOIN finance.asientos a2 ON a2.id = d.asiento_id
    WHERE date_trunc('month', a2.fecha)::date = p_mes
    GROUP BY asiento_id
  ) d ON d.asiento_id = a.id
  WHERE date_trunc('month', a.fecha)::date = p_mes;

  DELETE FROM finance.libro_mayor_mv WHERE periodo = p_mes;
  INSERT INTO finance.libro_mayor_mv
    (cuenta_codigo, periodo, debe_cents, haber_cents, saldo_cents, movimientos_jsonb, actualizado_en)
  SELECT c.codigo AS cuenta_codigo,
         p_mes AS periodo,
         SUM(d.debe_cents) AS debe_cents,
         SUM(d.haber_cents) AS haber_cents,
         CASE WHEN MAX(c.naturaleza) = 'DEUDORA'
              THEN SUM(d.debe_cents) - SUM(d.haber_cents)
              ELSE SUM(d.haber_cents) - SUM(d.debe_cents) END AS saldo_cents,
         COALESCE(jsonb_agg(d.mov ORDER BY d.fecha, d.asiento_id), '[]'::jsonb) AS movimientos_jsonb,
         NOW()
  FROM (
    SELECT a.id AS asiento_id, a.fecha, d.cuenta_codigo, d.debe_cents, d.haber_cents,
           jsonb_build_object(
             'asiento_id', a.id, 'fecha', a.fecha, 'concepto', d.concepto,
             'debe_cents', d.debe_cents, 'haber_cents', d.haber_cents, 'orden', d.orden
           ) AS mov
    FROM finance.asiento_detalles d
    JOIN finance.asientos a ON a.id = d.asiento_id
    WHERE a.estado = 'REGISTRADO' AND date_trunc('month', a.fecha)::date = p_mes
  ) d
  JOIN finance.plan_cuentas c ON c.codigo = d.cuenta_codigo
  GROUP BY c.codigo;
  PERFORM set_config('request.jwt.claims', COALESCE(claims_previos, ''), true);
EXCEPTION WHEN OTHERS THEN
  PERFORM set_config('request.jwt.claims', COALESCE(claims_previos, ''), true);
  RAISE;
END;
$$;

COMMIT;
