-- ADR-0059/0061 · remediación de capacidades de tenants retirados.
--
-- Complementa a 20261221_04 y 20261221_06:
--   - desactiva capacidades clínicas/de agenda en empresa_capacidades,
--     negocio_capacidades y negocio_addons;
--   - reconstruye negocio_capacidades de negocios farmacia -> retail desde su
--     pack destino, conserva add-ons activos disponibles en retail y el
--     entitlement de inventario_lotes, y recalcula empresa_capacidades como
--     unión de sus negocios;
--   - marca pack_migraciones.detalles.capacidades_remediadas.
--
-- Idempotente y tolerante a esquemas parciales de fixtures (R-DB-6). No edita
-- migraciones anteriores.
BEGIN;

-- Paso A — Desactivar capacidades retiradas en todos los niveles.
DO $$
BEGIN
  IF to_regclass('identity.empresa_capacidades') IS NOT NULL THEN
    UPDATE identity.empresa_capacidades
       SET activo = false,
           actualizado_en = NOW()
     WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')
       AND activo;
  END IF;

  IF to_regclass('identity.negocio_capacidades') IS NOT NULL THEN
    UPDATE identity.negocio_capacidades
       SET activo = false,
           actualizado_en = NOW()
     WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')
       AND activo;
  END IF;

  IF to_regclass('identity.negocio_addons') IS NOT NULL THEN
    UPDATE identity.negocio_addons
       SET activo = false,
           actualizado_en = NOW()
     WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')
       AND activo;
  END IF;
END $$;

