# ADR-0064 — RLS fail-closed, `platform_admin` y aislamiento contable por tenant

- **Fecha:** 2026-12-28
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0054](./0054-rls-obligatorio.md),
  [ADR-0062](./0062-roles-postgresql-por-servicio.md),
  [ADR-0026](./0026-fiscalidad-por-tenant.md)

## Contexto

La auditoría P0-2 confirmó que el rol `super_admin` estaba fijado por defecto en
`after_connect` de los 14 servicios. Cualquier consulta que aún usaba `.pool()`
(el contador inicial encontró ~327 usos) se ejecutaba como servicio con RLS
efectivamente omitido. La explotación concreta estaba en `finance-service`:
`GET /api/v2/finanzas/libro-ventas`, `/asientos`, `/libro-compras` y
`/libro-mayor/{cuenta}` eran accesibles a `empresario` y consultaban
`finance.comprobantes`/`finance.asientos_vista` sin filtro de tenant.

Además, `apply.sh` aplicaba `99z_rls_hardening.sql` antes de las migraciones y no
lo reaplicaba después (por lo que tablas creadas por migraciones quedaban sin
cobertura), el checker `db:rls` no reconocía el barrido dinámico `DO $$` y
mantenía un baseline de 39 tablas, y el rol legado `admin` seguía teniendo
bypass global en políticas RLS.

## Decisión

1. **Fail-closed en la conexión y en las transacciones.** `after_connect` fija
   claims `{"rol":"anon"}`. `Db::transaccion()` falla con
   `sqlx::Error::Protocol` si no hay contexto o `usuario_id`; nunca cae a
   `super_admin`. Se añaden `transaccion_servicio()` (claims explícitos
   `super_admin` solo para jobs, consumidores, outbox y endpoints internos
   autenticados) y `transaccion_publica()` (claims `anon` para superficies
   públicas). `/ready` usa `Db::ping()`. `pool()` queda reservado para pruebas y
   la implementación de `db.rs`.
2. **Guard automatizado de `.pool()`.** `scripts/tools/pool-guard.mjs`
   (`npm run guard:pool`), test de falsos verdes y suite `rules`/CI fallan si
   aparece `.pool()` en `packages/*/src` fuera de `src/db.rs` y de bloques
   `#[cfg(test)]`.
3. **Endurecimiento reaplicado.** `infra/db/apply.sh` ejecuta
   `99z_rls_hardening.sql` antes y después de las migraciones incrementales,
   actualizando su registro en `schema_migrations` sin drift. El endurecimiento
   normaliza las políticas `admin` a `platform_admin`, permite INSERT de tenants
   en outbox (`estado='pendiente'`) y crea políticas públicas acotadas
   (`storage.objetos` activos+publico, `identity.configuracion_plataforma`,
   reseñas publicadas). `db.mjs` reconoce el barrido dinámico `DO $$` del
   endurecimiento; el baseline RLS queda vacío (`[]`).
4. **Roles separados.** `platform_admin` es el rol humano global de plataforma;
   `super_admin` queda reservado a claims de servicio/migraciones (y
   compatibilidad interna); el rol legado `admin` se retira de las políticas
   globales y los usuarios existentes se migran a `platform_admin`
   (`20261228_02_platform_admin_rls.sql`). `platform_admin`, `super_admin` y
   `admin` son códigos reservados en los roles de empresa para que no puedan
   replicarse como roles de tenant; las API keys siguen limitadas a roles de
   tenant.
5. **Contabilidad aislada por tenant.** `finance.asientos` incorpora
   `empresa_id` (`20261228_03_finance_tenant_rls.sql`), con RLS de tenant para
   asientos y detalles, lectura del plan de cuentas para tenants y refresco de
   proyecciones mediante función `SECURITY DEFINER` con claims de servicio
   restaurados. `libro_diario`, `libro_mayor`, `ingresos_del_periodo` y
   `gastos_del_periodo` leen las tablas base protegidas por RLS en lugar de
   proyecciones globales.
6. **Pruebas de endpoints con JWT de dos tenants.** `test-support/aislamiento.rs`
   provisiona el esquema real + RLS, crea un rol `NOSUPERUSER NOBYPASSRLS` y
   emite/verifica JWT HS256 que traduce a cabeceras del gateway. Las pruebas
   HTTP cubren finanzas (`libro-ventas`, `asientos`, `libro-mayor`), catálogo,
   pedidos y storage (incluida la superficie pública), verificando que A no ve
   datos de B y que cada tenant ve los propios.

## Consecuencias

- Un query sin contexto falla cerrado; los jobs deben usar explícitamente
  `transaccion_servicio()` o un contexto de servicio ya existente.
- Las transacciones de tenant que escriben outbox funcionan porque el INSERT está
  permitido con `estado='pendiente'`; el relay SELECT/UPDATE sigue siendo
  exclusivo de servicio/admin.
- Los owners de entorno deben aplicar la migración 03 (columna `empresa_id` y
  políticas); no hay cambios destructivos.
- Los tokens/usuarios con rol `admin` dejan de tener visibilidad global; el
  login los recrea como `platform_admin` tras la migración.

## Criterios de aceptación

- `npm run guard:pool`, `npm run rules:check`, `npm run db:rls` y
  `npm run db:migrations` en verde.
- `apply.sh` aplica dos veces sin drift y deja 0 tablas sin RLS/FORCE y 0
  políticas con `'admin'`.
- `npm run test:rls` y `npm run test:roles` en verde (incluye
  `platform_admin` global y `admin` sin acceso global).
- Pruebas HTTP de aislamiento de finanzas, catálogo, pedidos y storage en verde
  con dos JWT de tenants distintos contra un rol PostgreSQL restringido.
