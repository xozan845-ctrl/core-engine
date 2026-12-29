-- ADR-0070: vínculo de paradas de campo con envíos logísticos y evidencia POD.
BEGIN;

ALTER TABLE field.paradas
  ADD COLUMN IF NOT EXISTS envio_id uuid,
  ADD COLUMN IF NOT EXISTS pod_receptor text,
  ADD COLUMN IF NOT EXISTS pod_foto_objeto_id uuid,
  ADD COLUMN IF NOT EXISTS pod_firma_objeto_id uuid,
  ADD COLUMN IF NOT EXISTS pod_notas text;

CREATE INDEX IF NOT EXISTS idx_field_paradas_envio
  ON field.paradas (tenant_id, envio_id)
  WHERE deleted_at IS NULL AND envio_id IS NOT NULL;

COMMIT;
