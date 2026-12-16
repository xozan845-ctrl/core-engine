-- RLS: el empresario puede gestionar las ofertas de las tiendas de su empresa.
--
-- `ofertas_vendedor_propias` solo cubre el rol `vendedor`. Las tiendas creadas
-- por el empresario tienen `propietario_usuario_id` y `vendedor_id NULL`, así
-- que publicar una oferta desde el onboarding fallaba con 500 al no pasar el
-- WITH CHECK de RLS. Se replica el criterio de `stores.tiendas`: mismo tenant.
BEGIN;

DROP POLICY IF EXISTS ofertas_empresario_tenant ON stores.ofertas;
CREATE POLICY ofertas_empresario_tenant ON stores.ofertas
  FOR ALL TO authenticated
  USING (
    auth.rol() = 'empresario'
    AND EXISTS (
      SELECT 1 FROM stores.tiendas t
       WHERE t.id = tienda_id
         AND t.empresa_id::text = (auth.jwt() ->> 'tenant_id')
    )
  )
  WITH CHECK (
    auth.rol() = 'empresario'
    AND EXISTS (
      SELECT 1 FROM stores.tiendas t
       WHERE t.id = tienda_id
         AND t.empresa_id::text = (auth.jwt() ->> 'tenant_id')
    )
  );

COMMIT;
