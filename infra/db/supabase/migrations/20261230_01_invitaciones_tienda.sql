-- 20261230_01_invitaciones_tienda.sql — enlace compartible para crear tienda.
--
-- El empresario (o un rol con `personal.gestionar`) genera un enlace por
-- empresa/negocio. Cualquier persona con el enlace puede crear su cuenta y una
-- tienda asociada a ese negocio sin que el empresario la cree antes. El token
-- no se persiste en claro: es `id.firma` con HMAC-SHA256 del secreto de
-- identidad y la fila conserva estado/expiración para poder revocarlo.
--
-- Idempotente (R-DB-6, R-SB-2).
BEGIN;

CREATE TABLE IF NOT EXISTS identity.invitaciones_tienda (
  id                      uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  empresa_id              uuid NOT NULL REFERENCES identity.empresas(id) ON DELETE CASCADE,
  negocio_id              uuid NOT NULL REFERENCES identity.negocios(id) ON DELETE CASCADE,
  creada_por_usuario_id   uuid NOT NULL REFERENCES identity.usuarios(id),
  estado                  text NOT NULL DEFAULT 'activa'
                          CHECK (estado IN ('activa', 'revocada', 'expirada')),
  expira_en               timestamptz NOT NULL,
  usos                    integer NOT NULL DEFAULT 0 CHECK (usos >= 0),
  revocada_en             timestamptz,
  creada_en               timestamptz NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_invitaciones_tienda_negocio
  ON identity.invitaciones_tienda (empresa_id, negocio_id, estado, creada_en DESC);
CREATE INDEX IF NOT EXISTS idx_invitaciones_tienda_expira
  ON identity.invitaciones_tienda (estado, expira_en);

ALTER TABLE identity.invitaciones_tienda ENABLE ROW LEVEL SECURITY;

DROP POLICY IF EXISTS invitaciones_tienda_admin ON identity.invitaciones_tienda;
DROP POLICY IF EXISTS invitaciones_tienda_tenant ON identity.invitaciones_tienda;
CREATE POLICY invitaciones_tienda_admin ON identity.invitaciones_tienda FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
-- La autorización fina por personal/negocio vive en identity-service; RLS
-- aísla por tenant y permite a los roles delegados con personal.gestionar.
CREATE POLICY invitaciones_tienda_tenant ON identity.invitaciones_tienda FOR ALL TO authenticated
  USING (empresa_id::text = (auth.jwt() ->> 'tenant_id'))
  WITH CHECK (empresa_id::text = (auth.jwt() ->> 'tenant_id'));

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'core_engine_identity') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON identity.invitaciones_tienda TO core_engine_identity;
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'core_engine_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON identity.invitaciones_tienda TO core_engine_app;
  END IF;
END $$;

COMMIT;
