-- ADR-0066: historial auditable del ciclo de vida de los envíos.
-- Cada transición de estado guarda estado anterior/nuevo, motivo y actor.
BEGIN;

CREATE TABLE IF NOT EXISTS logistics.envio_eventos (
  id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  envio_id          uuid NOT NULL REFERENCES logistics.envios(id) ON DELETE CASCADE,
  estado_anterior   text NOT NULL CHECK (estado_anterior IN (
                      'en_preparacion', 'enviada', 'entregada', 'cancelada')),
  estado_nuevo      text NOT NULL CHECK (estado_nuevo IN (
                      'enviada', 'entregada', 'cancelada')),
  motivo            text,
  actor_usuario_id  uuid,
  creado_en         timestamptz NOT NULL DEFAULT NOW()
);

CREATE INDEX IF NOT EXISTS idx_envio_eventos_envio
  ON logistics.envio_eventos (envio_id, creado_en);

COMMIT;
