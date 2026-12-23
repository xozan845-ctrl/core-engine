-- Habilita al cajero de retail la lectura y gestión de ofertas de su tienda.
--
-- La plantilla `cajero` solo incluía catálogo y órdenes, por lo que un cajero
-- invitado recibía 403 al publicar ofertas aunque estuviera asignado a una
-- tienda. Se agregan las acciones mínimas para operar ofertas y leer la ficha
-- de la tienda, tanto en la plantilla como en los roles ya materializados de
-- los negocios retail existentes. Idempotente y tolerante a esquemas parciales
-- (R-DB-6, R-SB-2).
BEGIN;

DO $$
BEGIN
  IF to_regclass('identity.plantillas_roles') IS NOT NULL THEN
    UPDATE identity.plantillas_roles r
       SET permisos = jsonb_set(
         r.permisos,
         '{acciones}',
         (
           SELECT jsonb_agg(DISTINCT accion ORDER BY accion)
             FROM (
               SELECT jsonb_array_elements_text(
                        COALESCE(r.permisos->'acciones', '[]'::jsonb)
                      ) AS accion
               UNION ALL SELECT 'tiendas.leer'
               UNION ALL SELECT 'tiendas.ofertas.leer'
               UNION ALL SELECT 'tiendas.ofertas.gestionar'
             ) acciones
         ),
         true
       )
     WHERE r.vertical_id = 'retail'
       AND r.codigo = 'cajero';
  END IF;

  IF to_regclass('identity.roles_empresa') IS NOT NULL
     AND to_regclass('identity.negocios') IS NOT NULL
     AND to_regclass('identity.empresas') IS NOT NULL THEN
    UPDATE identity.roles_empresa r
       SET permisos = jsonb_set(
             r.permisos,
             '{acciones}',
             (
               SELECT jsonb_agg(DISTINCT accion ORDER BY accion)
                 FROM (
                   SELECT jsonb_array_elements_text(
                            COALESCE(r.permisos->'acciones', '[]'::jsonb)
                          ) AS accion
                   UNION ALL SELECT 'tiendas.leer'
                   UNION ALL SELECT 'tiendas.ofertas.leer'
                   UNION ALL SELECT 'tiendas.ofertas.gestionar'
                 ) acciones
             ),
             true
           ),
           actualizado_en = NOW()
     WHERE r.codigo = 'cajero'
       AND (
         EXISTS (
           SELECT 1
             FROM identity.negocios n
            WHERE n.id = r.negocio_id
              AND n.vertical_id = 'retail'
         )
         OR (
           r.negocio_id IS NULL
           AND EXISTS (
             SELECT 1
               FROM identity.empresas e
              WHERE e.id = r.empresa_id
                AND e.vertical_id = 'retail'
           )
         )
       );
  END IF;
END $$;

COMMIT;
