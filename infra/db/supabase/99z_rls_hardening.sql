-- Endurecimiento posterior a 99_rls.sql (R-SB-2, ADR-0054).
--
-- 1. Elimina las políticas `TO core_engine_app USING (true)` que actuaban como
--    bypass de RLS. El rol de aplicación conserva NOSUPERUSER/NOBYPASSRLS.
-- 2. Habilita RLS en todas las tablas de aplicación que aún no lo tenían.
-- 3. Crea una política de tenant (empresa/negocio) o admin-only si la tabla no
--    tiene columna de tenant.
-- 4. Añade políticas específicas para usuarios, sesiones, timeline de pedidos
--    y asientos contables.
-- 5. Activa FORCE ROW LEVEL SECURITY para que el owner tampoco lo omita.
--
-- Idempotente: se puede aplicar dos veces.
BEGIN;

DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'core_engine_app') THEN
    EXECUTE 'ALTER ROLE core_engine_app NOSUPERUSER NOBYPASSRLS';
  END IF;
END $$;

-- 1. Quitar bypass del rol de aplicación. Outbox/eventos se tratan aparte para
--    que el relay siga funcionando con claims de servicio (super_admin).
DO $$
DECLARE r record;
BEGIN
  FOR r IN
    SELECT p.schemaname, p.tablename, p.policyname
      FROM pg_policies p
     WHERE 'core_engine_app' = ANY (p.roles)
       AND p.qual = 'true'
       AND p.tablename NOT LIKE '%outbox'
       AND p.tablename NOT LIKE '%eventos_procesados'
  LOOP
    EXECUTE format('DROP POLICY IF EXISTS %I ON %I.%I', r.policyname, r.schemaname, r.tablename);
  END LOOP;
END $$;

-- 2. Outbox y eventos procesados: solo administración/servicio con claims.
DO $$
DECLARE r record;
DECLARE r2 record;
BEGIN
  FOR r IN
    SELECT c.table_schema, c.table_name
      FROM information_schema.tables c
     WHERE c.table_schema = ANY (ARRAY[
       'identity','stores','orders','catalog','item','inventory','pricing',
       'commissions','finance','logistics','scheduling','field','notifications',
       'storage','analytics','intelligence'
     ])
       AND c.table_type = 'BASE TABLE'
       AND (c.table_name LIKE '%outbox' OR c.table_name LIKE '%eventos_procesados')
  LOOP
    EXECUTE format('ALTER TABLE %I.%I ENABLE ROW LEVEL SECURITY', r.table_schema, r.table_name);
    -- Quitar el bypass histórico del rol de aplicación.
    FOR r2 IN
      SELECT p.policyname
        FROM pg_policies p
       WHERE p.schemaname = r.table_schema
         AND p.tablename = r.table_name
         AND 'core_engine_app' = ANY (p.roles)
         AND p.qual = 'true'
    LOOP
      EXECUTE format('DROP POLICY IF EXISTS %I ON %I.%I', r2.policyname, r.table_schema, r.table_name);
    END LOOP;
    EXECUTE format('DROP POLICY IF EXISTS rls_hardening_service ON %I.%I', r.table_schema, r.table_name);
    EXECUTE format(
      'CREATE POLICY rls_hardening_service ON %I.%I FOR ALL TO authenticated
         USING (auth.rol() IN (''super_admin'', ''platform_admin''))
         WITH CHECK (auth.rol() IN (''super_admin'', ''platform_admin''))',
      r.table_schema, r.table_name
    );
    -- El outbox se escribe dentro de la transacción del tenant (patrón
    -- transaccional); el relay sigue siendo exclusivo de servicio/admin.
    IF r.table_name LIKE '%outbox' THEN
      EXECUTE format('DROP POLICY IF EXISTS rls_outbox_insert_tenant ON %I.%I', r.table_schema, r.table_name);
      EXECUTE format(
        'CREATE POLICY rls_outbox_insert_tenant ON %I.%I FOR INSERT TO authenticated
           WITH CHECK (estado = ''pendiente'')',
        r.table_schema, r.table_name
      );
    END IF;
  END LOOP;
END $$;

