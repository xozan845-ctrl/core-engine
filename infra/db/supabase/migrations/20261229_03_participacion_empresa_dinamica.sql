-- Participación empresarial dinámica por oferta/producto (ADR-0066).
--
-- El porcentaje efectivo se calcula en checkout según la rotación reciente del
-- producto y el rango permitido es 7–50 %. La oferta puede guardar un override
-- manual nullable; NULL significa cálculo automático. La comisión se congela
-- por línea en commissions.comisiones junto con el porcentaje aplicado.
BEGIN;

ALTER TABLE stores.ofertas
  ADD COLUMN IF NOT EXISTS participacion_empresa_porcentaje integer;

DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1
      FROM pg_constraint
     WHERE conname = 'ofertas_participacion_empresa_check'
       AND conrelid = 'stores.ofertas'::regclass
  ) THEN
    ALTER TABLE stores.ofertas
      ADD CONSTRAINT ofertas_participacion_empresa_check
      CHECK (
        participacion_empresa_porcentaje IS NULL
        OR participacion_empresa_porcentaje BETWEEN 7 AND 50
      );
  END IF;
END $$;

ALTER TABLE commissions.comisiones
  ADD COLUMN IF NOT EXISTS participacion_empresa_porcentaje integer;

DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1
      FROM pg_constraint
     WHERE conname = 'comisiones_participacion_empresa_porcentaje_check'
       AND conrelid = 'commissions.comisiones'::regclass
  ) THEN
    ALTER TABLE commissions.comisiones
      ADD CONSTRAINT comisiones_participacion_empresa_porcentaje_check
      CHECK (
        participacion_empresa_porcentaje IS NULL
        OR participacion_empresa_porcentaje BETWEEN 7 AND 50
      );
  END IF;
END $$;

COMMIT;
