# 04 — Cadena de suministro reproducible (`R-CD-15`)

Reglas para que el código y las imágenes que se construyen en CI sean
reproducibles, auditables y con deuda de dependencias explícita y caducable.
Complementa [`03-imagen.md`](./03-imagen.md) (`R-CD-14`) y
[`../data/02-seguridad.md`](../data/02-seguridad.md) (`R-DS-7`).

| ID | Regla |
|---|---|
| R-CD-15 | **Cadena de suministro reproducible y con caducidad**: (a) las imágenes base de build y runtime de todos los `Dockerfile` (y la plantilla) se fijan por digest `@sha256:` y el runtime no ejecuta `apt-get upgrade`; (b) toda Action externa de `.github/workflows/**` se fija por SHA de commit de 40 hex (con comentario de versión), nunca por tag mayor o rama; (c) todos los crates Rust viven en un workspace virtual en la raíz con un único `Cargo.lock`, `rust-version` heredada de `[workspace.package]` y Dockerfiles/CI compilan por paquete con `--locked`; (d) `.github/dependabot.yml` no conserva grupos de la etapa NestJS y tiene un único bloque `cargo` en la raíz apuntando a `develop`; (e) cada excepción de `cargo audit`/`cargo deny` en `scripts/config/cargo-audit-ignores.txt` declara `expires=YYYY-MM-DD` (máximo 120 días), `owner` y `reason`, y `deny.toml` coincide con los IDs vigentes; (f) CI ejecuta el gate `supply-chain` (`cargo audit` + `cargo deny` + política) y `.github/workflows/supply-chain.yml` lo repite semanalmente; (g) la política de actualización trimestral, el calendario y la evidencia de cada revisión se registran en [`../../cadena-suministro.md`](../../cadena-suministro.md). La suite `delivery-supply-chain` verifica los invariantes estáticos y la caducidad. |
