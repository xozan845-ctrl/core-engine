# ADR-0079 — Workspace Rust único y cadena de suministro reproducible

- **Fecha:** 2026-12-30
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0013](./0013-orders-service-en-rust.md),
  [ADR-0054](./0054-rls-obligatorio.md)

## Contexto

La migración a Rust dejó 16 `Cargo.lock` independientes (15 servicios y la
crate compartida `idempotencia-http`). La resolución derivó entre servicios:
`item-service` introducía `reqwest 0.13.5` por las features por defecto de
`jsonschema` mientras el resto usaba `0.12.28`; solo `storage-service` declaraba
`rust-version = "1.94.1"` frente a `1.89`; Dependabot abría una actualización
semanal por cada lockfile. Además:

- `scripts/config/cargo-audit-ignores.txt` acumulaba 26 IDs de advisories sin
  caducidad ni justificación por entrada; la mayoría ya no aplicaban a las
  versiones actuales (jsonwebtoken 12, lettre 0.11.26, h2 0.4.20, rustls
  0.23.46/49, rustls-webpki 0.103.16/17), pero ocultaban la deuda real y no
  forzaban revisión.
- Los Dockerfiles usaban `FROM rust:1.94.1-bookworm` y
  `FROM debian:bookworm-slim` por tag mutable y ejecutaban `apt-get update &&
  apt-get upgrade -y` en runtime.
- Los workflows fijaban Actions por tag mayor (`actions/checkout@v7`,
  `setup-node@v7`, `docker/build-push-action@v7`, etc.), salvo Trivy.
- `.github/dependabot.yml` conservaba grupos de la etapa NestJS (`@nestjs/*`,
  `vitest`, `amqplib`, `@types/*`) y 15 bloques Cargo por servicio.

## Decisión

1. **Workspace virtual único.** La raíz contiene `Cargo.toml` con
   `[workspace] members = ["packages/*"]`, `resolver = "2"` y
   `[workspace.package] rust-version = "1.94.1"`. Todos los `Cargo.toml`
   heredan `rust-version.workspace = true`; se retiran los `Cargo.lock` por
   servicio y se versiona un único `Cargo.lock` en la raíz.
2. **Alineación de dependencias.** `item-service` usa `jsonschema` con
   `default-features = false` (solo validación local, sin `resolve-http`), con
   lo que desaparece la segunda versión de `reqwest`; la crate compartida
   declara versión + path en los cinco servicios que la consumen.
3. **Dockerfiles reproducibles.** Todas las imágenes fijan las bases por
   digest (`rust:1.94.1-bookworm@sha256:…` y
   `debian:bookworm-slim@sha256:…`), eliminan `apt-get upgrade` del runtime y
   compilan con `cargo build --release --locked -p <servicio>` copiando el
   `Cargo.toml`/`Cargo.lock` raíz y los manifiestos de los miembros del
   workspace. El binario se copia desde `/repo/target/release/<servicio>`.
4. **Actions por SHA.** Todas las Actions externas de `.github/workflows/**`
   se fijan por SHA de commit de 40 hex con un comentario de la versión
   (`# v7`, `# stable`, etc.). La toolchain de CI se fija en `1.94.1`, alineada
   con `rust-version` y la imagen de build.
5. **Auditoría y excepciones caducables.** `scripts/config/cargo-audit-ignores.txt`
   usa el formato `<ID> | expires=YYYY-MM-DD | owner=<equipo> | reason=<texto>`
   (máximo 120 días). `scripts/tools/cargo-audit-policy.mjs` valida IDs,
   fechas, duplicados y la sincronía exacta con `deny.toml` (cargo-deny).
   `cargo audit` y `cargo deny --all-features check advisories bans sources`
   corren en el job `supply-chain` de CI (requerido por `build`) y en
   `.github/workflows/supply-chain.yml` semanalmente. La deuda actual se reduce
   de 26 IDs a 4 excepciones reales (2 vulnerabilidades medias en dependencias
   opcionales de sqlx no compiladas y 2 avisos de mantenimiento de
   chrono/chrono-tz).
6. **Dependabot limpio.** Se eliminan los grupos/ignore de NestJS y los 15
   bloques Cargo; quedan tres bloques en la raíz (`github-actions`, `npm` de
   tooling y `cargo` del workspace), todos con `target-branch: develop`.
7. **Política trimestral.** [`docs/cadena-suministro.md`](../cadena-suministro.md)
   define responsables, calendario trimestral, procedimiento de actualización y
   una tabla de evidencia por revisión.

## Consecuencias

- **Positivas:** una sola resolución de dependencias y una sola auditoría;
  Dependabot pasa de 15 PRs semanales a uno; `reqwest` y `rust-version` quedan
  alineados; builds reproducibles por digest/SHA y sin parcheo no determinista;
  las excepciones de advisories caducan y no se acumulan silenciosamente.
- **Negativas / coste:** los Dockerfiles copian los manifiestos de todos los
  miembros del workspace para `--locked` (cache de dependencias ligeramente más
  sensible a cambios de manifiestos); `cargo deny` reporta avisos
  `advisory-not-detected` para las dos excepciones de crates opcionales que no
  están en el grafo activo (no falla); las actualizaciones de imágenes base y
  Actions requieren PR trimestral/semanal con revisión de digests/SHA.
- **Operación:** CI y el workflow periódico usan la misma política y los mismos
  comandos (`npm run supply-chain:check|audit|deny`); un aviso nuevo o una
  excepción vencida bloquean el merge/deploy.
- **Compatibilidad:** los comandos locales siguen funcionando desde cada
  `packages/<servicio>` o desde la raíz; el único cambio es que `cargo` usa el
  `Cargo.lock` raíz.

## Criterios de aceptación

- Existe un único `Cargo.lock` raíz y ningún `packages/*/Cargo.lock`.
- Todos los `Cargo.toml` heredan `rust-version.workspace = true` (`1.94.1`).
- El `Cargo.lock` tiene una sola versión de `reqwest` (0.12.28).
- Todos los `FROM` de los 16 Dockerfiles/plantilla usan digest y ningún
  Dockerfile contiene `apt-get upgrade`.
- Ninguna Action externa de los workflows usa tag/rama en lugar de SHA de 40
  hex.
- `npm run supply-chain:check`, `npm run supply-chain:audit` y
  `npm run supply-chain:deny` pasan en local y en CI; `supply-chain.yml` está
  programado semanalmente.
- La suite `delivery-supply-chain` está en el manifiesto y en verde.
- `docs/cadena-suministro.md` contiene calendario trimestral y evidencia de la
  revisión vigente.
