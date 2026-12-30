# ADR-0078 — Políticas del gateway por especificidad y contrato de roles con servicios

- **Fecha:** 2026-12-30
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0015](./0015-api-gateway-en-rust.md),
  [ADR-0005](./0005-api-keys-y-perimetro-externo.md),
  `docs/rules/gateway/01-auth.md` (R-GW-1, R-GW-3, R-GW-9),
  `docs/rules/data/02-seguridad.md` (R-DS-3)

## Contexto

La auditoría P1-1 detectó que `api-gateway/src/policy.rs` resolvía la política
con `iter().find(...)` (primera coincidencia) y que varias reglas específicas
quedaban sombreadas por reglas generales declaradas antes:

- `^/api/v2/catalog/items(/|$)` (7 roles) sombreaba a
  `^/api/v2/catalog/items/[^/]+/(precio|escalas|tarifas|cotizacion)(/|$)`
  (solo `super_admin`, `platform_admin`, `empresario`). El gateway dejaba pasar
  vendedor/coordinador/supervisor/operativo y era `pricing-service` quien
  rechazaba con 403; la política específica nunca se aplicaba.
- `^/api/v2/admin/` (2 roles) sombreaba a `^/api/v2/admin/devoluciones(/|$)`
  (3 roles en la tabla, aunque `orders-service` exige 2).
- Excepciones duplicadas (`comprador/(resenas|favoritos)`, `tienda/items/...`,
  `admin/resenas`, `negocios/plantillas`, `empresas/.../configuracion-pagos`,
  `packs/...`) quedaban inalcanzables.

Además, la tabla de roles del borde tenía deriva respecto a los servicios:

- `^/api/v2/comercio/` permitía 7 roles; `finance-service::ROLES_COMERCIO`
  define 4 (`super_admin`, `platform_admin`, `empresario`, `vendedor`).
- `^/api/v2/admin/(inventario|ubicaciones)` permitía `empresario` también en
  inventario; `inventory-service::ROLES_INVENTARIO_ADMIN` solo admite
  `super_admin`/`platform_admin` (ubicaciones sí usa `ROLES_INVENTARIO`).
- `^/api/v2/orders/[^/]+/devoluciones` omitía `super_admin`, que sí acepta el
  handler de `orders-service`.
- `^/api/v2/vendedores/tienda` permitía 5 roles; `stores-service` exige
  `ROLES_VENDEDOR` (`vendedor`, `empresario`).
- `market-intelligence-service::ROLES_ORDEN` tenía 4 roles frente a los 5 de
  `logistics-service`.

Se reprodujo con `packages/api-gateway/tests/matriz_roles.rs`: antes del fix
fallaban 4 pruebas —`catalog/items/abc/precio` devolvía 7 roles en lugar de
`ROLES_PRECIOS` (3), faltaba `super_admin` en devoluciones, `ROLES_ORDEN`
derivaba entre servicios y 9 políticas quedaban inalcanzables.

El impacto de seguridad está acotado por la defensa en profundidad de los
microservicios (los servicios validan roles/permisos/capacidades y rechazan los
roles extra), pero el borde no cumplía su propio contrato: permitía roles que
la política específica pretendía negar, denegaba roles legítimos en
`orders/{id}/devoluciones` y la tabla de roles del gateway no estaba alineada
con las constantes de los servicios.

## Decisión

1. **Selección por especificidad.** `encontrar_politica` evalúa todas las
   coincidencias de ruta+método y elige la de mayor `(literales_de_ruta,
   longitud_patrón)`; el índice solo desempata. Una regla específica ya no
   depende del orden del arreglo. `etiqueta_ruta` conserva la etiqueta de la
   política ganadora.
2. **Tabla de roles saneada y alineada.**
   - Se eliminan políticas duplicadas inalcanzables.
   - `catalog/items/.../{precio,escalas,tarifas,cotizacion}` vuelve a aplicar
     `ROLES_PRECIOS` (3 roles).
   - `comercio/*` usa `ROLES_COMERCIO` (4 roles).
   - `admin/inventario(/|$)` usa `ROLES_INVENTARIO_ADMIN` (2 roles) y
     `admin/ubicaciones(/|$)` usa `ROLES_INVENTARIO` (3 roles).
   - `admin/devoluciones` se alinea con `orders-service` (2 roles admin);
     `orders/{id}/devoluciones` incluye `super_admin`.
   - `vendedores/tienda$` POST usa `ROLES_VENDEDOR` (2 roles).
   - `market-intelligence-service::ROLES_ORDEN` se alinea con
     `logistics-service` (5 roles).
3. **Contrato de roles gateway ↔ servicios.** `tests/matriz_roles.rs` parsea
   las constantes `ROLES_*` de los `auth.rs` de los servicios (incluidos con
   `include_str!`) y verifica:
   - que `ROLES` canónico sea idéntico en gateway y servicios;
   - que las constantes compartidas (`ROLES_LOGISTICA`, `ROLES_ORDEN`,
     `ROLES_INVENTARIO_ADMIN`, `ROLES_AGENDA`) no deriven;
   - que una matriz de rutas representativas tenga exactamente el mismo
     conjunto de roles que la constante del servicio dueño;
   - que las familias donde el servicio añade permisos/capacidades se
     documenten como excepciones delegadas y el gateway sea al menos
     superconjunto del rol base;
   - que ninguna política explícita sea inalcanzable y que las reglas
     específicas (`catalog/items/.../precio`, `admin/devoluciones`,
     `orders/{id}/devoluciones`) no queden sombreadas.
   La suite de reglas `security-authz-matrix` comprueba además que
   `encontrar_politica` use especificidad y que el contrato exista.
4. **El gateway es borde, no autorización de negocio.** Se documenta en
   `docs/rules/gateway/01-auth.md` (nueva R-GW-9), README del gateway y
   principios de arquitectura: el gateway autentica y filtra por rol en el
   perímetro; permisos, capacidades, pertenencia y RLS se validan en cada
   microservicio, que nunca debe confiar solo en el gateway.

## Consecuencias

- Las reglas específicas del gateway son efectivas independientemente de su
  posición en la tabla; el test de contrato detecta sombreado y deriva de roles
  en CI (`Rust (api-gateway)` y `rules:check`).
- `pricing`, `comercio`, inventario admin, devoluciones y tienda de vendedor
  aplican el mismo conjunto base que el servicio dueño; las excepciones con
  permisos/capacidades quedan explícitamente documentadas y contrastadas.
- Sin cambios de esquema, eventos ni contratos HTTP; no requiere migraciones.

## Criterios de aceptación

- `cargo test --locked --test matriz_roles` en `api-gateway` pasa (incluye
  detección de sombreado, contrato de constantes `ROLES_*` y excepciones).
- `cargo test --locked`, `cargo fmt --check` y
  `cargo clippy --locked --all-targets -- -D warnings` en `api-gateway` y
  `market-intelligence-service` en verde.
- `node scripts/cli.mjs rules --only security-authz-matrix --mode repo` y
  `rules:check` en verde.
