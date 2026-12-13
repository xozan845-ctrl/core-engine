-- ADR-0057 · RLS de entitlements de add-ons por negocio.
--
-- La tabla nace en `init/99z_negocio_addons.sql`; su cobertura RLS se versiona
-- aquí para no editar `99_rls.sql` una vez aplicado (R-DB-6, R-SB-2).
--
-- Migración idempotente: las instalaciones nuevas ya reciben estas políticas
-- desde el init, y las bases existentes las reciben al aplicar este archivo.

ALTER TABLE identity.negocio_addons ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS negocio_addons_admin ON identity.negocio_addons;
DROP POLICY IF EXISTS negocio_addons_tenant_select ON identity.negocio_addons;
DROP POLICY IF EXISTS negocio_addons_app ON identity.negocio_addons;

CREATE POLICY negocio_addons_admin ON identity.negocio_addons
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'admin'));

CREATE POLICY negocio_addons_tenant_select ON identity.negocio_addons
  FOR SELECT TO authenticated
  USING (EXISTS (
    SELECT 1 FROM identity.negocios n
     WHERE n.id = negocio_id
       AND n.empresa_id::text = (auth.jwt() ->> 'tenant_id')
  ));

CREATE POLICY negocio_addons_app ON identity.negocio_addons
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'admin'));
