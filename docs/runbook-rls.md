# Runbook — RLS obligatorio en stage/producción

Desde ADR-0054, `apply.sh` aplica **siempre** `99_rls.sql` y
`99z_rls_hardening.sql`; desde ADR-0064 el endurecimiento se reaplica **también
después** de las migraciones incrementales (actualizando su checksum en el
ledger sin drift). Ya no existe `APPLY_RLS=false`. Desde ADR-0062 cada
microservicio se conecta con su propio rol `core_engine_<dominio>`
(`NOSUPERUSER NOBYPASSRLS`, miembro de `authenticated`), con DML solo en su
esquema y lecturas cruzadas mínimas. Desde ADR-0064 la conexión arranca con
claims `anon` y `Db::transaccion()` es fail-closed: los jobs usan
`transaccion_servicio()` y las rutas públicas `transaccion_publica()`. El rol
global humano es `platform_admin`; `admin` quedó retirado de las políticas y
`super_admin` está reservado a claims de servicio/migración.

## 1. Prerrequisitos

1. Las 14 variables `DATABASE_URL_<DESTINO>` definidas en el `.env` del entorno
   (`ANALYTICS`, `COMMISSIONS`, `FIELD`, `FINANCE`, `IDENTITY`, `INTELLIGENCE`,
   `INVENTORY`, `ITEM`, `LOGISTICS`, `NOTIFICATIONS`, `ORDERS`, `PRICING`,
   `STORAGE`, `STORES`), cada una con el rol `core_engine_<dominio>` y su
   contraseña única. `CORE_ENGINE_APP_PASSWORD` solo se usa en dev/CI para la
   prueba RLS A/B; en stage/producción déjalo vacío.
2. Backup reciente y restore drill ejecutado.
3. Cada servicio recibe solo su propia `DATABASE_URL`; ninguna apunta al owner.
4. Espacio para el `ALTER TABLE ... FORCE ROW LEVEL SECURITY` (bloqueo breve).

## 2. Aplicación

El servicio `db-migrate` crea/actualiza los roles con `LOGIN` y contraseña a
partir de `DATABASE_URL_<DESTINO>` y aplica en orden:

1. migraciones `infra/db/init/*.sql`;
2. `supabase/99_rls.sql`;
3. `supabase/99z_rls_hardening.sql` (primera pasada, registrada/actualizada en
   el ledger sin fallar por drift);
4. migraciones incrementales `supabase/migrations/*.sql`, incluidas
   `20261228_01_roles_por_servicio.sql`,
   `20261228_02_platform_admin_rls.sql` y
   `20261228_03_finance_tenant_rls.sql`;
5. reaplicación idempotente de `supabase/99z_rls_hardening.sql` para cubrir
   tablas creadas por migraciones y normalizar políticas de `platform_admin`.

Si una base existente no tiene ledger, el runner registra el baseline y luego
aplica RLS. No ejecutes los archivos a mano salvo emergencia documentada. En
stage/producción `apply.sh` deja `core_engine_app` en `NOLOGIN`.

## 3. Verificación

Como owner, comprobar cobertura:

```sql
SELECT count(*) AS tablas_sin_rls
  FROM pg_tables
 WHERE schemaname NOT IN ('pg_catalog','information_schema','public','auth')
   AND NOT rowsecurity;

SELECT count(*) AS sin_force
  FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
 WHERE n.nspname NOT IN ('pg_catalog','information_schema','public','auth')
   AND c.relkind = 'r' AND c.relrowsecurity AND NOT c.relforcerowsecurity;

SELECT count(*) AS policies_true
  FROM pg_policies
 WHERE schemaname NOT IN ('pg_catalog','information_schema','public','auth')
   AND (qual = 'true' OR with_check = 'true');
```

Esperado: `0`, `0`, `0`.

Como `core_engine_identity` con claims del tenant A:

```sql
SELECT set_config('request.jwt.claims',
  '{"rol":"empresario","tenant_id":"<A>"}', false);
SELECT count(*) FROM identity.usuarios;        -- solo A
```

Como cada rol de servicio (por ejemplo `core_engine_orders` o
`core_engine_analytics`), una tabla de otro esquema sin grant explícito debe
responder `permission denied`; `npm run test:roles` lo verifica de forma
automática.

Pruebas automáticas A/B y de roles:

```bash
RLS_TEST_DATABASE_URL=postgres://owner:...@host/db \
RLS_TEST_APP_URL=postgres://core_engine_app:...@host/db \
npm run test:rls

# Requiere las 14 DATABASE_URL_<DESTINO> del entorno
npm run test:roles
```

En CI, el job `rls-integration` levanta PostgreSQL/PostGIS, aplica todas las
migraciones + RLS dos veces y ejecuta ambas pruebas. `npm run db:rls` sigue
siendo un gate estático sobre los archivos SQL; la fuente de verdad en runtime
es `npm run test:rls`/`npm run test:roles` y las consultas de cobertura de esta
sección.

