-- ADR-0068: zonas de cobertura logisticas por empresa/negocio.
BEGIN;

CREATE TABLE IF NOT EXISTS logistics.zonas (
  id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  empresa_id      uuid NOT NULL,
  negocio_id      uuid,
  nombre          text NOT NULL CHECK (char_length(trim(nombre)) BETWEEN 2 AND 120),
  codigo          text NOT NULL CHECK (codigo ~ '^[a-z0-9][a-z0-9_-]{1,31}$'),
  color           text,
  activo          boolean NOT NULL DEFAULT true,
  eliminado_en    timestamptz,
  creado_en       timestamptz NOT NULL DEFAULT NOW(),
  actualizado_en  timestamptz NOT NULL DEFAULT NOW()
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_zonas_empresa_codigo
  ON logistics.zonas (empresa_id, lower(codigo))
  WHERE eliminado_en IS NULL;

CREATE INDEX IF NOT EXISTS idx_zonas_empresa
  ON logistics.zonas (empresa_id, negocio_id, creado_en DESC)
  WHERE eliminado_en IS NULL;

COMMIT;
