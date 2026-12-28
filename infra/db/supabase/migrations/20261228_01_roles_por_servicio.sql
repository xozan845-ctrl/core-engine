-- 20261228_01_roles_por_servicio.sql — un rol PostgreSQL por microservicio.
--
-- R-DB-2/R-DB-6/R-CD-7: cada servicio se conecta con su propio rol
-- (NOSUPERUSER/NOBYPASSRLS, miembro de `authenticated` para que las políticas
-- RLS sigan aplicando). Solo recibe DML completo en su propio esquema; los
-- accesos cruzados son mínimos y de solo lectura salvo las funciones
-- transitorias de ADR-0051 y las columnas que éstas actualizan.
--
-- Las contraseñas no se guardan aquí: `infra/db/apply.sh` crea/actualiza el
-- LOGIN y la contraseña de cada rol desde `DATABASE_URL_<DESTINO>`.
BEGIN;

DO $$
DECLARE
  rol text;
BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
    CREATE ROLE authenticated NOLOGIN;
  END IF;

  FOREACH rol IN ARRAY ARRAY[
    'core_engine_analytics',
    'core_engine_commissions',
    'core_engine_field',
    'core_engine_finance',
    'core_engine_identity',
    'core_engine_intelligence',
    'core_engine_inventory',
    'core_engine_item',
    'core_engine_logistics',
    'core_engine_notifications',
    'core_engine_orders',
    'core_engine_pricing',
    'core_engine_storage',
    'core_engine_stores'
  ]
  LOOP
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = rol) THEN
      EXECUTE format('CREATE ROLE %I NOLOGIN', rol);
    END IF;
    EXECUTE format(
      'ALTER ROLE %I NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS INHERIT',
      rol
    );
    EXECUTE format('GRANT authenticated TO %I', rol);
    EXECUTE format('GRANT CONNECT ON DATABASE %I TO %I', current_database(), rol);
  END LOOP;
END $$;

-- Permisos completos únicamente en el esquema propio del servicio.
DO $$
DECLARE
  par record;
BEGIN
  FOR par IN
    SELECT *
      FROM (VALUES
        ('core_engine_analytics', 'analytics'),
        ('core_engine_commissions', 'commissions'),
        ('core_engine_field', 'field'),
        ('core_engine_finance', 'finance'),
        ('core_engine_identity', 'identity'),
        ('core_engine_intelligence', 'intelligence'),
        ('core_engine_inventory', 'inventory'),
        ('core_engine_item', 'item'),
        ('core_engine_logistics', 'logistics'),
        ('core_engine_notifications', 'notifications'),
        ('core_engine_orders', 'orders'),
        ('core_engine_pricing', 'pricing'),
        ('core_engine_storage', 'storage'),
        ('core_engine_stores', 'stores')
      ) AS t(rol, esquema)
  LOOP
    EXECUTE format('GRANT USAGE ON SCHEMA %I TO %I', par.esquema, par.rol);
    EXECUTE format(
      'GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA %I TO %I',
      par.esquema,
      par.rol
    );
    EXECUTE format(
      'GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA %I TO %I',
      par.esquema,
      par.rol
    );
    EXECUTE format(
      'GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA %I TO %I',
      par.esquema,
      par.rol
    );
    EXECUTE format(
      'ALTER DEFAULT PRIVILEGES IN SCHEMA %I GRANT SELECT, INSERT, UPDATE, DELETE ON TABLES TO %I',
      par.esquema,
      par.rol
    );
    EXECUTE format(
      'ALTER DEFAULT PRIVILEGES IN SCHEMA %I GRANT USAGE, SELECT ON SEQUENCES TO %I',
      par.esquema,
      par.rol
    );
    EXECUTE format(
      'ALTER DEFAULT PRIVILEGES IN SCHEMA %I GRANT EXECUTE ON FUNCTIONS TO %I',
      par.esquema,
      par.rol
    );
    EXECUTE format('GRANT USAGE ON SCHEMA public TO %I', par.rol);
    EXECUTE format('GRANT USAGE ON SCHEMA auth TO %I', par.rol);
    EXECUTE format('GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA auth TO %I', par.rol);
  END LOOP;
END $$;

-- Las tablas append-only conservan la restricción de UPDATE/DELETE.
REVOKE UPDATE, DELETE ON TABLE orders.eventos FROM core_engine_orders;
REVOKE UPDATE, DELETE ON TABLE finance.asientos, finance.asiento_detalles
  FROM core_engine_finance;

-- Accesos cruzados de solo lectura (el mínimo que cada consulta necesita y
-- que exigen las políticas RLS cuyas subconsultas referencian otras tablas).
GRANT USAGE ON SCHEMA identity
  TO core_engine_analytics, core_engine_commissions, core_engine_finance,
     core_engine_inventory, core_engine_item, core_engine_orders, core_engine_stores;
GRANT SELECT ON TABLE identity.empresas
  TO core_engine_analytics, core_engine_finance;
GRANT SELECT ON TABLE identity.negocios
  TO core_engine_analytics, core_engine_commissions, core_engine_finance,
     core_engine_inventory, core_engine_item, core_engine_orders, core_engine_stores;
GRANT SELECT ON TABLE identity.partes
  TO core_engine_finance, core_engine_orders;
GRANT SELECT ON TABLE identity.asignaciones_personal
  TO core_engine_stores;

GRANT USAGE ON SCHEMA orders
  TO core_engine_commissions, core_engine_finance, core_engine_inventory;
GRANT SELECT ON TABLE orders.orden_vista
  TO core_engine_commissions, core_engine_finance, core_engine_inventory;

