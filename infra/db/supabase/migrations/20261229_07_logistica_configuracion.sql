-- ADR-0075: RLS de configuracion operativa de logistica por empresa.
BEGIN;

ALTER TABLE logistics.configuracion ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS configuracion_admin ON logistics.configuracion;
CREATE POLICY configuracion_admin ON logistics.configuracion
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));

DROP POLICY IF EXISTS configuracion_empresario ON logistics.configuracion;
CREATE POLICY configuracion_empresario ON logistics.configuracion
  FOR ALL TO authenticated
  USING (
    auth.rol() = 'empresario'
    AND empresa_id::text = (auth.jwt() ->> 'tenant_id')
  )
  WITH CHECK (
    auth.rol() = 'empresario'
    AND empresa_id::text = (auth.jwt() ->> 'tenant_id')
  );

GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE logistics.configuracion TO core_engine_logistics;

COMMIT;
