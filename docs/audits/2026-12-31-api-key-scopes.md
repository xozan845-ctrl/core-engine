# Auditoría — Scopes de API keys y auditoría de eventos (backlog #2, 2026-12-31)

## Veredicto de severidad

**Riesgo medio-alto de seguridad y trazabilidad de integraciones:** una API key
con rol `empresario` ejercía todo el rol, sin forma de limitarla a lectura de
catálogo o un dominio concreto; la rotación era un procedimiento manual sin
endpoint atómico; y creación, rotación, revocación y uso no dejaban eventos en
`identity.auditoria`. No había explotación confirmada en runtime.

## Reproducción antes del cambio

| Hueco | Evidencia reproducida |
|---|---|
| Sin scopes | `identity.api_keys` solo tenía `rol`; `POST /api/v2/api-keys` no aceptaba `scopes`; el JWT de key no llevaba scopes y gateway/servicios solo aplicaban roles. Una key `empresario` podía invocar cualquier ruta permitida a ese rol. |
| Rotación manual | No existía `POST /api/v2/api-keys/{id}/rotar`; el runbook indicaba crear una key nueva y revocar la anterior a mano. |
| Sin auditoría de API keys | `ApiKeys::crear`, `revocar` y `token` no llamaban a `auditoria::registrar`; `ultimo_uso_en` era el único rastro del uso. |
| Auditoría de empresa ocultaba eventos sin negocio | La consulta de `identity.auditoria` filtraba por `negocio_id` del actor y excluía eventos de ámbito empresa con `negocio_id IS NULL`, como un futuro `api_key.uso`. |

## Remediación

- **Catálogo compartido** `packages/api-scopes`: 28 scopes de dominio
  (`catalogo`, `inventario`, `pedidos`, `tiendas`, `finanzas`, `logistica`,
  `campo`, `personal`, `empresa`, `analitica`, `inteligencia`,
  `notificaciones`, `storage` con `:leer`/`:escribir`; más
  `api_keys:administrar` y `cuenta:administrar`). `scope_requerido` mapea
  ruta+método y el middleware `exigir_scopes` se monta en los 14 servicios.
- **Persistencia**: migración `20261231_01_api_key_scopes_auditoria.sql` con
  `scopes text[] NOT NULL`, default/backfill de todos los scopes para keys
  existentes y `CHECK` de allowlist/cardinalidad. `apply.sh` publica la nueva
  `schema_version` y los 14 servicios la esperan en `/ready`.
- **Creación y listado**: `POST /api/v2/api-keys` acepta `scopes` opcional
  (normalizado, sin duplicados, mínimo uno, solo scopes conocidos; omitido =
  todos por compatibilidad). La respuesta y el listado incluyen `scopes`.
- **JWT y enforcement**: `POST /api/v2/auth/token` incluye `scopes` en el JWT;
  el gateway exige rol + scope y propaga `x-user-scopes` firmado; los
  servicios reaplican el middleware como defensa en profundidad. Error
  `403 SCOPE_INSUFICIENTE` con `scope_requerido` y `scopes`; rutas de API key
  sin mapeo fallan cerrado. Los JWT de usuario no llevan scopes.
- **Rotación atómica**: `POST /api/v2/api-keys/{id}/rotar` crea una key nueva
  con el mismo nombre/rol/scopes (opcional `expira_en_dias`), revoca la
  anterior en la misma transacción y devuelve el secreto una sola vez.
- **Auditoría**: `api_key.creada`, `api_key.rotada`, `api_key.revocada` y
  `api_key.uso` se insertan en `identity.auditoria` dentro de la transacción
  correspondiente, sin secretos ni hashes. La consulta de auditoría incluye
  eventos de empresa con `negocio_id IS NULL` al filtrar por negocio activo.
- **Contrato y documentación**: OpenAPI de identity y agregado con `scopes`,
  schemas y ruta de rotación; ADR-0083; `R-GW-10`; runbook de autenticación,
  READMEs, backlog y auditoría.

## Verificación

- `cargo test -p api-scopes` ✅ (normalización, mapeo ruta+método, middleware
  permite/deniega con `403 SCOPE_INSUFICIENTE`).
- `cargo test -p api-gateway --lib --test matriz_scopes` ✅ (rol + scope,
  cabecera `x-user-scopes`, cobertura de todas las operaciones del OpenAPI
  público).
- `cargo test -p identity-service --lib` ✅ y
  `debe_crear_listar_y_canjear_api_keys` contra PostgreSQL real ✅ (crear con
  scopes normalizados, listar, JWT con scopes, rotación, revocación, rechazo de
  scopes inválidos/vacíos, default completo y eventos de auditoría
  `api_key.creada/uso/rotada/revocada` visibles con `x-negocio` activo).
- `npm run swagger:export` ✅ sin deriva del contrato agregado;
  `scripts/rules/security/api-key-scopes.test.mjs` ✅; `rules:check` ✅.
- Migración y manifiesto `npm run db:migrations` ✅ (208 migraciones
  registradas); `sh infra/db/apply.sh` sobre PostgreSQL efímero ✅ (209
  aplicadas, `schema_version=20261231_01_api_key_scopes_auditoria.sql`, columna
  `scopes` `ARRAY NOT NULL` y constraint `api_keys_scopes_validos`).
- `cargo test --workspace --locked --lib` ✅, `cargo test -p api-gateway
  --locked` ✅ (incluye blackbox/contrato/matriz/roles/resiliencia/scopes),
  `cargo clippy --workspace --locked --all-targets -- -D warnings` ✅,
  `npm run lint`, `env:check`, `architecture:check`, `baseline:guard`,
  `guard:pool` y `swagger:export` ✅.

## Fuera de alcance

- Invalidación inmediata de JWT de una key revocada antes de su TTL (se
  mantiene la ventana corta documentada en ADR-0005).
- Refresh token rotation, pasarela de pago, SSRF allowlist/egress y réplicas de
  lectura (otros ítems del backlog).
