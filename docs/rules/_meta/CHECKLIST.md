# CHECKLIST — Revisión de PR

> Resumen ejecutable de [`rules/test/`](../test/README.md), [`rules/git/`](../git/README.md) y
> [`rules/cd/`](../cd/README.md).
> Copiar en la descripción del PR y marcar. Cada ítem remite a su regla (detalle en
> el archivo indicado por el Mapa de IDs del `README.md`). Las áreas de reglas
> doradas (`../data/`, `../db/`, `../gateway/`, `../architecture/`,
> `../microservice/`, `../observability/`) se revisan con sus propios IDs cuando el
> PR las toca.

## 1. Identificar tipo de cambio → capas obligatorias

Matriz completa en [`06-estandares-cobertura.md`](../test/06-estandares-cobertura.md). Marcar las capas ✅ que aplican:

| Tipo de cambio | Unit | Integración | Contrato | E2E |
|---|---|---|---|---|
| Función util / VO / entidad | ✅ | — | — | — |
| Use-case / lógica de dominio | ✅ | ✅ (≥1 flujo) | — | — |
| Endpoint nuevo o con filtros/paginación | ✅ | ✅ | ✅ | — |
| Endpoint con cambio de shape | ✅ | ✅ | ✅ | — |
| Pantalla/flujo de usuario nuevo | ✅ | ✅ (si consume endpoint) | — | ✅ |
| **Bug en producción** | ✅ regression | si aplica | si aplica | si es flujo visible |
| Cambio de zona horaria/fecha | ✅ boundary | ✅ día local | ✅ doc semántica | ✅ R-E-4 |

> Hoy el repo no tiene UI: la fila «Pantalla/flujo de usuario nuevo» aplica el
> día que exista (G-2 es N/A y `R-COV-5` está reservado).

## 2. Universales (todo PR)

- [ ] **R0** — Los tests asientan el requisito, no la implementación (nada de "actualizar el expected para que pase").
- [ ] **R-U-2/R-U-3** — Nombres `debe_<comportamiento>_cuando_<condición>`; un escenario por `#[test]`/`#[tokio::test]`.
- [x] **R-FL-3** — `TZ=America/Managua` fijada en el job `rust`, en `e2e.yml` y en los workflows de deploy.
- [ ] **R-COV-1** — La cobertura del crate no baja del umbral vigente en `.github/workflows/ci.yml`.
- [ ] **R-COV-2** — Todo caso de uso, handler o consumidor tocado tiene pruebas en el mismo PR (`mod tests` o `tests/<dominio>_*.rs`).
- [ ] **R-COV-5** — N/A en este repo (sin frontend; ID **reservado**, nunca se reutiliza).
- [ ] **R-MS-7** — Ningún archivo de `src/` nuevo supera 800 líneas de producción o 20 funciones públicas (dominio con SQL); si el PR toca uno del baseline, lo divide y retira su entrada de `scripts/config/module-size-baseline.json`.
- [ ] **G-7** — `npm run lint` + `cargo fmt --check` + `cargo clippy --locked --all-targets -- -D warnings` en verde.
- [ ] **R-CD-15/R-DS-7** — Imágenes base y Actions por digest/SHA, workspace con `Cargo.lock` único, `supply-chain` en CI, excepciones con caducidad vigente y evidencia en `docs/cadena-suministro.md`.
- [ ] **R-CD-16** — PITR (`archive_mode=on` + `db-basebackup` + `pitr-drill`), backup de MinIO, readiness profundo, estado compartido Redis con ≥2 réplicas, outbox sin locks durante publish, alertas de backup/DLQ y `alerts:verify` en CI.

## 3. Unit ([`01-reglas-unit.md`](../test/01-reglas-unit.md))

- [ ] **R-U-4** — El test puede fallar (sin asserts triviales).
- [ ] **R-U-5/6** — Fechas con timezone explícita + boundary (cambio de día UTC vs local, fin de mes, bisiesto).
- [ ] **R-U-8/9** — Inputs nulos/vacíos y parsers con input corrupto/malicioso.
- [ ] **R-U-10/11** — Handlers y casos de uso: además del doble del puerto, se validan los valores construidos (fechas, filtros, montos, campos normalizados).
- [ ] **R-U-12/13** — Casos de uso: happy path + precondición + propagación del error; errores con `codigo` + mensaje + shape (`ApiError`).
- [ ] **R-U-18** — Todo caso de uso, handler o consumidor nuevo trae sus pruebas en el mismo PR.