Comprobaciones funcionales:

- `GET /api/v2/orders/empresa/resumen` con token de A no debe ver B.
- Checkout, pedidos, finanzas y storage del tenant A funcionan.
- Un job de outbox sigue publicando (claim de servicio `super_admin`).
- `/ready` sigue en verde (`Db::ping()`, sin `.pool()`).
- `npm run guard:pool` falla si reaparece `.pool()` en código de negocio.
- Las pruebas HTTP de aislamiento con dos JWT (`finance`, `item`, `orders`,
  `storage`) pasan con un rol `NOSUPERUSER NOBYPASSRLS`.

## 4. Rollback

Con `FORCE RLS`, el owner **no** omite las políticas. Para una emergencia:

1. Preferido: usar un rol de mantenimiento con `BYPASSRLS` solo durante la
   ventana y retirarlo al terminar.
2. Alternativa: `ALTER TABLE <tabla> NO FORCE ROW LEVEL SECURITY` para las
   tablas necesarias y volver a `FORCE` al cerrar.
3. No cambiar `DATABASE_URL` al owner esperando bypass: con FORCE no lo hay.
   Tampoco reutilizar un `DATABASE_URL_<DESTINO>` de otro servicio: sus grants
   son distintos.

Las políticas y los roles por servicio permanecen; no se revierten migraciones.
Para deshabilitar temporalmente un rol, usar `ALTER ROLE ... NOLOGIN` y
revertirlo al terminar.

## 6. Ensayo de stage ejecutado (2026-11-25)

Sobre PostgreSQL/PostGIS limpio:

1. Se aplicaron todas las migraciones + `99_rls.sql` + `99z_rls_hardening.sql`.
2. Se verificó: **0 tablas sin RLS, 0 sin FORCE, 0 políticas `USING (true)`**.
3. Se ejecutó `npm run test:rls`: usuarios, pedidos, finanzas y storage
   aislados A/B; `super_admin` ve ambos.
4. Se hizo `pg_dump -Fc` de la base, `pg_restore` en una base nueva y se
   repitieron las tres consultas de cobertura y la prueba A/B: **verde**.
5. Desde ADR-0064 `rls-ab-test.mjs` verifica además que `platform_admin` ve
   ambos tenants y que el legado `admin` ya no tiene visibilidad global.

## 7. Despliegue real en stage

1. Backup y restore drill de stage:

   ```bash
   PGHOST=<host> PGUSER=<owner> PGPASSWORD=<pass> PGDATABASE=<db> \
     sh infra/db/restore-verify.sh /backups/<archivo>.dump
   ```

2. Promover el commit a `staging` y desplegar:

   ```bash
   gh workflow run deploy.yml --ref staging -f environment=stage
   ```

3. Verificar que `db-migrate` aplicó RLS y la migración de roles por servicio,
   que existe cada rol `core_engine_<dominio>` (con `rolcanlogin = true` y
   `rolsuper = false`) y que `/ready` está verde.
4. Ejecutar las pruebas A/B y de roles contra una **copia restaurada** de
   stage, no contra stage en caliente (con las `DATABASE_URL_<DESTINO>`
   apuntando a la copia):

   ```bash
   RLS_TEST_DATABASE_URL=postgres://owner:...@host/rls_copy \
   RLS_TEST_APP_URL=postgres://core_engine_app:...@host/rls_copy \
   npm run test:rls
   npm run test:roles
   ```

5. Smoke funcional de stage: login admin/empresario, catálogo, checkout,
   pedidos, finanzas, storage y outbox.

No aplicar RLS directamente en producción sin el paso 2 y el smoke de stage.

## 8. Límites conocidos

- Las rutas públicas de storefront (tiendas, slugs, ofertas activas) usan
  políticas públicas acotadas, no el claim de tenant.
- Los jobs y consumers deben usar `transaccion_servicio()` o el claim de
  servicio por defecto; si conectan sin claims, las tablas admin-only fallan
  cerrado.
- Las tablas de outbox/eventos son admin/servicio, no visibles para tenants.
- Las pruebas A/B cubren usuarios, pagos, comprobantes y storage; añadir una
  tabla nueva debe pasar por el barrido de `99z_rls_hardening.sql` y, si tiene
  una relación indirecta, por una política específica.
- Cada nueva tabla del esquema propio queda cubierta por default privileges del
  rol; una lectura cruzada nueva exige grant explícito en migración y actualizar
  la matriz de `scripts/tools/db-roles-test.mjs`. Las funciones ADR-0051 se
  ejecutan como invocador: el llamador solo tiene el DML mínimo que la función
  necesita y `EXECUTE` se revoca de `PUBLIC`.
