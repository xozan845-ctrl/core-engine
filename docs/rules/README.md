# rules/ — Reglas del proyecto (punto fijo)

Este directorio define las reglas **permanentes** del proyecto: el punto fijo al que
no se desvía ninguna decisión técnica. Las reglas no cambian por conveniencia de un
PR; cambian por decisión explícita y quedan registradas aquí.

## Estructura

```
rules/
├── README.md           ← este índice: áreas, estado, convenciones globales
│
├── architecture/       ✅ activa (sin auditar) — estilo arquitectónico, nomenclatura y fitness functions (R-AR/R-NC/R-AF)
├── microservice/       ✅ activa (sin auditar) — estructura, contrato de servicio y excepción OLAP (R-MS/R-MI)
├── gateway/            ✅ activa (sin auditar) — perímetro, JWT y contrato externo (R-GW)
├── data/               ✅ activa (sin auditar) — integridad y seguridad de los datos (R-DI/R-DS)
├── db/                 ✅ activa (sin auditar) — Postgres y Supabase (R-DB/R-SB)
├── observability/      ✅ activa (sin auditar) — logs/trazas y métricas/alertas (R-OB/R-TM)
│
├── test/               ✅ activa — reglas de testing (R-U/R-I/R-E/R-C/…/R-QA)
├── git/                ✅ activa (sin auditar) — flujo git y entornos (R-GA/R-GC/R-GP/R-PR/R-GE)
├── ci/                 ✅ activa (sin auditar) — integración (R-CI/R-EN)
├── cd/                 ✅ activa (nueva) — despliegue continuo en Dockploy (R-CD)
├── ai/                 ✅ activa (nueva) — contribuciones de IA (R-IA)
├── documentation/      ✅ activa (nueva) — estándares de documentación (R-DO)
│
└── _meta/              ⚠️ documentos DERIVADOS — nunca normativos
    ├── CHECKLIST.md        herramienta de revisión de PR
    ├── AUDIT.md            snapshot del estado (se reescribe por auditoría)
    └── AUDIT-HISTORY.md    log append-only de auditorías (procedencia: proyecto origen + Core Engine)
```

**Regla de estructura (la más importante de esta carpeta):**

> Un **área** (`architecture/`, `data/`, `db/`, `gateway/`, `microservice/`,
> `observability/`, `test/`, `git/`, `ci/`, `cd/`) solo contiene `README.md` +
> archivos de reglas `NN-tema.md`. Todo documento derivado (audit, checklist,
> log, estado) vive en `_meta/` y jamás dentro de un área.

## Áreas

| Área | Estado | Índice | Contenido |
|---|---|---|---|
| `architecture/` | ✅ **activa** (sin auditar) | [`architecture/README.md`](./architecture/README.md) | Arquitectura: CQRS/Event Sourcing por dominio, coreografía, outbox, DLQ, autonomía, caché TTL; naming de archivos/clases/tablas/commits; fitness functions, baseline de deuda y ADR (IDs `R-AR/R-NC/R-AF`) |
| `microservice/` | ✅ **activa** (sin auditar) | [`microservice/README.md`](./microservice/README.md) | Estructura de crates Rust (capas `http/` y dominio, DI por `AppState`, DTOs, fail-fast, shutdown, división de módulos, README por paquete), **manifiesto `service.json`, perfiles, `/health` vs `/ready` y propiedad de datos** (IDs `R-MS/R-MI`) |
| `gateway/` | ✅ **activa** (sin auditar) | [`gateway/README.md`](./gateway/README.md) | API Gateway: single entry point, edge offloading, JWT + scrub de headers, TTLs, errores normalizados (ADR-06), versionamiento, roles y scopes de API keys con auditoría (IDs `R-GW`) |
| `data/` | ✅ **activa** (sin auditar) | [`data/README.md`](./data/README.md) | Integridad (centavos, stock atómico, estados, idempotencia, partida doble) y seguridad (secretos, PII, DTOs, rate limiting compartido, `npm audit`, `cargo audit`/`cargo deny`) (IDs `R-DI/R-DS`) |
| `db/` | ✅ **activa** (sin auditar) | [`db/README.md`](./db/README.md) | Postgres: schema-per-service, RLS, transacciones, índices, soft delete, migraciones; Supabase: paridad, Auth, secretos (IDs `R-DB/R-SB`) |
| `observability/` | ✅ **activa** (sin auditar) | [`observability/README.md`](./observability/README.md) | Logs JSON + `x-request-id`; métricas Prometheus, labels RED, dashboards as code, alertas (IDs `R-OB/R-TM`) |
| `test/` | ✅ **activa** ⚠️ snapshot heredado | [`test/README.md`](./test/README.md) | Reglas de testing: unit, integración, E2E, contrato, robustez, cobertura, QA gates (IDs `R-U/R-I/R-E/R-C/…/R-QA`) |
| `git/` | ✅ **activa** (sin auditar) | [`git/README.md`](./git/README.md) | Flujo git profesional: `git add`, `git commit -m`, `git push`, `gh pr` y el modelo de tres entornos (`develop` → `staging` → `main`, hotfix) (IDs `R-GA/R-GC/R-GP/R-PR/R-GE`) |
| `ci/` | ✅ **activa** (sin auditar) | [`ci/README.md`](./ci/README.md) | CI: gatillos push/PR (incluye `staging`), entorno, evidencia (IDs `R-CI/R-EN`) |
| `cd/` | ✅ **activa** (2026-10-01) | [`cd/README.md`](./cd/README.md) | Deploy continuo en Dockploy: un proyecto con environments `staging`/`produccion` (desarrollo local, R-CD-9), artefactos de release, gate de producción, smoke y rollback, higiene de imagen, cadena de suministro reproducible y operación/DR/resiliencia verificable (IDs `R-CD` 1–16, venidas de `ci/03`) |
| `ai/` | ✅ **activa** (nueva) | [`ai/README.md`](./ai/README.md) | Reglas obligatorias para IAs: contexto, atomicidad, uso correcto de tools y estricto apego al workflow (IDs `R-IA`) |
| `documentation/` | ✅ **activa** (nueva) | [`documentation/README.md`](./documentation/README.md) | Reglas sobre documentación como código: READMEs, ADRs, variables de entorno, contrato OpenAPI y taxonomía de superficies (IDs `R-DO`) |
| `_meta/` | ⚠️ **no normativo** | [`_meta/README.md`](./_meta/README.md) | Derivados: checklist, snapshots de auditoría, histórico |

