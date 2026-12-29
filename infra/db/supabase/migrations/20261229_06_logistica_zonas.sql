-- ADR-0068: RLS de zonas de cobertura logisticas.
BEGIN;

ALTER TABLE logistics.zonas ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS zonas_admin ON logistics.zonas;
CREATE POLICY zonas_admin ON logistics.zonas
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));

DROP POLICY IF EXISTS zonas_empresario ON logistics.zonas;
CREATE POLICY zonas_empresario ON logistics.zonas
  FOR ALL TO authenticated
  USING (
    auth.rol() = 'empresario'
    AND empresa_id::text = (auth.jwt() ->> 'tenant_id')
  )
  WITH CHECK (
    auth.rol() = 'empresario'
    AND empresa_id::text = (auth.jwt() ->> 'tenant_id')
  );

GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE logistics.zonas TO core_engine_logistics;

COMMIT;
