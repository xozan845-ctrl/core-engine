-- ADR-0076: RLS del historial de transiciones de envíos.
BEGIN;

ALTER TABLE logistics.envio_eventos ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS envio_eventos_admin ON logistics.envio_eventos;
CREATE POLICY envio_eventos_admin ON logistics.envio_eventos
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));

DROP POLICY IF EXISTS envio_eventos_logistica ON logistics.envio_eventos;
CREATE POLICY envio_eventos_logistica ON logistics.envio_eventos
  FOR ALL TO authenticated
  USING (
    auth.rol() IN ('logistica', 'coordinador', 'supervisor', 'operativo')
    AND EXISTS (
      SELECT 1 FROM logistics.envios e
       WHERE e.id = envio_id
         AND e.proveedor_tenant_id::text = (auth.jwt() ->> 'tenant_id')
    )
  )
  WITH CHECK (
    auth.rol() IN ('logistica', 'coordinador', 'supervisor', 'operativo')
    AND EXISTS (
      SELECT 1 FROM logistics.envios e
       WHERE e.id = envio_id
         AND e.proveedor_tenant_id::text = (auth.jwt() ->> 'tenant_id')
    )
  );

DROP POLICY IF EXISTS envio_eventos_empresario ON logistics.envio_eventos;
CREATE POLICY envio_eventos_empresario ON logistics.envio_eventos
  FOR SELECT TO authenticated
  USING (
    auth.rol() = 'empresario'
    AND EXISTS (
      SELECT 1 FROM logistics.envios e
       WHERE e.id = envio_id
         AND e.empresa_id::text = (auth.jwt() ->> 'tenant_id')
    )
  );

COMMIT;
