-- ADR-0057 · entitlements de add-ons por negocio.
--
-- Un pack define defaults; un add-on es una capacidad opcional comprada o
-- habilitada por administración. La tabla separa el entitlement (lo que el
-- negocio puede activar) de `negocio_capacidades` (lo que está activo).
-- El empresario solo puede leer sus add-ons; el alta/revocación la hace el
-- backend interno (billing/admin), nunca el propio tenant.
BEGIN;

CREATE TABLE IF NOT EXISTS identity.negocio_addons (
  negocio_id        uuid NOT NULL REFERENCES identity.negocios(id) ON DELETE CASCADE,
  capacidad_codigo  text NOT NULL REFERENCES identity.capacidades(codigo),
  activo            boolean NOT NULL DEFAULT true,
  origen            text NOT NULL DEFAULT 'manual'
                    CHECK (origen IN ('manual', 'pasarela', 'legacy', 'promocion')),
  referencia        text NOT NULL DEFAULT '',
  inicio_en         timestamptz NOT NULL DEFAULT NOW(),
  fin_en            timestamptz,
  creado_en         timestamptz NOT NULL DEFAULT NOW(),
  actualizado_en    timestamptz NOT NULL DEFAULT NOW(),
  PRIMARY KEY (negocio_id, capacidad_codigo)
);
CREATE INDEX IF NOT EXISTS idx_negocio_addons_capacidad
  ON identity.negocio_addons (capacidad_codigo, activo);
CREATE INDEX IF NOT EXISTS idx_negocio_addons_vigencia
  ON identity.negocio_addons (negocio_id, activo, fin_en);

-- Backfill conservador: toda capacidad activa por negocio que no esté activa
-- en su pack se considera un add-on legacy. Así los tenants existentes no
-- pierden capacidades al entrar en vigor la validación de entitlement.
INSERT INTO identity.negocio_addons
  (negocio_id, capacidad_codigo, activo, origen, referencia, inicio_en,
   creado_en, actualizado_en)
SELECT nc.negocio_id,
       nc.capacidad_codigo,
       true,
       'legacy',
       'backfill-entitlement',
       nc.creado_en,
       nc.creado_en,
       nc.actualizado_en
  FROM identity.negocio_capacidades nc
  JOIN identity.negocios n ON n.id = nc.negocio_id
 WHERE nc.activo = true
   AND NOT EXISTS (
     SELECT 1
       FROM identity.pack_capacidades pc
      WHERE pc.pack_codigo = n.pack_codigo
        AND pc.pack_version = n.pack_version
        AND pc.capacidad_codigo = nc.capacidad_codigo
        AND pc.activo = true
   )
ON CONFLICT (negocio_id, capacidad_codigo) DO NOTHING;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'core_engine_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON identity.negocio_addons TO core_engine_app;
  END IF;
END $$;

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
-- Sin policy de escritura para authenticated: el empresario no puede
-- auto-otorgarse add-ons. Billing/admin lo hace con el rol de aplicación o la
-- API interna protegida.
CREATE POLICY negocio_addons_app ON identity.negocio_addons
  FOR ALL TO core_engine_app USING (true) WITH CHECK (true);

COMMIT;
