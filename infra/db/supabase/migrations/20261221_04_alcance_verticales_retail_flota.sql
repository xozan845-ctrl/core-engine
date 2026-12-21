-- ADR-0059: alcance de verticales soportadas — solo `retail` y `flota`.
--
-- Migración incremental e idempotente de soft-retire:
--   - inactiva verticales y packs fuera de la allowlist (conserva filas
--     históricas y FKs);
--   - retira plantillas de roles y asignaciones de capacidades de verticales
--     retiradas;
--   - retira del catálogo activo las capacidades clínicas/de agenda y sus
--     asignaciones; conserva `inventario_lotes` como add-on opcional de retail
--     inactivo por defecto (D3);
--   - marca en `identity.pack_migraciones` a los tenants pendientes de
--     remediación (D1/D2/D5), sin borrar datos de tenants;
--   - instala guardas en BD para impedir crear o reactivar verticales/packs
--     fuera de `{retail, flota}`.
--
-- No se edita ninguna migración histórica (R-DB-6). La limpieza dura de filas
-- históricas queda para una migración posterior tras la remediación.
BEGIN;

-- 1) Inactivar verticales y packs no soportados (se conservan para auditoría/FK).
DO $$
BEGIN
  IF to_regclass('identity.verticales') IS NOT NULL THEN
    UPDATE identity.verticales
       SET activo = false
     WHERE codigo NOT IN ('retail', 'flota')
       AND activo;
  END IF;

  IF to_regclass('identity.packs') IS NOT NULL THEN
    UPDATE identity.packs
       SET activo = false,
           actualizado_en = NOW()
     WHERE vertical_codigo NOT IN ('retail', 'flota')
       AND activo;
  END IF;
END $$;

-- 2) Retirar plantillas de roles de verticales no soportadas.
DO $$
BEGIN
  IF to_regclass('identity.plantillas_roles') IS NOT NULL THEN
    DELETE FROM identity.plantillas_roles
     WHERE vertical_id NOT IN ('retail', 'flota');
  END IF;
END $$;

-- 3) Retirar asignaciones de capacidades de verticales/packs no soportados.
DO $$
BEGIN
  IF to_regclass('identity.pack_capacidades') IS NOT NULL THEN
    DELETE FROM identity.pack_capacidades
     WHERE (pack_codigo, pack_version) IN (
       SELECT codigo, version
         FROM identity.packs
        WHERE vertical_codigo NOT IN ('retail', 'flota')
     );
  END IF;

  IF to_regclass('identity.vertical_capacidades') IS NOT NULL THEN
    DELETE FROM identity.vertical_capacidades
     WHERE vertical_codigo NOT IN ('retail', 'flota');
  END IF;
END $$;

-- 4) Retirar del catálogo activo capacidades clínicas/de agenda (D4) y sus
--    asignaciones. Se conservan los datos históricos de empresas/negocios.
DO $$
BEGIN
  IF to_regclass('identity.capacidades') IS NOT NULL THEN
    UPDATE identity.capacidades
       SET activo = false
     WHERE codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')
       AND activo;
  END IF;

  IF to_regclass('identity.pack_capacidades') IS NOT NULL THEN
    DELETE FROM identity.pack_capacidades
     WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos');
  END IF;

  IF to_regclass('identity.vertical_capacidades') IS NOT NULL THEN
    DELETE FROM identity.vertical_capacidades
     WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos');
  END IF;

  IF to_regclass('identity.empresa_capacidades') IS NOT NULL THEN
    UPDATE identity.empresa_capacidades
       SET activo = false,
           actualizado_en = NOW()
     WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')
       AND activo;
  END IF;

  -- D3: `inventario_lotes` queda como add-on opcional de retail, inactivo por
  -- defecto. Si ya existe, no se reactiva ni se pisa su configuración.
  IF to_regclass('identity.vertical_capacidades') IS NOT NULL THEN
    INSERT INTO identity.vertical_capacidades
      (vertical_codigo, capacidad_codigo, config, activo)
    SELECT 'retail', 'inventario_lotes', '{}'::jsonb, false
     WHERE EXISTS (
       SELECT 1 FROM identity.verticales WHERE codigo = 'retail'
     )
       AND EXISTS (
       SELECT 1 FROM identity.capacidades WHERE codigo = 'inventario_lotes'
     )
    ON CONFLICT (vertical_codigo, capacidad_codigo) DO NOTHING;
  END IF;
END $$;

-- 5) Modelos de operación: retirar/inactivar los exclusivos de verticales no
--    soportadas o sin pack activo (D4); conservar historial en pack_modelos.
DO $$
BEGIN
  IF to_regclass('identity.modelos_operacion') IS NOT NULL THEN
    UPDATE identity.modelos_operacion
       SET activo = false,
           actualizado_en = NOW()
     WHERE codigo IN ('comercio_trazable', 'servicios_agendados', 'mixto')
       AND activo;
  END IF;

  IF to_regclass('identity.pack_modelos') IS NOT NULL THEN
    UPDATE identity.pack_modelos
       SET activo = false
     WHERE modelo_codigo IN ('comercio_trazable', 'servicios_agendados', 'mixto')
       AND activo;
  END IF;