## 4. Integración API+BD ([`02-reglas-integracion.md`](../test/02-reglas-integracion.md))

> La suite `test:integration` corre sobre PostgreSQL/PostGIS efímero real y cubre
> la matriz multi-vertical, packs, RLS, enforcement y concurrencia de Outbox.

- [ ] **R-I-1** — Todo endpoint tocado tiene ≥1 test happy-path con BD real.
- [ ] **R-I-2** — Filtros/paginación: asertar conjunto **exacto** (conteo + IDs) y que la paginación conserva filtros.
- [ ] **R-I-3** — Filtros `dateFrom/dateTo` cruzando medianoche local, asertando contra el día local (`TZ`), no UTC.
- [ ] **R-I-4/5** — 401 sin token / 403 rol insuficiente; login completo contra BD real.
- [ ] **R-I-6/7/8** — 400 con `{codigo,mensaje,detalles?}`, 404/409; sin datos residuales tras fallos.
- [ ] **R-I-9/10** — Cada test crea/limpia sus datos; seed con boundary.

## 5. Contrato ([`04-reglas-contrato.md`](../test/04-reglas-contrato.md))

> El envelope `{data,meta}` está aplicado en todo `/api/v2`; los errores se
> validan en runtime y el contrato público se regenera con `swagger:export`.

- [ ] **R-C-1** — Éxito: envelope `{ data, meta: { timestamp, path, method, statusCode } }` en `/api/v2`; errores sin `meta` (R-C-8).
- [ ] **R-C-3** — Respuestas serializadas explícitamente; nunca filas de persistencia crudas ni campos sensibles.
- [ ] **R-C-4** — Fechas ISO 8601 UTC con `Z`.
- [ ] **R-C-5** — Semántica de `dateFrom`/`dateTo` = día local documentada.
- [x] **R-C-8** — Todos los errores validan `{codigo,mensaje,detalles?}` sin `stack` ni detalles internos.
- [ ] **R-C-11** — Campo nuevo: DTO/serialización + test de contrato + actualización de quien lo consume, en el mismo PR.
- [ ] **R-DO-8** — Rutas públicas bajo `/api/v2/`, internas bajo `/internal/`; el contrato público no mezcla superficies y todo handler interno usa `ClaveInternaGuard`.
- [ ] **R-DO-9** — Ninguna ruta estática queda tapada por una ruta `:param` previa en el mismo router y método.
- [ ] **R-DO-10** — Toda operación documenta respuesta de éxito (schema 200/201 o 204/DELETE sin contenido).

## 6. E2E ([`03-reglas-e2e.md`](../test/03-reglas-e2e.md))

> `e2e.yml` ejecuta `docker compose -f docker-compose.dev.yml up -d --build` +
> `npm run demo` en tags de release y manualmente (G-6); R-E-8 inspecciona los
> logs del stack.

- [x] **R-E-4** — `npm run demo` crea dos registros de asistencia en días vecinos, incluido 23:30 local, y verifica que cada filtro solo devuelve su día local.
- [x] **R-E-8** — `e2e.yml` inspecciona logs del stack y falla ante `nivel:error` o pánico del proceso.
- [ ] **R-E-9/10** — Verificación por datos (texto/conteos/URL) y selectores estables.
- [ ] **R-E-11** — Suite hermética: fixtures idempotentes creados por el test o por un seed versionado en el repo; pasa contra BD recreada de cero.

## 7. Si es bug (antes de todo lo anterior)

- [ ] **R-REG-1** — Primero el test que FALLA con el bug (rojo), luego la fix (verde); marcado `regression: <id>`.
- [ ] **R-REG-2** — El test de regresión asienta el requisito correcto (R0), no "el cambio que hicimos".
- [ ] **R-REG-3** — ¿Faltaba una capa (integración/E2E) que lo hubiera detectado antes? Si sí, agregarla.

## 8. Antes de merge (CI)

