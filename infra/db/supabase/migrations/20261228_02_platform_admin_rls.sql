-- 20261228_02_platform_admin_rls.sql — separa `platform_admin` del rol legado
-- `admin` en las políticas RLS globales y retira `admin` de los usuarios.
--
-- Decisión (P0-2): `platform_admin` es el rol humano de administración de
-- plataforma; `super_admin` queda para claims de servicio/migración y
-- compatibilidad interna; `admin` se retira de las políticas globales y de los
-- usuarios existentes se migran a `platform_admin`.
--
-- Idempotente: reescribe solo políticas cuyo predicado usa `auth.rol()` y
-- menciona el literal `'admin'`; si ya no queda ninguna, es un no-op.
BEGIN;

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

-- Retirar `admin` de los roles de usuario y migrar administradores existentes.
UPDATE identity.usuarios
   SET rol = 'platform_admin'
 WHERE rol IN ('admin', 'super_admin');

ALTER TABLE identity.usuarios DROP CONSTRAINT IF EXISTS usuarios_rol_check;
ALTER TABLE identity.usuarios
  ADD CONSTRAINT usuarios_rol_check
  CHECK (rol IN (
    'super_admin', 'platform_admin', 'empresario', 'vendedor', 'comprador',
    'logistica', 'coordinador', 'supervisor', 'operativo'
  ));

COMMIT;
