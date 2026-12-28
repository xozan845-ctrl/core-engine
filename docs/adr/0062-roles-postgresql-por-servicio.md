# ADR-0062 — Roles PostgreSQL por servicio con privilegios mínimos

- **Fecha:** 2026-12-28
- **Estado:** Aceptado (implementado)
- **Relacionado:** ADR-0051, ADR-0054, R-DB-2, R-DB-6, R-CD-7, P0-1

## Contexto

La remediación P0-1 eliminó el `env_file` global y dejó de entregar el owner
de PostgreSQL y secretos ajenos a los microservicios. Sin embargo, todos los
servicios seguían conectando con el mismo rol `core_engine_app`, que conservaba
`SELECT/INSERT/UPDATE/DELETE` sobre todos los esquemas de aplicación. Un fallo
o compromiso de un servicio de bajo privilegio (por ejemplo `analytics` o
`field`) podía escribir o borrar datos de `identity`, `orders` o `finance`
directamente en la base de datos, saltándose la propiedad de cada dominio.

## Decisión

1. **Un rol PostgreSQL por microservicio.** `core_engine_analytics`,
   `core_engine_commissions`, `core_engine_field`, `core_engine_finance`,
   `core_engine_identity`, `core_engine_intelligence`, `core_engine_inventory`,
   `core_engine_item`, `core_engine_logistics`, `core_engine_notifications`,
   `core_engine_orders`, `core_engine_pricing`, `core_engine_storage` y
   `core_engine_stores` son roles `LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE
   NOBYPASSRLS INHERIT`. Cada uno es miembro de `authenticated` para que las
   políticas RLS de ADR-0054 sigan aplicando.
2. **DML completo solo en el esquema propio.** El servicio recibe `USAGE` y
   `SELECT/INSERT/UPDATE/DELETE` únicamente sobre las tablas, vistas,
   secuencias y funciones de su esquema. Se mantiene la restricción append-only
   (`REVOKE UPDATE, DELETE`) en `orders.eventos`, `finance.asientos` y
   `finance.asiento_detalles`.
3. **Lecturas cruzadas mínimas y explícitas.** Solo se conceden las tablas de
   otros esquemas que cada consulta necesita, incluidas las que referencian las
   subconsultas de las políticas RLS de las tablas leídas. Toda nueva lectura
   cruzada requiere una migración que la conceda y una entrada en la matriz de
   `test:roles`.
4. **Funciones de dominio ADR-0051 con privilegios mínimos.** Las funciones se
   ejecutan como invocador (sin `SECURITY DEFINER`, para no saltarse RLS), por
   lo que el rol llamador solo recibe `UPDATE`/`INSERT` sobre las columnas
   necesarias: `item.item_series` para `inventory`, `item.items` para
   `pricing`, `inventory.ubicaciones` y `finance.configuracion_fiscal` para
   `identity`. La ejecución se revoca de `PUBLIC` y se concede solo al llamador
   autorizado. `inventory` además tiene `UPDATE (actualizado_en)` sobre
   `item.items` únicamente para que `SELECT ... FOR UPDATE` bloquee la fila al
   reservar stock sin poder editar el ítem.
5. **Vistas materializadas de inteligencia.** `intelligence.mv_resumen_ejecutivo`
   y `mv_tendencias` (y sus índices) pertenecen a `core_engine_intelligence`,
   porque `REFRESH MATERIALIZED VIEW CONCURRENTLY` exige ser el dueño.
6. **URL por servicio.** Cada microservicio recibe solo su `DATABASE_URL`
   interpolada desde `DATABASE_URL_<DESTINO>`; `db-migrate` recibe las 14 URLs
   únicamente para crear/actualizar `LOGIN` y contraseña con `apply.sh` y aplica
   la migración `20261228_01_roles_por_servicio.sql`. El owner
   (`POSTGRES_PASSWORD`/`POSTGRES_URL`) sigue reservado a `postgres`,
   `db-migrate` y `db-backup`.
7. **Rol legado deshabilitado.** `core_engine_app` se conserva solo para las
   pruebas RLS A/B (`CORE_ENGINE_APP_PASSWORD` explícito en dev/CI). En
   stage/producción el compose ya no lo recibe y `apply.sh` lo deja `NOLOGIN`.

## Consecuencias

- **Positivas:** el radio de impacto de una inyección o compromiso de un
  servicio se limita a su esquema y a unas pocas lecturas cruzadas; el owner
  ya no está al alcance de ningún contenedor de aplicación; las pruebas
  `test:roles` verifican que no aparezcan permisos cruzados accidentales.
- **Compatibilidad:** los servicios no cambian su código de consultas; solo
  cambia la credencial de conexión. Las funciones ADR-0051 mantienen atomicidad.
- **Operación:** hay 14 secretos `DATABASE_URL_*` por entorno. Rotar una
  contraseña requiere actualizar su URL, desplegar `db-migrate` (aplica
  `ALTER ROLE ... PASSWORD` antes de que arranquen los servicios) y redesplegar
  el servicio; el compose espera a `db-migrate` con
  `service_completed_successfully`.
- **Restore:** `pg_restore --no-owner --no-privileges` no restaura ACL; en un
  restore real hay que reaplicar la migración de roles/grants o el bootstrap de
  `apply.sh` antes de abrir tráfico.
- **Límite conocido:** las lecturas cross-schema existentes (ADR-0051) siguen
  permitidas en solo lectura; sustituirlas por proyecciones locales queda como
  deuda de arquitectura.

## Criterios de aceptación

- `npm run test:roles` verde en CI sobre una base recién migrada: cada rol es
  `NOSUPERUSER`/`NOBYPASSRLS`, tiene DML solo en su esquema, conserva RLS y solo
  posee las lecturas/escrituras cruzadas de la matriz.
- `npm run test:rls` sigue verde y `core_engine_identity` respeta RLS por
  tenant.
- `npm run env:check`, `npm run rules:check` y `docker compose config` pasan
  para dev/stage/producción.
- `db-migrate` es idempotente: reaplicar `apply.sh` no cambia migraciones ni
  privilegios.
