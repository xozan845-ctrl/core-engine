-- ADR-0071: marca de empresa logística independiente.
BEGIN;

ALTER TABLE identity.empresas
  ADD COLUMN IF NOT EXISTS es_empresa_logistica boolean NOT NULL DEFAULT false;

CREATE INDEX IF NOT EXISTS idx_empresas_logistica
  ON identity.empresas (es_empresa_logistica)
  WHERE es_empresa_logistica;

COMMIT;