-- 3. RLS y política base para el resto de tablas de aplicación.
DO $$
DECLARE
  r record;
  tiene_empresa boolean;
  tiene_tenant boolean;
  tiene_negocio boolean;
BEGIN
  FOR r IN
    SELECT c.table_schema, c.table_name
      FROM information_schema.tables c
     WHERE c.table_schema = ANY (ARRAY[
       'identity','stores','orders','catalog','item','inventory','pricing',
       'commissions','finance','logistics','scheduling','field','notifications',
       'storage','analytics','intelligence'
     ])
       AND c.table_type = 'BASE TABLE'
  LOOP
    EXECUTE format('ALTER TABLE %I.%I ENABLE ROW LEVEL SECURITY', r.table_schema, r.table_name);

    SELECT EXISTS (
             SELECT 1 FROM information_schema.columns col
              WHERE col.table_schema = r.table_schema
                AND col.table_name = r.table_name
                AND col.column_name = 'empresa_id'
           ),
           EXISTS (
             SELECT 1 FROM information_schema.columns col
              WHERE col.table_schema = r.table_schema
                AND col.table_name = r.table_name
                AND col.column_name = 'tenant_id'
           ),
           EXISTS (
             SELECT 1 FROM information_schema.columns col
              WHERE col.table_schema = r.table_schema
                AND col.table_name = r.table_name
                AND col.column_name = 'negocio_id'
           )
      INTO tiene_empresa, tiene_tenant, tiene_negocio;

    EXECUTE format('DROP POLICY IF EXISTS rls_hardening_tenant ON %I.%I', r.table_schema, r.table_name);
    EXECUTE format('DROP POLICY IF EXISTS rls_hardening_admin ON %I.%I', r.table_schema, r.table_name);

    IF tiene_empresa THEN
      EXECUTE format($f$
        CREATE POLICY rls_hardening_tenant ON %I.%I FOR ALL TO authenticated
        USING (auth.rol() IN ('super_admin', 'platform_admin')
               OR empresa_id::text = (auth.jwt() ->> 'tenant_id'))
        WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin')
               OR empresa_id::text = (auth.jwt() ->> 'tenant_id'))
      $f$, r.table_schema, r.table_name);
    ELSIF tiene_tenant THEN
      EXECUTE format($f$
        CREATE POLICY rls_hardening_tenant ON %I.%I FOR ALL TO authenticated
        USING (auth.rol() IN ('super_admin', 'platform_admin')
               OR tenant_id::text = (auth.jwt() ->> 'tenant_id'))
        WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin')
               OR tenant_id::text = (auth.jwt() ->> 'tenant_id'))
      $f$, r.table_schema, r.table_name);
    ELSIF tiene_negocio THEN
      EXECUTE format($f$
        CREATE POLICY rls_hardening_tenant ON %I.%I FOR ALL TO authenticated
        USING (auth.rol() IN ('super_admin', 'platform_admin')
               OR negocio_id::text = (auth.jwt() ->> 'negocio_id'))
        WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin')
               OR negocio_id::text = (auth.jwt() ->> 'negocio_id'))
      $f$, r.table_schema, r.table_name);
    ELSE
      EXECUTE format($f$
        CREATE POLICY rls_hardening_admin ON %I.%I FOR ALL TO authenticated
        USING (auth.rol() IN ('super_admin', 'platform_admin'))
        WITH CHECK (auth.rol() IN ('super_admin', 'platform_admin'))
      $f$, r.table_schema, r.table_name);
    END IF;
  END LOOP;
END $$;

