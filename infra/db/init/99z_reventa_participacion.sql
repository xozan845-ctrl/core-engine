-- Cambios aditivos para la participación del empresario y el precio de reventa.
-- Conserva los márgenes y precios históricos; solo las ofertas nuevas
-- (margen legado NULL) deben cumplir el mínimo del 115 %.
ALTER TABLE stores.ofertas
  ALTER COLUMN margen DROP NOT NULL;

DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1
      FROM pg_constraint
     WHERE conname = 'ofertas_precio_venta_minimo_check'
       AND conrelid = 'stores.ofertas'::regclass
  ) THEN
    ALTER TABLE stores.ofertas
      ADD CONSTRAINT ofertas_precio_venta_minimo_check
      CHECK (
        margen IS NOT NULL
        OR (
          precio_base_cents >= 0
          AND precio_venta_cents::bigint >=
              (precio_base_cents::bigint * 115 + 99) / 100
        )
      ) NOT VALID;
  END IF;
END $$;

ALTER TABLE commissions.comisiones
  ADD COLUMN IF NOT EXISTS participacion_empresa_cents integer NOT NULL DEFAULT 0;

ALTER TABLE commissions.compensaciones_devoluciones
  ADD COLUMN IF NOT EXISTS monto_participacion_empresa_cents integer NOT NULL DEFAULT 0;

ALTER TABLE analytics.comisiones
  ADD COLUMN IF NOT EXISTS participacion_empresa_cents bigint NOT NULL DEFAULT 0;

-- Mantiene las proyecciones históricas alineadas con el origen canónico.
UPDATE analytics.comisiones AS analytics_comision
   SET participacion_empresa_cents = comision.participacion_empresa_cents
  FROM commissions.comisiones AS comision
 WHERE analytics_comision.order_id = comision.order_id
   AND analytics_comision.linea_clave = comision.linea_clave
   AND analytics_comision.participacion_empresa_cents
       IS DISTINCT FROM comision.participacion_empresa_cents;
