-- 20261229_01_dead_letters_dlq.sql — parking durable de mensajes muertos (R-AR-4 / P0-3).
--
-- Cada servicio con consumidores RabbitMQ conserva los mensajes que agotan
-- `REINTENTOS_MAXIMOS` en su propio esquema (`<schema>.dead_letters`) con el
-- payload original en bytes, cabeceras, error e intentos. El poller solo hace
-- ack en la DLQ después de confirmar esta inserción; el replay interno marca
-- la fila como `reprocesado` de forma atómica e idempotente.
--
-- Idempotente: puede aplicarse sobre bases con las tablas ya creadas.
BEGIN;

CREATE TABLE IF NOT EXISTS analytics.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_analytics_dead_letters_pendientes
  ON analytics.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
ALTER TABLE analytics.dead_letters ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS dead_letters_servicio ON analytics.dead_letters;
CREATE POLICY dead_letters_servicio ON analytics.dead_letters
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE analytics.dead_letters TO core_engine_analytics;

CREATE TABLE IF NOT EXISTS commissions.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_commissions_dead_letters_pendientes
  ON commissions.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
ALTER TABLE commissions.dead_letters ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS dead_letters_servicio ON commissions.dead_letters;
CREATE POLICY dead_letters_servicio ON commissions.dead_letters
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE commissions.dead_letters TO core_engine_commissions;

CREATE TABLE IF NOT EXISTS finance.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_finance_dead_letters_pendientes
  ON finance.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
ALTER TABLE finance.dead_letters ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS dead_letters_servicio ON finance.dead_letters;
CREATE POLICY dead_letters_servicio ON finance.dead_letters
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE finance.dead_letters TO core_engine_finance;

CREATE TABLE IF NOT EXISTS inventory.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_inventory_dead_letters_pendientes
  ON inventory.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
ALTER TABLE inventory.dead_letters ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS dead_letters_servicio ON inventory.dead_letters;
CREATE POLICY dead_letters_servicio ON inventory.dead_letters
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE inventory.dead_letters TO core_engine_inventory;

CREATE TABLE IF NOT EXISTS intelligence.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_intelligence_dead_letters_pendientes
  ON intelligence.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
ALTER TABLE intelligence.dead_letters ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS dead_letters_servicio ON intelligence.dead_letters;
CREATE POLICY dead_letters_servicio ON intelligence.dead_letters
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE intelligence.dead_letters TO core_engine_intelligence;

CREATE TABLE IF NOT EXISTS logistics.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_logistics_dead_letters_pendientes
  ON logistics.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
ALTER TABLE logistics.dead_letters ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS dead_letters_servicio ON logistics.dead_letters;
CREATE POLICY dead_letters_servicio ON logistics.dead_letters
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE logistics.dead_letters TO core_engine_logistics;

CREATE TABLE IF NOT EXISTS notifications.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_notifications_dead_letters_pendientes
  ON notifications.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
ALTER TABLE notifications.dead_letters ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS dead_letters_servicio ON notifications.dead_letters;
CREATE POLICY dead_letters_servicio ON notifications.dead_letters
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE notifications.dead_letters TO core_engine_notifications;

CREATE TABLE IF NOT EXISTS orders.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_orders_dead_letters_pendientes
  ON orders.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
ALTER TABLE orders.dead_letters ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS dead_letters_servicio ON orders.dead_letters;
CREATE POLICY dead_letters_servicio ON orders.dead_letters
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE orders.dead_letters TO core_engine_orders;

CREATE TABLE IF NOT EXISTS stores.dead_letters (
  id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  cola             text NOT NULL,
  routing_key      text NOT NULL,
  payload          bytea NOT NULL,
  headers          jsonb NOT NULL DEFAULT '{}'::jsonb,
  error            text NOT NULL,
  intentos         integer NOT NULL CHECK (intentos >= 0),
  estado           text NOT NULL DEFAULT 'pendiente'
                   CHECK (estado IN ('pendiente', 'reprocesado')),
  creado_en        timestamptz NOT NULL DEFAULT NOW(),
  reprocesado_en   timestamptz,
  reprocesado_por  text
);
CREATE INDEX IF NOT EXISTS idx_stores_dead_letters_pendientes
  ON stores.dead_letters (estado, creado_en)
  WHERE estado = 'pendiente';
ALTER TABLE stores.dead_letters ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS dead_letters_servicio ON stores.dead_letters;
CREATE POLICY dead_letters_servicio ON stores.dead_letters
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'platform_admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'));
GRANT SELECT, INSERT, UPDATE, DELETE ON TABLE stores.dead_letters TO core_engine_stores;

COMMIT;
