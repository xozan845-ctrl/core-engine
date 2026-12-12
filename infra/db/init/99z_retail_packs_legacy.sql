-- ADR-0057 · retirada operativa del pack_retail legacy.
--
-- Migra las empresas/negocios que siguen en `pack_retail` v1 a
-- `pack_retail_ecommerce` y reconstruye sus capacidades con el pack nuevo,
-- conservando únicamente los add-ons vigentes. El pack legacy se queda en la
-- tabla como histórico (FK/auditoría), marcado `legacy/deprecated`, pero el
-- onboarding ya no lo ofrece.
BEGIN;

CREATE TEMP TABLE retail_legacy_businesses ON COMMIT DROP AS
SELECT n.id, n.empresa_id
  FROM identity.negocios n
 WHERE n.pack_codigo = 'pack_retail'
   AND n.pack_version = 1;

DELETE FROM identity.negocio_capacidades nc
USING retail_legacy_businesses m
WHERE nc.negocio_id = m.id
  AND NOT (
    nc.capacidad_codigo IN (
      SELECT pc.capacidad_codigo
        FROM identity.pack_capacidades pc
       WHERE pc.pack_codigo = 'pack_retail_ecommerce'
         AND pc.pack_version = 1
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

INSERT INTO identity.negocio_capacidades
  (negocio_id, capacidad_codigo, config, activo, actualizado_en)
SELECT m.id, pc.capacidad_codigo, pc.config, pc.activo, NOW()
  FROM retail_legacy_businesses m
 CROSS JOIN identity.pack_capacidades pc
 WHERE pc.pack_codigo = 'pack_retail_ecommerce'
   AND pc.pack_version = 1
ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
SET config = EXCLUDED.config,
    activo = EXCLUDED.activo,
    actualizado_en = NOW();

UPDATE identity.negocios n
SET pack_codigo = 'pack_retail_ecommerce',
    pack_version = 1,
    actualizado_en = NOW()
FROM retail_legacy_businesses m
WHERE n.id = m.id;

UPDATE identity.empresas e
SET pack_codigo = 'pack_retail_ecommerce',
    pack_version = 1,
    actualizado_en = NOW()
WHERE e.pack_codigo = 'pack_retail'
  AND e.pack_version = 1;

DELETE FROM identity.empresa_capacidades ec
USING (SELECT DISTINCT empresa_id FROM retail_legacy_businesses) m
WHERE ec.empresa_id = m.empresa_id;

INSERT INTO identity.empresa_capacidades
  (empresa_id, capacidad_codigo, config, activo, actualizado_en)
SELECT m.empresa_id,
       nc.capacidad_codigo,
       MIN(nc.config::text)::jsonb,
       bool_or(nc.activo),
       NOW()
  FROM retail_legacy_businesses m
  JOIN identity.negocio_capacidades nc ON nc.negocio_id = m.id
 GROUP BY m.empresa_id, nc.capacidad_codigo;

UPDATE identity.packs
SET config = config || '{"legacy":true,"deprecated":true}'::jsonb,
    descripcion = 'Pack legacy; los tenants fueron migrados a Retail Ecommerce. No usar en altas.',
    actualizado_en = NOW()
WHERE codigo = 'pack_retail'
  AND version = 1;

COMMIT;