-- 4. Políticas específicas para las tablas sensibles del cierre.
DO $$
BEGIN
  -- Ofertas: el catálogo público solo expone ofertas activas.
  EXECUTE 'DROP POLICY IF EXISTS ofertas_lectura ON stores.ofertas';
  EXECUTE $f$
    CREATE POLICY ofertas_lectura ON stores.ofertas FOR SELECT TO anon, authenticated
    USING (estado = 'activa')
  $f$;

  -- Series fiscales: cada tenant ve solo sus series.
  EXECUTE 'DROP POLICY IF EXISTS series_comprobantes_tenant ON finance.series_comprobantes';
  EXECUTE $f$
    CREATE POLICY series_comprobantes_tenant ON finance.series_comprobantes
    FOR SELECT TO authenticated
    USING (auth.rol() IN ('super_admin', 'platform_admin')
           OR empresa_id::text = (auth.jwt() ->> 'tenant_id'))
  $f$;

  -- Usuarios: el propio usuario, su tenant o admin.
  EXECUTE 'ALTER TABLE identity.usuarios ENABLE ROW LEVEL SECURITY';
  EXECUTE 'DROP POLICY IF EXISTS usuarios_self ON identity.usuarios';
  EXECUTE $f$
    CREATE POLICY usuarios_self ON identity.usuarios FOR SELECT TO authenticated
    USING (id = auth.uid())
  $f$;

  -- Sesiones: solo el propio usuario o admin/servicio.
  EXECUTE 'ALTER TABLE identity.sesiones ENABLE ROW LEVEL SECURITY';
  EXECUTE 'DROP POLICY IF EXISTS sesiones_self ON identity.sesiones';
  EXECUTE $f$
    CREATE POLICY sesiones_self ON identity.sesiones FOR SELECT TO authenticated
    USING (usuario_id = auth.uid()
           OR auth.rol() IN ('super_admin', 'platform_admin'))
  $f$;
  EXECUTE 'DROP POLICY IF EXISTS sesiones_update_self ON identity.sesiones';
  EXECUTE $f$
    CREATE POLICY sesiones_update_self ON identity.sesiones FOR UPDATE TO authenticated
    USING (usuario_id = auth.uid()
           OR auth.rol() IN ('super_admin', 'platform_admin'))
    WITH CHECK (usuario_id = auth.uid()
                OR auth.rol() IN ('super_admin', 'platform_admin'))
  $f$;

  -- Timeline: visible si el pedido pertenece al tenant.
  EXECUTE 'ALTER TABLE orders.orden_timeline ENABLE ROW LEVEL SECURITY';
  EXECUTE 'DROP POLICY IF EXISTS orden_timeline_tenant ON orders.orden_timeline';
  EXECUTE $f$
    CREATE POLICY orden_timeline_tenant ON orders.orden_timeline FOR SELECT TO authenticated
    USING (auth.rol() IN ('super_admin', 'platform_admin')
           OR EXISTS (
                SELECT 1 FROM orders.orden_vista o
                  JOIN stores.tiendas t ON t.id = o.tienda_id
                 WHERE o.id = order_id
                   AND t.empresa_id::text = (auth.jwt() ->> 'tenant_id')
              ))
  $f$;

  -- Asientos: visibles si su referencia es un pedido del tenant.
  EXECUTE 'ALTER TABLE finance.asientos ENABLE ROW LEVEL SECURITY';
  EXECUTE 'DROP POLICY IF EXISTS asientos_tenant ON finance.asientos';
  EXECUTE $f$
    CREATE POLICY asientos_tenant ON finance.asientos FOR SELECT TO authenticated
    USING (auth.rol() IN ('super_admin', 'platform_admin')
           OR EXISTS (
                SELECT 1 FROM orders.orden_vista o
                  JOIN stores.tiendas t ON t.id = o.tienda_id
                 WHERE o.id::text = referencia_id
                   AND t.empresa_id::text = (auth.jwt() ->> 'tenant_id')
              ))
  $f$;
  EXECUTE 'ALTER TABLE finance.asiento_detalles ENABLE ROW LEVEL SECURITY';
  EXECUTE 'DROP POLICY IF EXISTS asiento_detalles_tenant ON finance.asiento_detalles';
  EXECUTE $f$
    CREATE POLICY asiento_detalles_tenant ON finance.asiento_detalles FOR SELECT TO authenticated
    USING (auth.rol() IN ('super_admin', 'platform_admin')
           OR EXISTS (
                SELECT 1 FROM finance.asientos a
                  JOIN orders.orden_vista o ON o.id::text = a.referencia_id
                  JOIN stores.tiendas t ON t.id = o.tienda_id
                 WHERE a.id = asiento_id
                   AND t.empresa_id::text = (auth.jwt() ->> 'tenant_id')
              ))
  $f$;

  -- Superficies públicas: solo filas explícitamente públicas.
  EXECUTE 'DROP POLICY IF EXISTS objetos_publicos_lectura ON storage.objetos';
  EXECUTE $f$
    CREATE POLICY objetos_publicos_lectura ON storage.objetos
    FOR SELECT TO anon, authenticated
    USING (estado = 'activo' AND publico = true)
  $f$;

  EXECUTE 'DROP POLICY IF EXISTS configuracion_plataforma_lectura ON identity.configuracion_plataforma';
  EXECUTE $f$
    CREATE POLICY configuracion_plataforma_lectura ON identity.configuracion_plataforma
    FOR SELECT TO anon, authenticated
    USING (id = 1)
  $f$;

  EXECUTE 'DROP POLICY IF EXISTS resenas_publicas ON stores.resenas';
  EXECUTE $f$
    CREATE POLICY resenas_publicas ON stores.resenas
    FOR SELECT TO anon, authenticated
    USING (estado = 'publicada')
  $f$;
