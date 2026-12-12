-- ADR-0057: packs especializados de Retail.
--
-- `restaurante` es un pack dentro de la vertical `retail`, no una vertical.
-- Los packs nuevos declaran sus capacidades de forma explícita: el núcleo
-- Retail + la capacidad del segmento. Los add-ons quedan inactivos por
-- defecto para que no aparezcan en el manifiesto hasta que se activen.
--
-- `pack_retail` v1 se conserva activo y sin cambios de capacidades para las
-- empresas existentes; solo se marca como legacy para el onboarding.
BEGIN;

INSERT INTO identity.packs
  (codigo, version, vertical_codigo, nombre, descripcion, config, activo)
VALUES
  (
    'pack_retail_ecommerce',
    1,
    'retail',
    'Retail Ecommerce',
    'Tienda online con catálogo, inventario, entregas, facturación y entrega digital.',
    '{"modelo":"comercio","segmento":"ecommerce"}'::jsonb,
    true
  ),
  (
    'pack_retail_restaurante',
    1,
    'retail',
    'Retail Restaurante',
    'Operación de restaurante, bar o café con mesas, comandas, catálogo y facturación.',
    '{"modelo":"comercio","segmento":"restaurante"}'::jsonb,
    true
  )
ON CONFLICT (codigo, version) DO UPDATE
SET vertical_codigo = EXCLUDED.vertical_codigo,
    nombre = EXCLUDED.nombre,
    descripcion = EXCLUDED.descripcion,
    config = EXCLUDED.config,
    activo = EXCLUDED.activo,
    actualizado_en = NOW();

-- Ambos packs usan el modelo operativo `comercio`; el segmento vive en
-- `packs.config.segmento`.
INSERT INTO identity.pack_modelos
  (pack_codigo, pack_version, modelo_codigo, config, activo)
SELECT p.codigo, 1, 'comercio', '{}'::jsonb, true
  FROM (VALUES ('pack_retail_ecommerce'), ('pack_retail_restaurante')) AS p(codigo)
ON CONFLICT (pack_codigo, pack_version, modelo_codigo) DO UPDATE
SET config = EXCLUDED.config,
    activo = EXCLUDED.activo;

-- Los packs nuevos heredan las regiones del pack legacy (hoy Nicaragua).
INSERT INTO identity.pack_regiones
  (pack_codigo, pack_version, region_codigo, predeterminada, activo, config)
SELECT p.codigo, 1, pr.region_codigo, pr.predeterminada, pr.activo, pr.config
  FROM (VALUES ('pack_retail_ecommerce'), ('pack_retail_restaurante')) AS p(codigo)
  JOIN identity.pack_regiones pr
    ON pr.pack_codigo = 'pack_retail'
   AND pr.pack_version = 1
ON CONFLICT (pack_codigo, pack_version, region_codigo) DO UPDATE
SET predeterminada = EXCLUDED.predeterminada,
    activo = EXCLUDED.activo,
    config = EXCLUDED.config;

-- Matriz explícita. `true` = incluido en el pack; `false` = add-on disponible
-- pero inactivo hasta que el negocio lo active/contrate.
WITH caps(pack_codigo, capacidad_codigo, activo) AS (
  VALUES
    -- Núcleo Retail para ambos packs.
    ('pack_retail_ecommerce', 'catalogo_items', true),
    ('pack_retail_ecommerce', 'inventario_stock', true),
    ('pack_retail_ecommerce', 'codigo_barras', true),
    ('pack_retail_ecommerce', 'fulfillment_delivery', true),
    ('pack_retail_ecommerce', 'fulfillment_pickup', true),
    ('pack_retail_ecommerce', 'facturacion', true),
    ('pack_retail_ecommerce', 'liquidaciones', true),
    -- Retail 100% transversal.
    ('pack_retail_ecommerce', 'facturacion_electronica', true),
    ('pack_retail_ecommerce', 'resenas_verificadas', true),
    ('pack_retail_ecommerce', 'analitica_negocios', true),
    -- Add-ons inactivos.
    ('pack_retail_ecommerce', 'contratos', false),
    ('pack_retail_ecommerce', 'suscripciones', false),
    ('pack_retail_ecommerce', 'registros', false),
    ('pack_retail_ecommerce', 'inteligencia_mercado', false),
    ('pack_retail_ecommerce', 'ventas_credito', false),
    ('pack_retail_ecommerce', 'fidelizacion', false),
    -- Específicas de Ecommerce.
    ('pack_retail_ecommerce', 'fulfillment_digital', true),
    ('pack_retail_ecommerce', 'mesas', false),

    -- Núcleo Retail para ambos packs.
    ('pack_retail_restaurante', 'catalogo_items', true),
    ('pack_retail_restaurante', 'inventario_stock', true),
    ('pack_retail_restaurante', 'codigo_barras', true),
    ('pack_retail_restaurante', 'fulfillment_delivery', true),
    ('pack_retail_restaurante', 'fulfillment_pickup', true),
    ('pack_retail_restaurante', 'facturacion', true),
    ('pack_retail_restaurante', 'liquidaciones', true),
    -- Retail 100% transversal.
    ('pack_retail_restaurante', 'facturacion_electronica', true),
    ('pack_retail_restaurante', 'resenas_verificadas', true),
    ('pack_retail_restaurante', 'analitica_negocios', true),
    -- Add-ons inactivos.
    ('pack_retail_restaurante', 'contratos', false),
    ('pack_retail_restaurante', 'suscripciones', false),
    ('pack_retail_restaurante', 'registros', false),
    ('pack_retail_restaurante', 'inteligencia_mercado', false),
    ('pack_retail_restaurante', 'ventas_credito', false),
    ('pack_retail_restaurante', 'fidelizacion', false),
    -- Específicas de Restaurante.
    ('pack_retail_restaurante', 'mesas', true),
    ('pack_retail_restaurante', 'fulfillment_digital', false)
)
INSERT INTO identity.pack_capacidades
  (pack_codigo, pack_version, capacidad_codigo, config, activo)
SELECT pack_codigo, 1, capacidad_codigo, '{}'::jsonb, activo
  FROM caps
ON CONFLICT (pack_codigo, pack_version, capacidad_codigo) DO UPDATE
SET config = EXCLUDED.config,
    activo = EXCLUDED.activo;

-- El pack histórico sigue disponible para las empresas existentes, pero el
-- onboarding no debe ofrecerlo a nuevas empresas: la landing ya envía los packs
-- especializados y el frontend excluye los presets marcados como legacy.
UPDATE identity.packs
SET config = config || '{"legacy": true}'::jsonb,
    actualizado_en = NOW()
WHERE codigo = 'pack_retail'
  AND version = 1
  AND NOT (config ? 'legacy');

COMMIT;