- [x] **G-1** unit backend — ✅ job `rust` (`cargo llvm-cov`, 13 servicios) + `test:engine`/`test:smoke` (ver [`AUDIT.md`](./AUDIT.md))
- [ ] **G-2** unit frontend — **N/A** (sin frontend; ID reservado)
- [x] **G-3** cobertura ≥ umbral del crate en `ci.yml` (ratchet R-COV-1) — ✅ (ver [`AUDIT.md`](./AUDIT.md))
- [x] **G-4** integración — ✅ PostgreSQL efímero: matriz multi-vertical, packs, RLS, enforcement, pilotos y Outbox (`test:integration`)
- [x] **G-5** contrato — ✅ envelope `{data,meta}` en `/api/v2`; errores 400/401/403/404/409/500 verificados en runtime
- [ ] **G-7** lint + build — ✅ `npm run lint` + `cargo fmt`/`clippy`/`check` (jobs `lint` y `rust`)
- [x] **G-6** E2E de flujos — ✅ gate de release: `release.yml` ejecuta `e2e.yml` antes de publicar imágenes
- [x] **G-8** spec OpenAPI — ✅ `npm run swagger:export` + `git diff --exit-code` en CI (R-C-7)

## 9. Git — antes de subir ([`rules/git/`](../git/README.md))

- [ ] **R-GA-1/2/3** — Stage armado con rutas explícitas y revisado con `git diff --cached --stat`: solo archivos del cambio.
- [ ] **R-GA-4/5** — Ni artefactos ni secretos en el stage; sin `git add -f` sobre archivos ignorados.
- [ ] **R-GC-1/2** — Mensaje Conventional Commits en español e imperativo; sin `wip/fix/update`.
- [ ] **R-GC-3/4** — Un commit = una unidad temática; cita el ID de regla si aplica (`(R-GC-4)`).
- [ ] **R-GC-5** — Verificación del ámbito en verde antes del commit (G-7).
- [ ] **R-GC-7** — Sin `--amend`/rebase de commits ya publicados en `origin`.
- [ ] **R-GP-1/7** — `git log origin/develop..HEAD` (y `origin/main..HEAD`) leído: solo commits propios y los previstos.
- [ ] **R-GP-3/4/5** — Sin force a ramas de entorno ni compartidas (R-GE-1), sin WIP subido, `pull --rebase` si diverge.
- [ ] **R-GP-2/6 / R-CI-6** — Push con verificación verde y CI en verde tras el push, comprobado con `gh run list` / `gh run view` sobre el run del commit (no asumir el verde de un run anterior).

## 10. CI/CD — PRs que tocan `.github/` o definen flujos ([`rules/ci/`](../ci/README.md))

- [ ] **R-CI-1/2/3** — ¿Cambiaron gatillos, concurrencia o filtrado de eventos? Enmienda explícita de la regla, no edición silenciosa del YAML.
- [ ] **R-CI-4/5** — Pipeline único justificado; `.github/**` revisado como código (stage con rutas, sin secretos, comandos verificables en local).
- [ ] **R-EN-1/2** — Node `"20"` fijo con cache de npm y `npm ci --prefer-offline` intactos; `integration-catalog` usa BD efímera PostgreSQL con `TEST_DATABASE_URL` aislada.
- [ ] **R-EN-3/4** — Artifact de evidencia en **todos** los runs (`if: always()`); secretos únicamente en GitHub Secrets y nunca en logs.
- [ ] **R-CD-2** — Contrato de release por tag ([`rules/cd/01`](../cd/01-despliegue.md)): `release.yml` exige commit en `main` **y** run de `ci.yml` en verde en ese mismo SHA antes de publicar.
- [ ] **R-CD-7** — Ningún secreto como `ARG`/`ENV` de build ni en una capa de imagen; los secretos van en runtime.
- [ ] **R-CD-9/10/11** — Dockploy: un proyecto con los environments `staging`/`produccion` y desarrollo local (R-CD-9); producción solo por promoción `staging → main` (R-CD-10); gate de producción: `ci.yml` verde en el SHA promovido (R-CD-11).
- [ ] **R-GW-8** — API keys emitidas por `identity` e intercambiadas por JWT corto; el gateway sin Basic ni proxies de bypass; privacidad de `staging` en el borde externo (ADR-0005).
- [ ] **R-GW-10** — API keys con scopes en JWT, enforcement en gateway y middleware de servicios, rotación atómica y auditoría de creación/rotación/revocación/uso en `identity.auditoria` sin secretos (ADR-0083).

