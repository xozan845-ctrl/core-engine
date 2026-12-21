-- ADR-0061: limpieza dura del esquema histórico `scheduling` y del tipo de
-- orden `reserva`.
--
-- Autorizada por el propietario del proyecto: los datos actuales son de
-- prueba, no hay proyecto en producción y no se exige preservar la agenda
-- histórica. Complementa la soft-retirada de ADR-0060/20261221_05.
--
-- No se edita ninguna migración histórica (R-DB-6). Las migraciones de init
-- que crean `scheduling` siguen siendo la fuente histórica; esta migración
-- deja el estado final sin el esquema retirado.
BEGIN;

DO $$
BEGIN
  IF to_regclass('orders.transiciones_orden') IS NOT NULL THEN
    DELETE FROM orders.transiciones_orden WHERE tipo_codigo = 'reserva';
  END IF;

  IF to_regclass('orders.tipos_orden') IS NOT NULL THEN
    DELETE FROM orders.tipos_orden WHERE codigo = 'reserva';

    EXECUTE $fn$
      CREATE OR REPLACE FUNCTION orders.fn_validar_tipo_orden_vigente()
      RETURNS trigger
      LANGUAGE plpgsql
      AS $body$
      BEGIN
        IF NEW.codigo = 'reserva' THEN
          RAISE EXCEPTION 'TIPO_ORDEN_NO_SOPORTADO: %', NEW.codigo
            USING ERRCODE = '23514';
        END IF;
        RETURN NEW;
      END $body$;
    $fn$;

    DROP TRIGGER IF EXISTS trg_tipos_orden_vigentes ON orders.tipos_orden;
    CREATE TRIGGER trg_tipos_orden_vigentes
      BEFORE INSERT OR UPDATE ON orders.tipos_orden
      FOR EACH ROW EXECUTE FUNCTION orders.fn_validar_tipo_orden_vigente();
  END IF;
END $$;

DROP SCHEMA IF EXISTS scheduling CASCADE;

COMMIT;