## Convenciones globales (aplican a todas las áreas)

1. **Archivos:** `README.md` (índice del área + mapa de IDs + pendientes) y reglas en
   archivos `NN-tema.md` con título `# NN — Tema`. Nunca más de un tema por archivo.
2. **IDs de regla:** `R-<SUFIXO>-<n>` secuencial e incremental, un sufijo por archivo,
   un archivo por área temática. Gates de CI: `G-<n>`. Un ID = una regla, para siempre
   (nunca renumerar ni reutilizar).
3. **Formato de regla:** tabla `| ID | Regla |`, redacción en imperativo y verificable
   en un PR. Si no se puede comprobar, no es una regla.
4. **Referencias:** siempre por ID completo (`R-U-17`), nunca por número suelto. Las
   referencias entre áreas incluyen la ruta (`R-AR-2` en `../architecture/01-arquitectura.md`).
5. **Regla ≠ estado:** la regla dice *qué*; `_meta/AUDIT.md` dice *qué tan cumplida está*.
   En cada auditoría se reescribe el snapshot y se agrega una entrada al histórico.
6. **Referencias cruzadas:** `grep -rn "R-XX-n" docs/rules/` antes de renombrar/eliminar.

El área `test/` es el ejemplo canónico al que apuntan las demás.

## Origen de esta reestructuración

- Las áreas `architecture/ data/ db/ gateway/ microservice/ observability/` nacieron
  de las "Reglas Doradas" que vivían sueltas en la raíz (heredadas de otro proyecto)
  y se convirtieron al formato `| ID | Regla |` con IDs propios al reorganizarse.
- Las herencias de `test/01..05` y del README raíz se sustituyeron por la realidad
  de este repo (Rust, `cargo`, `sqlx`, `axum`) en la Etapa 5 del plan, y las reglas
  de estructura/nomenclatura se reescribieron al conmutar todos los servicios.
- **Modelo CD de tres entornos (2026-10-01):** `R-CD-*` se trasladaron de
  `ci/03-deploy.md` a la nueva área [`cd/`](./cd/README.md) (mismas IDs, nunca
  se renumeran) y se añadieron `R-CD-9..13` (entornos Dockploy, gate, smoke,
  rollback) + `R-GE-*` en [`git/00-entornos.md`](./git/00-entornos.md); `R-CI-1`
  se enmendó para incluir `staging` en los gatillos (`ci.yml`). La decisión
  queda registrada en [`../decisiones.md`](../decisiones.md) como ADR-12.
- **Operación, DR y resiliencia (2026-12-30):** se añadió `R-CD-16`
  ([`cd/05-operacion-dr-y-resiliencia.md`](./cd/05-operacion-dr-y-resiliencia.md)),
  se actualizó `R-MS-11` (readiness profundo) y `R-DS-6` (estado compartido),
  con ADR-0081 y ADR-0082.
- **Cadena de suministro reproducible (2026-12-30):** se añadió `R-CD-15`
  ([`cd/04-cadena-suministro.md`](./cd/04-cadena-suministro.md)), se enmendó
  `R-CD-14` y `R-DS-7`, y se pasó a un workspace Rust virtual con un único
  `Cargo.lock`, imágenes/Actions fijadas por digest/SHA, excepciones de
  advisories con caducidad y auditoría semanal. Decisión:
  [ADR-0079](../adr/0079-workspace-rust-y-cadena-suministro.md).
- **Contrato de servicio y fitness functions (2026-11-24):** se añadieron
  `R-MS-9..16` ([`microservice/03-contrato-servicio.md`](./microservice/03-contrato-servicio.md))
  y `R-AF-1..5` ([`architecture/03-conformidad.md`](./architecture/03-conformidad.md)).
  El inventario de servicios, puertos y matriz de CI se deriva de
  `packages/<servicio>/service.json`; la deuda arquitectónica se congela en
  `scripts/config/architecture-baseline.json`. Decisión: [ADR-0050](../adr/0050-contrato-servicio-y-fitness-functions.md).
