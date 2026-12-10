# Venta de empresa y finanzas para empresario

- **Fecha:** 2026-12-10
- **Base:** `develop` @ `9a2a8c73` + este PR.
- **Alcance:** `POST /api/v2/orders/empresa`, oferta activa por empresa en
  `stores`, finanzas para empresario y bump de `serde_json`.
- **Reglas:** R-PS-04, R-DO-6, R-DO-10, R-GW-1, R-GW-3, R-DI-1, R-SE-1.

## 1. Cambios de `develop` adoptados

| Commit | Cambio |
|---|---|
| `68e803e5` | `serde_json` 1.0.157 en los lockfiles (RUSTSEC-2026-0649/0650/0659). |
| `fb84f9f5` | `empresario` en `ROLES_FINANZAS` y en la política del gateway para `/finanzas/*`. |
| `552796df` | `POST /orders/empresa` con items `{item_id, cantidad}`, oferta activa por empresa en `stores` y descuento manual global. |
| `9a2a8c73` | Prueba PostgreSQL de `activa_de_empresa_por_item`. |

## 2. Cierre antes de promover

Al revisar el delta se corrigieron dos huecos para cumplir el contrato:

- **OpenAPI:** se documentó `POST /api/v2/orders/empresa` (request
  `VentaEmpresaRequest`, respuesta `OrderViewResponseDto`) y
  `GET /internal/ofertas/producto/{productoId}/empresa/{empresaId}/activa` en
  el contrato interno de `stores`.
- **Borde:** la política del gateway separó `GET /orders/empresa`
  (`super_admin`, `empresario`, `admin`) de `POST` (solo `empresario`), que es
  lo que aplica el handler. Antes el gateway dejaba pasar a admin/super_admin
  y el servicio los rechazaba, con una inconsistencia de contrato.
- **Prueba de dinero:** se añadió `debe_aplicar_el_descuento_manual_global`
  (20.000 → 18.000 centavos con 10 % y descuento de línea 2.000).

El descuento se aplica antes de impuestos y sobre el neto de cada línea; la
misma `descuento_cents` alimenta `calcular_impuestos`, por lo que la base
impositiva y el total quedan consistentes. El descuento queda limitado a
0–100 y al disponible de cada línea.

## 3. Verificación

| Comando / suite | Resultado |
|---|---|
| CI de `develop` (`9a2a8c73`) | ✅ run [`48399682329`](https://github.com/xozan845-ctrl/core-engine/actions/runs/48399682329) |
| `cargo test --locked` (api-gateway) | ✅ política GET/POST de empresa |
| `cargo test --locked --lib` + `--test http_pedidos` (orders) | ✅ |
| `cargo test --locked` (orders, PostgreSQL) | CI, con `TEST_DATABASE_URL` |
| `cargo clippy --locked --all-targets -- -D warnings` / `cargo fmt --check` | ✅ |
| `npm run swagger:export` | ✅ 534 operaciones públicas, 79 internas |
| `npm run rules:check` / `test:smoke` / `lint` | ✅ |
| `npm run architecture:check` / `baseline:guard` / `env:check` | ✅ |

## 4. Pendiente operativo

- Producción sigue sirviendo una imagen de stage (`stage-6f791fd7`), no
  `:prod`/`v1.19.0`. Hay que redesplegar el environment `produccion` en
  Dockploy con `docker-compose.yml` y verificar `/version`, `/ready` y
  `npm run prod:drift`.
- Configurar `SMOKE_ADMIN_EMAIL`/`SMOKE_ADMIN_PASSWORD` en `prod`.
- Confirmar recarga de `alerts.yml` en Prometheus.

## 5. Rollback

Sin migraciones. Revertir los commits y redesplegar; las rutas nuevas y los
roles añadidos desaparecen.