END $$;

-- 6) Marcar tenants en verticales no soportadas para remediación (D1/D2).
--    No se borran empresas, negocios ni capacidades: solo auditoría.
DO $$
BEGIN
  IF to_regclass('identity.empresas') IS NOT NULL
     AND to_regclass('identity.pack_migraciones') IS NOT NULL
     AND to_regclass('identity.empresa_capacidades') IS NOT NULL THEN
    INSERT INTO identity.pack_migraciones (
      empresa_id, vertical_origen, tipo_empresa_origen, modalidad_origen,
      pack_codigo, pack_version, capacidades_antes, capacidades_despues,
      estado, detalles
    )
    SELECT e.id,
           e.vertical_id,
           NULL,
           NULL,
           e.pack_codigo,
           e.pack_version,
           (SELECT COUNT(*)::int FROM identity.empresa_capacidades ec WHERE ec.empresa_id = e.id),
           (SELECT COUNT(*)::int FROM identity.empresa_capacidades ec WHERE ec.empresa_id = e.id),
           'requiere_revision',
           jsonb_build_object('motivo', 'vertical_no_soportada', 'vertical', e.vertical_id)
      FROM identity.empresas e
     WHERE e.vertical_id IS NOT NULL
       AND e.vertical_id NOT IN ('retail', 'flota')
    ON CONFLICT (empresa_id) DO UPDATE
      SET estado = 'requiere_revision',
          detalles = EXCLUDED.detalles,
          migrado_en = NOW();
  END IF;
END $$;

-- 7) Guardas en BD (se crean después de inactivar filas históricas para que
--    la propia migración no se bloquee). Permiten mantener/desactivar filas
--    no soportadas, pero rechazan crearlas o reactivarlas.
CREATE OR REPLACE FUNCTION identity.fn_validar_vertical_soportada()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
  IF NEW.codigo NOT IN ('retail', 'flota') THEN
    IF TG_OP = 'INSERT' THEN
      -- Permite re-aplicar migraciones históricas idempotentes (24) sobre una
      -- fila histórica ya inactivada; el INSERT sigue sin poder crear filas
      -- nuevas (PK/ON CONFLICT no-op).
      IF EXISTS (
        SELECT 1 FROM identity.verticales
         WHERE codigo = NEW.codigo AND NOT activo
      ) THEN
        RETURN NEW;
      END IF;
      RAISE EXCEPTION 'VERTICAL_NO_SOPORTADA: %', NEW.codigo
        USING ERRCODE = '23514';
    ELSIF NEW.activo THEN
      RAISE EXCEPTION 'VERTICAL_NO_SOPORTADA: %', NEW.codigo
        USING ERRCODE = '23514';
    END IF;
  END IF;
  RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION identity.fn_validar_pack_soporte()
RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
  IF NEW.vertical_codigo NOT IN ('retail', 'flota') THEN
    IF TG_OP = 'INSERT' THEN
      -- Permite re-aplicar migraciones históricas idempotentes (29) sobre el
      -- pack histórico ya inactivado; no crea packs nuevos.
      IF EXISTS (
        SELECT 1 FROM identity.packs
         WHERE codigo = NEW.codigo
           AND version = NEW.version
           AND NOT activo
      ) THEN
        RETURN NEW;
      END IF;
      RAISE EXCEPTION 'VERTICAL_NO_SOPORTADA: %', NEW.vertical_codigo
        USING ERRCODE = '23514';
    ELSIF NEW.activo OR NEW.vertical_codigo IS DISTINCT FROM OLD.vertical_codigo THEN
      RAISE EXCEPTION 'VERTICAL_NO_SOPORTADA: %', NEW.vertical_codigo
        USING ERRCODE = '23514';
    END IF;
  END IF;
  RETURN NEW;
END $$;

DO $$
BEGIN
  IF to_regclass('identity.verticales') IS NOT NULL THEN
    DROP TRIGGER IF EXISTS trg_verticales_soporte ON identity.verticales;
    CREATE TRIGGER trg_verticales_soporte
      BEFORE INSERT OR UPDATE ON identity.verticales
      FOR EACH ROW EXECUTE FUNCTION identity.fn_validar_vertical_soportada();
  END IF;

  IF to_regclass('identity.packs') IS NOT NULL THEN
    DROP TRIGGER IF EXISTS trg_packs_soporte ON identity.packs;
    CREATE TRIGGER trg_packs_soporte
      BEFORE INSERT OR UPDATE ON identity.packs
      FOR EACH ROW EXECUTE FUNCTION identity.fn_validar_pack_soporte();
  END IF;
END $$;

COMMIT;