## 11. PR — rama, cuerpo, checks y merge ([`rules/git/04-pr.md`](../git/04-pr.md))

- [ ] **R-PR-1** — El cambio vive en una rama `tipo/ámbito-descripción` creada desde `develop` (o `main` en hotfix, R-GE-6); **nada se commiteó directo a una rama de entorno** (`develop`/`staging`/`main`).
- [ ] **R-PR-2** — Un solo tema por PR: si el cuerpo dice "y además", se parte en dos (apiladas con `--base`, o en paralelo).
- [ ] **R-PR-3** — Verificación del ámbito en verde antes de abrir; `[WIP]` en el título si se abre en rojo, y en ese caso no se mergea.
- [ ] **R-PR-4** — Cuerpo con el checklist marcado y la tabla de verificaciones **ejecutadas** (comando + resultado), no "los tests pasan"; las capas que no aplican van justificadas.
- [ ] **R-PR-5** — Commits con Conventional Commits e ID de regla; con más de 3 commits, el cuerpo declara qué vive en cada uno.
- [ ] **R-PR-6** — `gh pr checks <n>` en verde **sobre el SHA de la cabeza**, no sobre un run anterior.
- [ ] **R-PR-7** — Merge por `--rebase`; sin `--squash` ni merge commit.
- [ ] **R-PR-8** — Tras el merge, run de `ci.yml` en `completed success` **sobre el SHA nuevo de la rama de entorno** (`develop`/`staging`/`main`).
- [ ] **R-PR-9** — Rama eliminada en local y `origin` al cerrar el PR.
- [ ] **R-GE-2/3** — Si es PR de **promoción** (`develop → staging` o `staging → main`): evidencia del salto en el cuerpo (tests + smoke del entorno origen, R-CD-12) y verificación del run en la rama destino tras el merge (R-CD-11).
- [ ] **R-GE-7** — Si el PR de promoción reporta **conflicto por historial duplicado**: se cierra con la razón y se recrea desde la rama destino con el delta (cherry-pick), verificando **árbol idéntico** (`git diff --quiet <origen>` = vacío).

> Estado actual de los gates: ver [`AUDIT.md`](./AUDIT.md) (snapshot).

## 12. Contrato de servicio (R-MS-9..16 · R-AF-1..5)

- [ ] **R-MS-9** — El PR actualiza `packages/<servicio>/service.json` si cambia puerto, esquema, perfil, capacidades, eventos, dependencias, SLO u owner.
- [ ] **R-MS-10** — El servicio cumple los módulos mínimos de su perfil (`edge/core/transactional/consumer/olap`).
- [ ] **R-MS-11** — `/health` (liveness) y `/ready` profundo (DB + RabbitMQ + `schema_version`, 503 y `checks` si falla alguno); `deploy.yml` espera `/ready` también en prod.
- [ ] **R-MS-12** — `PORT`, `EXPOSE` y `spec.port` coinciden; escucha en `0.0.0.0`; sin estado local.
- [ ] **R-MS-13** — `owner`, `lifecycle` y `slo` son reales y están alineados con `docs/slo.md`.
- [ ] **R-MS-14** — Eventos declarados, con un solo dueño, presentes en `src/`, consumidores idempotentes y outbox si publica.
- [ ] **R-MS-15** — `/metrics` con RED, logs JSON y `x-request-id` en HTTP y eventos.
- [ ] **R-MS-16** — Cero SQL contra esquemas ajenos; si hay deuda, está en el baseline y no crece.
- [ ] **R-AF-2** — `npm run baseline:guard` verde; ninguna entrada nueva de deuda.
- [ ] **R-AF-3** — No se editaron listas de servicios/CI a mano; la matriz se deriva del manifiesto.
- [ ] **R-AF-4** — `npm run architecture:check` verde; catálogo/matriz/deuda regenerados.
