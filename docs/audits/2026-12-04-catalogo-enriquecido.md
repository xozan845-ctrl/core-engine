# Catálogo enriquecido — precio y stock bajo demanda

- **Fecha:** 2026-12-04
- **Base:** `develop` @ `facfb73f` + rama `feat/catalog-read-model`.
- **Alcance:** `GET /api/v2/catalog/items` y `GET /api/v2/catalog/items/{id}`
  con `?enriquecido=true`.
- **Reglas:** R-C-1, R-DO-6, R-DO-10, R-MS-16, R-AR-2, R-COV-2.

## 1. Origen y adopción

La rama original nacía del commit de operaciones de vendedor y añadía el flag
sin tests, OpenAPI ni contrato de degradación. Se rebasó sobre `develop`
(que ya contiene ese commit) para que el PR nazca de la rama de integración
(R-PR-1).

## 2. Cambios aplicados

- `GET /catalog/items?enriquecido=true` compone `precio` (pricing) y `stock`
  (inventory) en cada item de la página.
- El listado usa **una sola llamada batch** a
  `POST /internal/items/precios` y una a `POST /internal/inventario/stock`;
  no hace N+1 contra pricing. El detalle usa las APIs internas de un item.
- Se corrigió la lectura del stock: el contrato interno devuelve `stock`, no
  `disponible`/`stock_fisico`. Sin este fix el stock siempre era 0.
- Si pricing o inventory no responden, `precio`/`stock` quedan en `null`; no se
  representa un precio desconocido como `0.00`.
- OpenAPI: parámetro `enriquecido` en listado y detalle, campos nullable y
  renombrado `ItemResponseDto`/`PaginaItemsResponseDto` a
  `CatalogoItemResponseDto`/`PaginaCatalogoItemsResponseDto` para evitar la
  colisión con pricing en el contrato agregado.
- El listado y el detalle siguen devolviendo el item sin `precio`/`stock`
  cuando no se envía el flag.

## 3. Verificación ejecutada

| Comando / suite | Resultado |
|---|---|
| `cargo test --locked --lib` (item-service) | ✅ 83 tests |
| `cargo test --locked --test http_catalog` | ✅ 2 tests |
| `cargo test --locked` (integración PostgreSQL) | CI, con `TEST_DATABASE_URL` |
| `cargo clippy --locked --all-targets -- -D warnings` | ✅ |
| `cargo fmt --check` | ✅ |
| `npm run swagger:export` | ✅ sin colisiones |
| `npm run rules:check` / `test:smoke` / `lint` | ✅ |
| `npm run architecture:check` / `baseline:guard` / `env:check` | ✅ |

Pruebas nuevas: lectura de precio individual y batch, stock con el campo
`stock`, degradación sin servicios y composición pura con `null` cuando falta
una proyección.

## 4. Pendiente

1. Confirmar con el frontend que `precio`/`stock` pueden ser `null`; si prefiere
   omitirlos, el contrato debe ajustarse.
2. Medir el coste del enriquecimiento en páginas de 100 items y, si crece,
   añadir caché corta por empresa o un límite de enriquecimiento.
3. Repetir la prueba en stage con pricing/inventory caídos para validar la
   degradación real.
4. El redeploy de producción de `v1.18.0` sigue pendiente; ver
   [`2026-12-04-drift-produccion.md`](./2026-12-04-drift-produccion.md).

## 5. Rollback

Sin migraciones. Revertir el commit y redesplegar; el flag deja de existir y
los endpoints vuelven al contrato anterior.