END $$;

-- 5. FORCE RLS: ni el owner omite las políticas.
DO $$
DECLARE r record;
BEGIN
  FOR r IN
    SELECT schemaname, tablename
      FROM pg_tables
     WHERE schemaname = ANY (ARRAY[
       'identity','stores','orders','catalog','item','inventory','pricing',
       'commissions','finance','logistics','scheduling','field','notifications',
       'storage','analytics','intelligence'
     ])
       AND rowsecurity
  LOOP
    EXECUTE format('ALTER TABLE %I.%I FORCE ROW LEVEL SECURITY', r.schemaname, r.tablename);
  END LOOP;
END $$;

-- 6. Normalizar `admin` legado a `platform_admin` en políticas existentes
--    (idempotente; las políticas nuevas deben nacer con `platform_admin`).
DO $$
DECLARE
  r record;
  roles_sql text;
  qual_nuevo text;
  check_nuevo text;
  cmd_sql text;
  perm_sql text;
BEGIN
  FOR r IN
    SELECT p.schemaname,
           p.tablename,
           p.policyname,
           p.permissive,
           p.roles,
           p.cmd,
           p.qual,
           p.with_check
      FROM pg_policies p
     WHERE p.schemaname = ANY (ARRAY[
             'identity','stores','orders','catalog','item','inventory','pricing',
             'commissions','finance','logistics','scheduling','field','notifications',
             'storage','analytics','intelligence'
           ])
       AND (
             (p.qual IS NOT NULL
               AND p.qual LIKE '%auth.rol()%'
               AND p.qual LIKE '%''admin''%')
          OR (p.with_check IS NOT NULL
               AND p.with_check LIKE '%auth.rol()%'
               AND p.with_check LIKE '%''admin''%')
           )
  LOOP
    SELECT string_agg(
             CASE WHEN rol = 'public' THEN 'PUBLIC' ELSE quote_ident(rol) END,
             ', '
           )
      INTO roles_sql
      FROM unnest(r.roles) AS rol;

    qual_nuevo := CASE
      WHEN r.qual IS NULL THEN NULL
      ELSE replace(r.qual, '''admin''', '''platform_admin''')
    END;
    check_nuevo := CASE
      WHEN r.with_check IS NULL THEN NULL
      ELSE replace(r.with_check, '''admin''', '''platform_admin''')
    END;
    cmd_sql := CASE
      WHEN r.cmd = 'ALL' THEN 'ALL'
      ELSE r.cmd
    END;
    perm_sql := CASE
      WHEN r.permissive = 'RESTRICTIVE' THEN ' AS RESTRICTIVE'
      ELSE ''
    END;

    EXECUTE format(
      'DROP POLICY IF EXISTS %I ON %I.%I',
      r.policyname, r.schemaname, r.tablename
    );
    EXECUTE format(
      'CREATE POLICY %I ON %I.%I%s FOR %s TO %s%s%s',
      r.policyname,
      r.schemaname,
      r.tablename,
      perm_sql,
      cmd_sql,
      roles_sql,
      CASE WHEN qual_nuevo IS NULL THEN '' ELSE ' USING (' || qual_nuevo || ')' END,
      CASE WHEN check_nuevo IS NULL THEN '' ELSE ' WITH CHECK (' || check_nuevo || ')' END
    );
  END LOOP;
END $$;

COMMIT;
