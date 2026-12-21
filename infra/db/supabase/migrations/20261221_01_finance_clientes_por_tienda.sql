-- Aísla la cartera de clientes manuales/importados por tienda.
-- Los registros antiguos quedan sin tienda y no aparecen en la cartera de tienda.
BEGIN;

ALTER TABLE finance.workspace_registros
  ADD COLUMN IF NOT EXISTS tienda_id uuid;

CREATE INDEX IF NOT EXISTS idx_workspace_registros_tienda
  ON finance.workspace_registros (recurso, tienda_id)
  WHERE eliminado_en IS NULL;

DROP POLICY IF EXISTS workspace_registros_tienda ON finance.workspace_registros;
CREATE POLICY workspace_registros_tienda ON finance.workspace_registros
  FOR ALL TO authenticated
  USING (recurso = 'clientes'
         AND tienda_id::text = (auth.jwt() ->> 'tienda_id')
         AND (tenant_id IS NULL OR tenant_id::text = (auth.jwt() ->> 'tenant_id')))
  WITH CHECK (recurso = 'clientes'
              AND tienda_id::text = (auth.jwt() ->> 'tienda_id')
              AND (tenant_id IS NULL OR tenant_id::text = (auth.jwt() ->> 'tenant_id')));

COMMIT;
