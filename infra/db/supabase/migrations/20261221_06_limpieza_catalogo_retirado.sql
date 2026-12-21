-- ADR-0061: limpieza dura del catálogo retirado (fase 2 del plan).
--
-- Autorizada por el propietario del proyecto: los datos actuales son de
-- prueba, no hay proyecto en producción y no se exige preservar filas
-- históricas de catálogo/agenda. Se ejecuta después de la soft-retirada 04:
--   - reubica cualquier tenant de prueba en verticales/packs retirados
--     (farmacia -> retail; belleza/dental quedan inactivos) para liberar FKs;
--   - borra asociaciones y filas de packs retirados y verticales retiradas;
--   - borra modelos operativos no soportados;
--   - añade CHECK constraints de allowlist en verticales y packs;
--   - conserva las capacidades retiradas inactivas y los datos de negocio.
--
-- No se edita ninguna migración histórica (R-DB-6).
BEGIN;

DO $$
BEGIN
  IF to_regclass('identity.empresas') IS NOT NULL THEN
    UPDATE identity.empresas
       SET vertical_id = 'retail',
           pack_codigo = CASE
             WHEN pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental')
               THEN 'pack_retail_ecommerce'
             ELSE pack_codigo
           END,
           pack_version = CASE
             WHEN pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental')
               THEN 1
             ELSE pack_version
           END,
           estado = CASE
             WHEN vertical_id IN ('belleza', 'dental') THEN 'inactiva'
             ELSE estado
           END
     WHERE (vertical_id IS NOT NULL AND vertical_id NOT IN ('retail', 'flota'))
        OR pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental');
  END IF;

  IF to_regclass('identity.negocios') IS NOT NULL THEN
    UPDATE identity.negocios
       SET vertical_id = 'retail',
           pack_codigo = CASE
             WHEN pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental')
               THEN 'pack_retail_ecommerce'
             ELSE pack_codigo
           END,
           pack_version = CASE
             WHEN pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental')
               THEN 1
             ELSE pack_version
           END,
           estado = CASE
             WHEN vertical_id IN ('belleza', 'dental') THEN 'inactivo'
             ELSE estado
           END
     WHERE vertical_id NOT IN ('retail', 'flota')
        OR pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental');
  END IF;

  IF to_regclass('identity.pack_migraciones') IS NOT NULL THEN
    UPDATE identity.pack_migraciones
       SET estado = 'aplicado',
           detalles = detalles || jsonb_build_object('limpieza_dura', true)
     WHERE estado <> 'aplicado';
  END IF;

  IF to_regclass('identity.pack_regiones') IS NOT NULL THEN
    DELETE FROM identity.pack_regiones
     WHERE pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental');
  END IF;

  IF to_regclass('identity.pack_modelos') IS NOT NULL THEN
    DELETE FROM identity.pack_modelos
     WHERE pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental')
        OR modelo_codigo IN ('comercio_trazable', 'servicios_agendados', 'mixto');
  END IF;

  IF to_regclass('identity.pack_capacidades') IS NOT NULL THEN
    DELETE FROM identity.pack_capacidades
     WHERE pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental');
  END IF;

  IF to_regclass('identity.packs') IS NOT NULL THEN
    DELETE FROM identity.packs
     WHERE codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental');
  END IF;

  IF to_regclass('identity.plantillas_roles') IS NOT NULL THEN
    DELETE FROM identity.plantillas_roles
     WHERE vertical_id NOT IN ('retail', 'flota');
  END IF;

  IF to_regclass('identity.vertical_capacidades') IS NOT NULL THEN
    DELETE FROM identity.vertical_capacidades
     WHERE vertical_codigo NOT IN ('retail', 'flota');
  END IF;

  IF to_regclass('identity.verticales') IS NOT NULL THEN
    DELETE FROM identity.verticales
     WHERE codigo NOT IN ('retail', 'flota');
  END IF;

  IF to_regclass('identity.modelos_operacion') IS NOT NULL THEN
    DELETE FROM identity.modelos_operacion
     WHERE codigo IN ('comercio_trazable', 'servicios_agendados', 'mixto');
  END IF;
END $$;

DO $$
BEGIN
  IF to_regclass('identity.verticales') IS NOT NULL
     AND NOT EXISTS (
       SELECT 1 FROM pg_constraint WHERE conname = 'verticales_soporte_check'
     ) THEN
    ALTER TABLE identity.verticales
      ADD CONSTRAINT verticales_soporte_check
      CHECK (codigo IN ('retail', 'flota'));
  END IF;

  IF to_regclass('identity.packs') IS NOT NULL
     AND NOT EXISTS (
       SELECT 1 FROM pg_constraint WHERE conname = 'packs_vertical_soporte_check'
     ) THEN
    ALTER TABLE identity.packs
      ADD CONSTRAINT packs_vertical_soporte_check
      CHECK (vertical_codigo IN ('retail', 'flota'));
  END IF;
END $$;

COMMIT;
