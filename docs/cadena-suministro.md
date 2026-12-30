# Cadena de suministro — política de actualización trimestral y evidencia

Aplica a la cadena de suministro de Core Engine (`R-DS-7`, `R-CD-14`,
`R-CD-15` y [ADR-0079](./adr/0079-workspace-rust-y-cadena-suministro.md)).

## Controles permanentes

| Control | Implementación | Gate |
|---|---|---|
| Workspace Rust único | `Cargo.toml` raíz (`members = ["packages/*"]`), un solo `Cargo.lock`, `rust-version` heredada `1.94.1` | `delivery-supply-chain`, `microservices-ci-contract` |
| Dependencias alineadas | `jsonschema` sin features HTTP en `item-service`; path+versión de `idempotencia-http`; una sola versión de `reqwest` | `delivery-supply-chain` |
| Imágenes base inmutables | `FROM rust:1.94.1-bookworm@sha256:…` y `FROM debian:bookworm-slim@sha256:…` en los 15 servicios y plantilla; sin `apt-get upgrade` | `delivery-supply-chain`, Docker matrix |
| Actions inmutables | SHA de commit de 40 hex + comentario de versión en `.github/workflows/**` | `delivery-supply-chain` |
| Auditoría Rust | `cargo audit` + `cargo deny --all-features check advisories bans sources` sobre el `Cargo.lock` raíz | job `supply-chain` en CI (requerido por `build`) y `supply-chain.yml` semanal |
| Excepciones con caducidad | `scripts/config/cargo-audit-ignores.txt` con `expires=YYYY-MM-DD` (≤120 días), `owner`, `reason`, sincronizado con `deny.toml` | `npm run supply-chain:check` |
| Dependabot | 3 bloques raíz (`github-actions`, `npm` tooling, `cargo` workspace), sin restos NestJS, `target-branch: develop` | `delivery-supply-chain` |

## Diagnóstico P1-3 (reproducción 2026-12-30)

**Severidad:** riesgo **alto de cadena de suministro y gobernanza de
dependencias** (controles obsoletos, builds no reproducibles, imágenes/Actions
mutables y deuda normalizada sin caducidad), **sin explotación alta/crítica
confirmada en runtime**. Evidencia reproducida antes de la remediación:

| Hueco | Reproducción antes del fix |
|---|---|
| Lockfiles divergentes | 16 `Cargo.lock` (15 servicios + `idempotencia-http`), 562 entradas únicas con deriva: `reqwest 0.13.5` solo en `item-service` frente a `0.12.x`; `rust-version` 1.94.1 solo en `storage-service` (resto 1.89); `pin-project-lite 0.2.17` yanked |
| Excepciones sin caducidad | `cargo-audit-ignores.txt` con 26 IDs y sin fechas/owner; con los locks actuales solo 4 seguían siendo reales (los 22 restantes ya estaban corregidos o ausentes: jsonwebtoken 12, lettre 0.11.26, h2 0.4.20, rustls ≥0.23.46, rustls-webpki ≥0.103.16, etc.) |
| Auditoría Rust obsoleta | `cargo-audit 0.23.0` + `cargo-deny 0.22.3` sobre los locks: 4 advisories reales — `RUSTSEC-2026-0459` (`libsqlite3-sys 0.30.1`, media 6.8, opcional de `sqlx-sqlite` no compilado), `RUSTSEC-2023-0071` (`rsa 0.9.10`, media 5.9, opcional de `sqlx-mysql` no compilado), `RUSTSEC-2026-0543` (`chrono`) y `RUSTSEC-2026-0555` (`chrono-tz`), ambos unmaintained |
| Imágenes mutables | 32 `FROM` en 16 Dockerfiles/plantilla por tag sin digest; 15 Dockerfiles con `apt-get update && apt-get upgrade -y` en runtime |
| Actions mutables | 46 `uses:` en workflows por tag (`@v7`, `@v4`, `@stable`, `@v2`), solo Trivy estaba por SHA |
| Dependabot obsoleto | 15 bloques `cargo` por servicio + grupos de la etapa NestJS (`@nestjs/*`, `vitest`, `amqplib`, `@types/*`) + `target-branch` sin unificar |
| Tooling npm | `npm audit`: 1 moderate en `minimatch 11.0.13` (devDependency de ESLint) |

**Después:** workspace virtual con 1 `Cargo.lock` (472 dependencias externas +
16 miembros), `reqwest 0.12.28` único, `jsonschema` sin features HTTP, 4
excepciones con caducidad 2027-03-31, 0 `FROM` sin digest, 0 `apt-get upgrade`,
0 Actions por tag, Dependabot con 3 bloques raíz, `minimatch 11.0.31` y `npm
audit` en 0 vulnerabilidades; `cargo audit` y `cargo deny` verdes.

