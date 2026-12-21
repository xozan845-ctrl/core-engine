-- ADR-0060: retiro de `scheduling-service` y del tipo de orden `reserva`.
--
-- Fase 5.3 (D4 de ADR-0059): el tipo `reserva` dependía de la agenda y de
-- `scheduling-service`, que se retira. Se hace soft-retire:
--   - inactiva `orders.tipos_orden.reserva` para rechazar altas nuevas;
--   - conserva la fila, sus transiciones y las órdenes/proyecciones históricas;
--   - añade una guarda que impide crear o reactivar `reserva`.
--
-- `fulfillment='onsite'` se conserva activo; las tablas y datos del esquema
-- histórico `scheduling` no se eliminan. No se edita ninguna migración
-- histórica (R-DB-6).
BEGIN;

DO $$
BEGIN
  IF to_regclass('orders.tipos_orden') IS NOT NULL THEN
    UPDATE orders.tipos_orden
       SET activo = false,
           actualizado_en = NOW()
     WHERE codigo = 'reserva'
       AND activo;
  END IF;
END $$;

DO $$
BEGIN
  IF to_regclass('orders.tipos_orden') IS NOT NULL THEN
    EXECUTE $fn$
      CREATE OR REPLACE FUNCTION orders.fn_validar_tipo_orden_vigente()
      RETURNS trigger
      LANGUAGE plpgsql
      AS $body$
      BEGIN
        IF NEW.codigo = 'reserva' AND NEW.activo THEN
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

COMMIT;
