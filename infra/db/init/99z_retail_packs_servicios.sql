-- Los packs Retail Ecommerce y Restaurante permiten productos y servicios.
--
-- El modelo base `comercio` declara solo `producto`; estos packs ya exponen la
-- pestaña de servicios del catálogo y deben poder crearlos. El override vive
-- en `pack_modelos.config` y identity lo fusiona con la configuración del modelo.
BEGIN;

UPDATE identity.pack_modelos
   SET config = config || '{"items":["producto","servicio"]}'::jsonb
 WHERE pack_codigo IN ('pack_retail_ecommerce', 'pack_retail_restaurante')
   AND pack_version = 1
   AND modelo_codigo = 'comercio';

COMMIT;