GRANT USAGE ON SCHEMA item TO core_engine_inventory, core_engine_pricing;
GRANT SELECT ON TABLE item.items TO core_engine_inventory, core_engine_pricing;
GRANT SELECT ON TABLE item.item_componentes, item.item_series TO core_engine_inventory;

GRANT USAGE ON SCHEMA inventory TO core_engine_identity, core_engine_item;
GRANT SELECT ON TABLE inventory.ubicaciones TO core_engine_item;

GRANT USAGE ON SCHEMA finance, stores TO core_engine_identity;
GRANT SELECT ON TABLE finance.jurisdicciones TO core_engine_identity;
GRANT USAGE ON SCHEMA stores TO core_engine_finance, core_engine_orders;
GRANT SELECT ON TABLE stores.tiendas
  TO core_engine_finance, core_engine_identity, core_engine_orders;

-- API transitoria ADR-0051: funciones con ejecución restringida a su llamador
-- y permisos mínimos sobre las tablas que actualizan/insertan.
REVOKE ALL ON FUNCTION item.marcar_series_vendidas(uuid, uuid[], integer) FROM PUBLIC;
REVOKE ALL ON FUNCTION item.liberar_series(uuid, uuid[], uuid) FROM PUBLIC;
REVOKE ALL ON FUNCTION item.devolver_series(uuid, uuid[], uuid) FROM PUBLIC;
REVOKE ALL ON FUNCTION item.marcar_tipo_precio(uuid, uuid, text) FROM PUBLIC;
REVOKE ALL ON FUNCTION inventory.crear_ubicacion_predeterminada(uuid, uuid) FROM PUBLIC;
REVOKE ALL ON FUNCTION finance.actualizar_region_fiscal(uuid, text) FROM PUBLIC;

GRANT UPDATE ON TABLE item.item_series TO core_engine_inventory;
-- `SELECT ... FOR UPDATE` sobre item.items exige privilegio UPDATE; se limita
-- a una columna inocua para que inventory bloquee la fila sin poder editar el
-- ítem (el DML real de item sigue siendo solo de item-service).
GRANT UPDATE (actualizado_en) ON TABLE item.items TO core_engine_inventory;
GRANT EXECUTE ON FUNCTION item.marcar_series_vendidas(uuid, uuid[], integer)
  TO core_engine_inventory;
GRANT EXECUTE ON FUNCTION item.liberar_series(uuid, uuid[], uuid)
  TO core_engine_inventory;
GRANT EXECUTE ON FUNCTION item.devolver_series(uuid, uuid[], uuid)
  TO core_engine_inventory;

GRANT UPDATE ON TABLE item.items TO core_engine_pricing;
GRANT EXECUTE ON FUNCTION item.marcar_tipo_precio(uuid, uuid, text)
  TO core_engine_pricing;

GRANT INSERT ON TABLE inventory.ubicaciones TO core_engine_identity;
GRANT EXECUTE ON FUNCTION inventory.crear_ubicacion_predeterminada(uuid, uuid)
  TO core_engine_identity;

GRANT SELECT, UPDATE ON TABLE finance.configuracion_fiscal TO core_engine_identity;
GRANT EXECUTE ON FUNCTION finance.actualizar_region_fiscal(uuid, text)
  TO core_engine_identity;

-- El rol legado de tests RLS conserva la ejecución explícita que ya tenía.
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'core_engine_app') THEN
    GRANT EXECUTE ON FUNCTION item.marcar_series_vendidas(uuid, uuid[], integer)
      TO core_engine_app;
    GRANT EXECUTE ON FUNCTION item.liberar_series(uuid, uuid[], uuid)
      TO core_engine_app;
    GRANT EXECUTE ON FUNCTION item.devolver_series(uuid, uuid[], uuid)
      TO core_engine_app;
    GRANT EXECUTE ON FUNCTION item.marcar_tipo_precio(uuid, uuid, text)
      TO core_engine_app;
    GRANT EXECUTE ON FUNCTION inventory.crear_ubicacion_predeterminada(uuid, uuid)
      TO core_engine_app;
    GRANT EXECUTE ON FUNCTION finance.actualizar_region_fiscal(uuid, text)
      TO core_engine_app;
  END IF;
END $$;

-- Las vistas materializadas las refresca market-intelligence con su propio rol;
-- `REFRESH MATERIALIZED VIEW CONCURRENTLY` exige ser el dueño.
DO $$
DECLARE
  vista record;
  indice record;
BEGIN
  FOR vista IN
    SELECT c.relname
      FROM pg_class c
      JOIN pg_namespace n ON n.oid = c.relnamespace
     WHERE n.nspname = 'intelligence'
       AND c.relkind = 'm'
       AND c.relname IN ('mv_resumen_ejecutivo', 'mv_tendencias')
  LOOP
    EXECUTE format('ALTER MATERIALIZED VIEW intelligence.%I OWNER TO core_engine_intelligence', vista.relname);
    FOR indice IN
      SELECT ci.relname
        FROM pg_index i
        JOIN pg_class ci ON ci.oid = i.indexrelid
        JOIN pg_class ct ON ct.oid = i.indrelid
        JOIN pg_namespace n ON n.oid = ct.relnamespace
       WHERE n.nspname = 'intelligence'
         AND ct.relname = vista.relname
    LOOP
      EXECUTE format('ALTER INDEX intelligence.%I OWNER TO core_engine_intelligence', indice.relname);
    END LOOP;
  END LOOP;
END $$;

COMMIT;
