-- 20261231_01_api_key_scopes_auditoria.sql — scopes de API keys (ADR-0083).
--
-- Las API keys existentes conservan su acceso previo recibiendo todos los
-- scopes conocidos; el rol de la key sigue limitando en el gateway. Las keys
-- nuevas pueden declarar una lista explicita y minima. La auditoria de
-- creacion/rotacion/revocacion/uso vive en identity.auditoria (sin cambios de
-- esquema). Idempotente (R-DB-6).
BEGIN;

ALTER TABLE identity.api_keys
  ADD COLUMN IF NOT EXISTS scopes text[] NOT NULL
  DEFAULT ARRAY[
    'catalogo:leer', 'catalogo:escribir',
    'inventario:leer', 'inventario:escribir',
    'pedidos:leer', 'pedidos:escribir',
    'tiendas:leer', 'tiendas:escribir',
    'finanzas:leer', 'finanzas:escribir',
    'logistica:leer', 'logistica:escribir',
    'campo:leer', 'campo:escribir',
    'personal:leer', 'personal:escribir',
    'empresa:leer', 'empresa:escribir',
    'analitica:leer', 'analitica:escribir',
    'inteligencia:leer', 'inteligencia:escribir',
    'notificaciones:leer', 'notificaciones:escribir',
    'storage:leer', 'storage:escribir',
    'api_keys:administrar', 'cuenta:administrar'
  ]::text[];

UPDATE identity.api_keys
   SET scopes = ARRAY[
     'catalogo:leer', 'catalogo:escribir',
     'inventario:leer', 'inventario:escribir',
     'pedidos:leer', 'pedidos:escribir',
     'tiendas:leer', 'tiendas:escribir',
     'finanzas:leer', 'finanzas:escribir',
     'logistica:leer', 'logistica:escribir',
     'campo:leer', 'campo:escribir',
     'personal:leer', 'personal:escribir',
     'empresa:leer', 'empresa:escribir',
     'analitica:leer', 'analitica:escribir',
     'inteligencia:leer', 'inteligencia:escribir',
     'notificaciones:leer', 'notificaciones:escribir',
     'storage:leer', 'storage:escribir',
     'api_keys:administrar', 'cuenta:administrar'
   ]::text[]
 WHERE cardinality(scopes) = 0;

DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1
      FROM pg_constraint
     WHERE conname = 'api_keys_scopes_validos'
       AND conrelid = 'identity.api_keys'::regclass
  ) THEN
    ALTER TABLE identity.api_keys
      ADD CONSTRAINT api_keys_scopes_validos CHECK (
        cardinality(scopes) >= 1
        AND scopes <@ ARRAY[
          'catalogo:leer', 'catalogo:escribir',
          'inventario:leer', 'inventario:escribir',
          'pedidos:leer', 'pedidos:escribir',
          'tiendas:leer', 'tiendas:escribir',
          'finanzas:leer', 'finanzas:escribir',
          'logistica:leer', 'logistica:escribir',
          'campo:leer', 'campo:escribir',
          'personal:leer', 'personal:escribir',
          'empresa:leer', 'empresa:escribir',
          'analitica:leer', 'analitica:escribir',
          'inteligencia:leer', 'inteligencia:escribir',
          'notificaciones:leer', 'notificaciones:escribir',
          'storage:leer', 'storage:escribir',
          'api_keys:administrar', 'cuenta:administrar'
        ]::text[]
      );
  END IF;
END $$;

COMMIT;
