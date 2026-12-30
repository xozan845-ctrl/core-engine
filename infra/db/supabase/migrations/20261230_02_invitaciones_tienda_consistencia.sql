-- 20261230_03_invitaciones_tienda_consistencia.sql — consistencia de invitaciones.
--
-- 1) Rol base `vendedor` garantizado en todas las empresas con los permisos
--    mínimos de tienda (las empresas antiguas podían tenerlo ausente, inactivo
--    o con `permisos = {}`).
-- 2) Un único enlace activo por empresa/negocio (los duplicados históricos se
--    revocan conservando el más reciente).
--
-- El enlace para crear tienda no configura participación del vendedor: el
-- modelo económico vigente usa precio de reventa y participación empresarial
-- dinámica por oferta (ADR-0058/ADR-0069).
--
-- Idempotente (R-DB-6).
BEGIN;

WITH duplicadas AS (
  SELECT id,
         ROW_NUMBER() OVER (
           PARTITION BY empresa_id, negocio_id
           ORDER BY creada_en DESC, id DESC
         ) AS posicion
    FROM identity.invitaciones_tienda
   WHERE estado = 'activa'
)
UPDATE identity.invitaciones_tienda i
   SET estado = 'revocada',
       revocada_en = COALESCE(i.revocada_en, NOW())
  FROM duplicadas d
 WHERE i.id = d.id
   AND d.posicion > 1;

CREATE UNIQUE INDEX IF NOT EXISTS idx_invitaciones_tienda_activa_por_negocio
  ON identity.invitaciones_tienda (empresa_id, negocio_id)
  WHERE estado = 'activa';

INSERT INTO identity.roles_empresa
  (empresa_id, codigo, nombre, permisos, creado_por)
SELECT e.id,
       'vendedor',
       'Vendedor',
       '{"version":1,"acciones":["tiendas.leer","tiendas.gestionar","tiendas.ofertas.leer","tiendas.ofertas.gestionar","catalogo.leer","catalogo.escribir","inventario.leer","inventario.escribir","ordenes.leer","ordenes.crear","ordenes.gestionar"]}'::jsonb,
       e.creado_por
  FROM identity.empresas e
 WHERE NOT EXISTS (
   SELECT 1 FROM identity.roles_empresa r
    WHERE r.empresa_id = e.id
      AND r.codigo = 'vendedor'
      AND r.negocio_id IS NULL
 )
ON CONFLICT DO NOTHING;

UPDATE identity.roles_empresa
   SET permisos = jsonb_set(
         COALESCE(NULLIF(permisos, '{}'::jsonb), '{"version":1}'::jsonb),
         '{acciones}',
         '["tiendas.leer","tiendas.gestionar","tiendas.ofertas.leer","tiendas.ofertas.gestionar","catalogo.leer","catalogo.escribir","inventario.leer","inventario.escribir","ordenes.leer","ordenes.crear","ordenes.gestionar"]'::jsonb,
         true
       ),
       actualizado_en = NOW()
 WHERE codigo = 'vendedor'
   AND negocio_id IS NULL
   AND COALESCE(jsonb_array_length(permisos->'acciones'), 0) = 0;

UPDATE identity.roles_empresa
   SET activo = true, actualizado_en = NOW()
 WHERE codigo = 'vendedor'
   AND negocio_id IS NULL
   AND activo = false;

COMMIT;