## Responsables y calendario

- **Owner:** equipo `platform` (revisión y aprobación de excepciones).
- **Revisión trimestral:** último día hábil de marzo, junio, septiembre y
  diciembre. Próximas revisiones: **2027-03-31**, **2027-06-30**,
  **2027-09-30**, **2027-12-31**.
- **Ventana máxima de una excepción:** 120 días; `npm run supply-chain:check`
  falla al vencer o si se intenta fijar una caducidad más lejana.
- **Auditoría automática:** `.github/workflows/supply-chain.yml` cada lunes
  04:00 UTC y `workflow_dispatch`; CI ejecuta el mismo gate en cada PR/push.

## Procedimiento de revisión trimestral (con evidencia)

1. **Cargo:** actualizar el `Cargo.lock` raíz (`cargo update` o PR de Dependabot
   agrupado), revisar avisos con `npm run supply-chain:check`,
   `npm run supply-chain:audit` y `npm run supply-chain:deny`. Eliminar
   excepciones ya corregidas y justificar las que sigan vigentes con nueva
   fecha (≤120 días) y `owner`.
2. **Imágenes base:** resolver los digests vigentes con
   `docker buildx imagetools inspect <imagen>:<tag> --format '{{.Manifest.Digest}}'`
   y actualizar a la vez todos los `Dockerfile` y la plantilla; verificar que
   todos compartan el mismo digest por imagen.
3. **Actions:** resolver el SHA de cada tag con
   `gh api repos/<owner>/<repo>/git/ref/tags/<tag>` (si es tag anidado,
   resolver el objeto tag) y actualizar el `@sha` y el comentario de versión;
   ninguna Action puede quedar por tag mayor/rama.
4. **npm tooling:** revisar `npm audit --audit-level=high` (hoy solo
   devDependencies de tooling) y actualizar el bloque npm de Dependabot si
   procede.
5. **Verificación:** `npm run supply-chain:check`, `npm run supply-chain:audit`,
   `npm run supply-chain:deny`, `npm run lint`, `npm run rules:check`,
   `npm run architecture:check`, `cargo fmt --check`, `cargo clippy --locked
   --all-targets -p <servicio> -- -D warnings` y `cargo test --locked -p
   <servicio>` (o CI completo en el PR).
6. **Registrar evidencia** en la tabla siguiente: fecha, revisor/owner, commit
   o PR, run de CI/Supply Chain, nº de advisories, excepciones y caducidad,
   versiones clave (`reqwest`, `jsonwebtoken`, `lettre`, `rustls`, etc.) y
   resultados de los comandos. Sin fila de evidencia la revisión no se
   considera cerrada.

Comandos de referencia:

```bash
npm run supply-chain:check
npm run supply-chain:audit
npm run supply-chain:deny
npm audit --audit-level=high
docker buildx imagetools inspect rust:1.94.1-bookworm --format '{{.Manifest.Digest}}'
docker buildx imagetools inspect debian:bookworm-slim --format '{{.Manifest.Digest}}'
```

## Evidencia de revisiones

| Fecha | Revisión / owner | Evidencia (PR/run) | Avisos y excepciones | Versiones / estado | Resultado |
|---|---|---|---|---|---|
| 2026-12-30 | Auditoría P1-3 / platform | PR `fix/supply-chain-deepseek` a `develop` (CI y Supply Chain registrados en el PR) | Antes: 26 IDs ignorados (22 obsoletos) en 16 locks; después: 4 excepciones reales con caducidad 2027-03-31 (medianas `RUSTSEC-2026-0459` libsqlite3-sys y `RUSTSEC-2023-0071` rsa, opcionales de sqlx no compiladas; `RUSTSEC-2026-0543`/`0555` chrono/chrono-tz sin mantenimiento) | Workspace único: 1 `Cargo.lock`, 488 entradas (472 dependencias externas + 16 crates del workspace), `reqwest 0.12.28` único, `rust-version 1.94.1` compartida; `jsonwebtoken 12.0.0`, `lettre 0.11.27`, `h2 0.4.21`, `rustls 0.23.49`, `pin-project-lite 0.2.19`, `minimatch 11.0.31`; 0 Actions por tag, 0 `FROM` sin digest, 0 `apt-get upgrade`; Dependabot con 3 bloques raíz | `supply-chain:check` ✅, `supply-chain:audit` ✅ (0 vulnerabilidades no ignoradas), `supply-chain:deny` ✅ (`advisories/bans/sources ok`); `npm audit --audit-level=high` ✅ (0 vulnerabilidades tras actualizar minimatch) |
