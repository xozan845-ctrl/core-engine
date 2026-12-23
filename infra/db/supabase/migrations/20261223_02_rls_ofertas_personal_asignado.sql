-- RLS: permite al personal activo asignado a una tienda gestionar sus ofertas.
--
-- `ofertas_vendedor_propias` solo cubre al propietario con rol global vendedor
-- y `ofertas_empresario_tenant` al empresario. Un cajero invitado tiene rol
-- global `operativo` y una asignación activa en `identity.asignaciones_personal`;
-- sin esta política la publicación/edición fallaba por RLS. El alcance queda
-- acotado a la tienda asignada, la misma empresa y el tenant del token; la
-- autorización fina de permisos sigue viviendo en stores-service.
BEGIN;

DO $$
BEGIN
  IF to_regclass('stores.ofertas') IS NOT NULL
     AND to_regclass('stores.tiendas') IS NOT NULL
     AND to_regclass('identity.asignaciones_personal') IS NOT NULL THEN
    EXECUTE 'DROP POLICY IF EXISTS ofertas_personal_asignado ON stores.ofertas';
    EXECUTE $f$
      CREATE POLICY ofertas_personal_asignado ON stores.ofertas
        FOR ALL TO authenticated
        USING (
          EXISTS (
            SELECT 1
              FROM identity.asignaciones_personal ap
              JOIN stores.tiendas t ON t.id = ap.tienda_id
             WHERE ap.usuario_id = auth.uid()
               AND ap.tienda_id = stores.ofertas.tienda_id
               AND ap.estado = 'activa'
               AND t.empresa_id = ap.empresa_id
               AND ap.empresa_id::text = (auth.jwt() ->> 'tenant_id')
          )
        )
        WITH CHECK (
          EXISTS (
            SELECT 1
              FROM identity.asignaciones_personal ap
              JOIN stores.tiendas t ON t.id = ap.tienda_id
             WHERE ap.usuario_id = auth.uid()
               AND ap.tienda_id = stores.ofertas.tienda_id
               AND ap.estado = 'activa'
               AND t.empresa_id = ap.empresa_id
               AND ap.empresa_id::text = (auth.jwt() ->> 'tenant_id')
          )
        );
    $f$;
  END IF;
END $$;

COMMIT;