-- Paso B — Reconstruir capacidades de negocios migrados desde farmacia.
DO $$
BEGIN
  IF to_regclass('identity.pack_migraciones') IS NULL
     OR to_regclass('identity.empresas') IS NULL
     OR to_regclass('identity.negocios') IS NULL
     OR to_regclass('identity.negocio_capacidades') IS NULL
     OR to_regclass('identity.negocio_addons') IS NULL
     OR to_regclass('identity.pack_capacidades') IS NULL
     OR to_regclass('identity.vertical_capacidades') IS NULL
     OR to_regclass('identity.empresa_capacidades') IS NULL
     OR to_regclass('identity.capacidades') IS NULL THEN
    RETURN;
  END IF;

  -- Negocios activos de empresas que 04/06 reubicaron de farmacia a retail.
  CREATE TEMP TABLE _farm_migrated_negocios ON COMMIT DROP AS
  SELECT n.id AS negocio_id,
         n.empresa_id,
         n.pack_codigo,
         n.pack_version
    FROM identity.negocios n
    JOIN identity.empresas e ON e.id = n.empresa_id
    JOIN identity.pack_migraciones pm ON pm.empresa_id = e.id
   WHERE pm.vertical_origen = 'farmacia'
     AND e.vertical_id = 'retail'
     AND n.vertical_id = 'retail'
     AND e.pack_codigo = 'pack_retail_ecommerce'
     AND e.estado <> 'inactiva'
     AND n.estado <> 'inactivo';

  -- Negocios que tenían inventario_lotes activo (con fallback legado de empresa).
  CREATE TEMP TABLE _farm_lotes ON COMMIT DROP AS
  SELECT m.negocio_id
    FROM _farm_migrated_negocios m
   WHERE EXISTS (
           SELECT 1
             FROM identity.negocio_capacidades nc
            WHERE nc.negocio_id = m.negocio_id
              AND nc.capacidad_codigo = 'inventario_lotes'
              AND nc.activo = true
         )
      OR (
        NOT EXISTS (
          SELECT 1
            FROM identity.negocio_capacidades nc
           WHERE nc.negocio_id = m.negocio_id
        )
        AND EXISTS (
          SELECT 1
            FROM identity.empresa_capacidades ec
           WHERE ec.empresa_id = m.empresa_id
             AND ec.capacidad_codigo = 'inventario_lotes'
             AND ec.activo = true
        )
      )
      OR EXISTS (
        SELECT 1
          FROM identity.negocio_addons na
         WHERE na.negocio_id = m.negocio_id
           AND na.capacidad_codigo = 'inventario_lotes'
           AND na.activo = true
           AND (na.fin_en IS NULL OR na.fin_en > NOW())
      );

  -- Capacidades activas que no están en el pack destino pero sí disponibles en
  -- retail se conservan como add-ons legacy con referencia trazable.
  INSERT INTO identity.negocio_addons
    (negocio_id, capacidad_codigo, activo, origen, referencia,
     inicio_en, creado_en, actualizado_en)
  SELECT nc.negocio_id,
         nc.capacidad_codigo,
         true,
         'legacy',
         'migracion_farmacia_retail',
         NOW(),
         NOW(),
         NOW()
    FROM identity.negocio_capacidades nc
    JOIN _farm_migrated_negocios m ON m.negocio_id = nc.negocio_id
    JOIN identity.capacidades c
      ON c.codigo = nc.capacidad_codigo
     AND c.activo = true
    JOIN identity.vertical_capacidades vc
      ON vc.vertical_codigo = 'retail'
     AND vc.capacidad_codigo = nc.capacidad_codigo
   WHERE nc.activo = true
     AND nc.capacidad_codigo NOT IN ('historia_clinica', 'recetas', 'agenda_recursos')
     AND NOT EXISTS (
       SELECT 1
         FROM identity.pack_capacidades pc
        WHERE pc.pack_codigo = m.pack_codigo
          AND pc.pack_version = m.pack_version
          AND pc.capacidad_codigo = nc.capacidad_codigo
          AND pc.activo = true
     )
  ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
    SET activo = true,
        actualizado_en = NOW();

  -- Eliminar capacidades de negocio ajenas al pack destino y sin add-on vigente.
  DELETE FROM identity.negocio_capacidades nc
  USING _farm_migrated_negocios m
  WHERE nc.negocio_id = m.negocio_id
    AND NOT (
      nc.capacidad_codigo IN (
        SELECT pc.capacidad_codigo
          FROM identity.pack_capacidades pc
         WHERE pc.pack_codigo = m.pack_codigo
           AND pc.pack_version = m.pack_version
           AND pc.activo = true
      )
      OR EXISTS (
        SELECT 1
          FROM identity.negocio_addons na
         WHERE na.negocio_id = nc.negocio_id
           AND na.capacidad_codigo = nc.capacidad_codigo
           AND na.activo = true
           AND (na.fin_en IS NULL OR na.fin_en > NOW())
      )
    );

  -- Sincronizar negocio_capacidades con la matriz completa del pack destino.
  INSERT INTO identity.negocio_capacidades
    (negocio_id, capacidad_codigo, config, activo, actualizado_en)
  SELECT m.negocio_id,
         pc.capacidad_codigo,
         pc.config,
         pc.activo OR EXISTS (
           SELECT 1
             FROM identity.negocio_addons na
            WHERE na.negocio_id = m.negocio_id
              AND na.capacidad_codigo = pc.capacidad_codigo
              AND na.activo = true
              AND (na.fin_en IS NULL OR na.fin_en > NOW())
         ),
         NOW()
    FROM _farm_migrated_negocios m
    JOIN identity.pack_capacidades pc
      ON pc.pack_codigo = m.pack_codigo
     AND pc.pack_version = m.pack_version
  ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
    SET config = EXCLUDED.config,
        activo = EXCLUDED.activo,
        actualizado_en = NOW();

  -- Mantener activas las capacidades cubiertas por add-ons vigentes.
  INSERT INTO identity.negocio_capacidades
    (negocio_id, capacidad_codigo, config, activo, actualizado_en)
  SELECT m.negocio_id,
         na.capacidad_codigo,
         '{}'::jsonb,
         true,
         NOW()
    FROM _farm_migrated_negocios m
    JOIN identity.negocio_addons na ON na.negocio_id = m.negocio_id
    JOIN identity.capacidades c
      ON c.codigo = na.capacidad_codigo
     AND c.activo = true
    JOIN identity.vertical_capacidades vc
      ON vc.vertical_codigo = 'retail'
     AND vc.capacidad_codigo = na.capacidad_codigo
   WHERE na.activo = true
     AND (na.fin_en IS NULL OR na.fin_en > NOW())
     AND na.capacidad_codigo NOT IN ('historia_clinica', 'recetas', 'agenda_recursos')
  ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
    SET activo = true,
        actualizado_en = NOW();

  -- inventario_lotes: entitlement activo y capacidad activa si lo tenía.
  INSERT INTO identity.negocio_addons
    (negocio_id, capacidad_codigo, activo, origen, referencia,
     inicio_en, creado_en, actualizado_en)
  SELECT negocio_id,
         'inventario_lotes',
         true,
         'legacy',
         'migracion_farmacia_retail',
         NOW(),
         NOW(),
         NOW()
    FROM _farm_lotes
  ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
    SET activo = true,
        actualizado_en = NOW();

  INSERT INTO identity.negocio_capacidades
    (negocio_id, capacidad_codigo, config, activo, actualizado_en)
  SELECT negocio_id,
         'inventario_lotes',
         '{}'::jsonb,
         true,
         NOW()
    FROM _farm_lotes
  ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
    SET activo = true,
        actualizado_en = NOW();

  -- Recalcular empresa_capacidades como unión de todos los negocios afectados.
  DELETE FROM identity.empresa_capacidades ec
  USING (SELECT DISTINCT empresa_id FROM _farm_migrated_negocios) fe
  WHERE ec.empresa_id = fe.empresa_id;

  INSERT INTO identity.empresa_capacidades
    (empresa_id, capacidad_codigo, config, activo, actualizado_en)
  SELECT n.empresa_id,
         nc.capacidad_codigo,
         MIN(nc.config::text)::jsonb,
         bool_or(nc.activo),
         NOW()
    FROM identity.negocio_capacidades nc
    JOIN identity.negocios n ON n.id = nc.negocio_id
    JOIN (
      SELECT DISTINCT empresa_id FROM _farm_migrated_negocios
    ) fe ON fe.empresa_id = n.empresa_id
   GROUP BY n.empresa_id, nc.capacidad_codigo;

  -- Marca de auditoría en la migración de la empresa.
  UPDATE identity.pack_migraciones pm
     SET detalles = COALESCE(pm.detalles, '{}'::jsonb)
                    || jsonb_build_object('capacidades_remediadas', true),
         migrado_en = NOW()
   WHERE pm.empresa_id IN (SELECT DISTINCT empresa_id FROM _farm_migrated_negocios)
     AND COALESCE(pm.detalles ->> 'capacidades_remediadas', '') <> 'true';
END $$;

COMMIT;
