-- Idempotencia HTTP para los servicios críticos (ADR-0033, R-DI-4).
--
-- Misma tabla y columnas que `orders.idempotencia_http`, en el esquema de
-- cada servicio para que el middleware compartido persista localmente sin
-- mezclar tenants ni depender de otro servicio.

BEGIN;

CREATE TABLE IF NOT EXISTS finance.idempotencia_http (
  actor_id      text NOT NULL,
  clave         text NOT NULL,
  metodo        text NOT NULL,
  ruta          text NOT NULL,
  request_hash  text NOT NULL,
  estado        text NOT NULL DEFAULT 'en_proceso'
                CHECK (estado IN ('en_proceso', 'completada')),
  status        integer,
  content_type  text,
  respuesta     bytea,
  creado_en     timestamptz NOT NULL DEFAULT NOW(),
  completado_en timestamptz,
  PRIMARY KEY (actor_id, clave)
);
CREATE INDEX IF NOT EXISTS idx_idempotencia_http_completado
  ON finance.idempotencia_http (completado_en)
  WHERE estado = 'completada';
CREATE INDEX IF NOT EXISTS idx_idempotencia_http_creado
  ON finance.idempotencia_http (creado_en)
  WHERE estado = 'en_proceso';

CREATE TABLE IF NOT EXISTS commissions.idempotencia_http (
  actor_id      text NOT NULL,
  clave         text NOT NULL,
  metodo        text NOT NULL,
  ruta          text NOT NULL,
  request_hash  text NOT NULL,
  estado        text NOT NULL DEFAULT 'en_proceso'
                CHECK (estado IN ('en_proceso', 'completada')),
  status        integer,
  content_type  text,
  respuesta     bytea,
  creado_en     timestamptz NOT NULL DEFAULT NOW(),
  completado_en timestamptz,
  PRIMARY KEY (actor_id, clave)
);
CREATE INDEX IF NOT EXISTS idx_idempotencia_http_completado
  ON commissions.idempotencia_http (completado_en)
  WHERE estado = 'completada';
CREATE INDEX IF NOT EXISTS idx_idempotencia_http_creado
  ON commissions.idempotencia_http (creado_en)
  WHERE estado = 'en_proceso';

CREATE TABLE IF NOT EXISTS inventory.idempotencia_http (
  actor_id      text NOT NULL,
  clave         text NOT NULL,
  metodo        text NOT NULL,
  ruta          text NOT NULL,
  request_hash  text NOT NULL,
  estado        text NOT NULL DEFAULT 'en_proceso'
                CHECK (estado IN ('en_proceso', 'completada')),
  status        integer,
  content_type  text,
  respuesta     bytea,
  creado_en     timestamptz NOT NULL DEFAULT NOW(),
  completado_en timestamptz,
  PRIMARY KEY (actor_id, clave)
);
CREATE INDEX IF NOT EXISTS idx_idempotencia_http_completado
  ON inventory.idempotencia_http (completado_en)
  WHERE estado = 'completada';
CREATE INDEX IF NOT EXISTS idx_idempotencia_http_creado
  ON inventory.idempotencia_http (creado_en)
  WHERE estado = 'en_proceso';

CREATE TABLE IF NOT EXISTS identity.idempotencia_http (
  actor_id      text NOT NULL,
  clave         text NOT NULL,
  metodo        text NOT NULL,
  ruta          text NOT NULL,
  request_hash  text NOT NULL,
  estado        text NOT NULL DEFAULT 'en_proceso'
                CHECK (estado IN ('en_proceso', 'completada')),
  status        integer,
  content_type  text,
  respuesta     bytea,
  creado_en     timestamptz NOT NULL DEFAULT NOW(),
  completado_en timestamptz,
  PRIMARY KEY (actor_id, clave)
);
CREATE INDEX IF NOT EXISTS idx_idempotencia_http_completado
  ON identity.idempotencia_http (completado_en)
  WHERE estado = 'completada';
CREATE INDEX IF NOT EXISTS idx_idempotencia_http_creado
  ON identity.idempotencia_http (creado_en)
  WHERE estado = 'en_proceso';

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'core_engine_app') THEN
    GRANT SELECT, INSERT, UPDATE, DELETE ON finance.idempotencia_http TO core_engine_app;
    GRANT SELECT, INSERT, UPDATE, DELETE ON commissions.idempotencia_http TO core_engine_app;
    GRANT SELECT, INSERT, UPDATE, DELETE ON inventory.idempotencia_http TO core_engine_app;
    GRANT SELECT, INSERT, UPDATE, DELETE ON identity.idempotencia_http TO core_engine_app;
  END IF;
END $$;

COMMIT;
