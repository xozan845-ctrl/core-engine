-- Reduce el máximo de la participación empresarial de 50 % a 35 %.
--
-- El mínimo de 7 % se mantiene. Los registros existentes fuera de rango se
-- acotan al nuevo máximo antes de crear la restricción.
BEGIN;

ALTER TABLE stores.ofertas
  DROP CONSTRAINT IF EXISTS ofertas_participacion_empresa_check;

UPDATE stores.ofertas
   SET participacion_empresa_porcentaje = 35
 WHERE participacion_empresa_porcentaje > 35;

ALTER TABLE stores.ofertas
  ADD CONSTRAINT ofertas_participacion_empresa_check
  CHECK (
    participacion_empresa_porcentaje IS NULL
    OR participacion_empresa_porcentaje BETWEEN 7 AND 35
  );

ALTER TABLE commissions.comisiones
  DROP CONSTRAINT IF EXISTS comisiones_participacion_empresa_porcentaje_check;

UPDATE commissions.comisiones
   SET participacion_empresa_porcentaje = 35
 WHERE participacion_empresa_porcentaje > 35;

ALTER TABLE commissions.comisiones
  ADD CONSTRAINT comisiones_participacion_empresa_porcentaje_check
  CHECK (
    participacion_empresa_porcentaje IS NULL
    OR participacion_empresa_porcentaje BETWEEN 7 AND 35
  );

COMMIT;
