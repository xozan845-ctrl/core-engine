-- Elimina la participación configurable del vendedor sobre ventas.
--
-- El reparto económico queda con tres conceptos:
--   1. margen de la oferta (precio de venta vs. precio base);
--   2. comisión de plataforma (12 % por defecto);
--   3. participación empresarial del 7 % del margen de reventa (ADR-0058).
-- El empresario recibe el precio base más esa participación y el vendedor el
-- remanente neto. Las ventas históricas conservan sus montos congelados; solo
-- se retira la columna del porcentaje configurable y la metadata asociada.
BEGIN;

ALTER TABLE identity.usuarios
  DROP CONSTRAINT IF EXISTS usuarios_participacion_check;
ALTER TABLE identity.usuarios
  DROP COLUMN IF EXISTS participacion_porcentaje;

ALTER TABLE identity.asignaciones_personal
  DROP COLUMN IF EXISTS participacion_porcentaje;

ALTER TABLE stores.tiendas
  DROP CONSTRAINT IF EXISTS tiendas_participacion_check;
ALTER TABLE stores.tiendas
  DROP COLUMN IF EXISTS participacion_porcentaje;

ALTER TABLE commissions.comisiones
  DROP CONSTRAINT IF EXISTS comisiones_participacion_check;
ALTER TABLE commissions.comisiones
  DROP COLUMN IF EXISTS participacion_porcentaje;

ALTER TABLE analytics.comisiones
  DROP COLUMN IF EXISTS participacion_porcentaje;

DO $$
BEGIN
  IF to_regclass('identity.invitaciones_personal') IS NOT NULL THEN
    UPDATE identity.invitaciones_personal
       SET metadata = metadata - 'participacion_porcentaje'
     WHERE metadata ? 'participacion_porcentaje';
  END IF;
END $$;

COMMIT;
