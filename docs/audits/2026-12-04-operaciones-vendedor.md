# Operaciones de vendedor — cotizaciones y ventas

- **Fecha:** 2026-12-04
- **Base:** `develop` @ `2e774e08` + rama `feat/vertical-operations`.
- **Alcance:** endpoints `POST /api/v2/orders/cotizaciones` y
  `POST /api/v2/orders/vendedor`; cambio de estado de orden para vendedor.
- **Reglas:** R-C-1, R-DO-6, R-DO-10, R-GW-1/R-GW-3, R-DI-3, R-MS-16.

## 1. Origen y adopción

La rama original nacía de `main` (`v1.17.0`) con un único commit y sin tests,
OpenAPI ni IDs de regla. Se rebasó sobre `develop` para que el PR siga el flujo
`develop → staging → main` (R-PR-1) y se completó lo que faltaba para que el
cambio fuese entregable:

- El commit original añadía también una ruta pública
  `PATCH /api/v2/orders/{id}/estado` en `orders-service`. **Se retiró**: el
  gateway ya enruta esa ruta a `logistics-service`, que valida el subconjunto de
  estados operativos, el tenant y la prueba de entrega, y llama a
  `/internal/orders/{id}/transicion`.
- Se habilitó el rol `vendedor` en la ruta de logística con una comprobación de
  propiedad: solo puede avanzar órdenes con líneas suyas.
- Se forzó el tipo de orden en cada endpoint (`cotizacion` y `compra`) para que
  el cliente no pueda convertir una ruta en otra.
- Se restringió la venta al tenant del actor y, para `vendedor`, a sus propias
  ofertas; se rechaza una oferta de otra empresa antes de reservar stock.
- El comprador efectivo de una venta de vendedor es la parte indicada
  (`cliente_parte_id`), no el vendedor autenticado.
- Se eliminó el evento de outbox `cambio_estado` que emitía el handler
  duplicado; la transición ya emite `order.status.updated` con el motivo.

## 2. Diseño aplicado

- `POST /orders/cotizaciones` (empresario/vendedor):
  - exige `cliente_parte_id` y `items`;
  - exige la capacidad `cotizaciones` del tenant;
  - crea una orden `tipo_orden=cotizacion` con el comprador en la parte.
- `POST /orders/vendedor` (empresario/vendedor):
  - crea una orden `tipo_orden=compra` (aunque el cuerpo envíe otro tipo);
  - el vendedor solo puede usar ofertas cuyo `vendedor_id` sea el suyo;
  - el empresario puede usar cualquier oferta de su empresa.
- `PATCH /orders/{id}/estado` (logística, empresario, vendedor, admin):
  - sigue viviendo en `logistics-service`, que solo acepta
    `en_preparacion`, `enviada`, `entregada`, `cancelada` y `devuelta`;
  - `entregada` sigue exigiendo POD cuando la empresa lo requiere;
  - un vendedor debe tener al menos una línea de la orden.
- `ComandoCrear` incorpora restricciones internas (`empresa_esperada`,
  `vendedor_esperado`, `comprador_id`) que no se deserializan del request
  público y se validan en `Checkout::ejecutar` tras resolver las ofertas.

## 3. Verificación ejecutada

| Comando / suite | Resultado |
|---|---|
| `cargo test --locked` (orders-service) | ✅ 139 unitarios + 60 de integración |
| `cargo test --locked` (logistics-service) | ✅ 58 unitarios + 7 de integración |
| `cargo clippy --locked --all-targets -- -D warnings` (ambos) | ✅ |
| `cargo fmt --check` (ambos) | ✅ |
| `npm run swagger:export` | ✅ 30 specs; 393 rutas públicas |
| `npm run architecture:check` / `baseline:guard` | ✅ |
| `npm run rules:check` | ✅ |
| CI con `TEST_DATABASE_URL` | pendiente de ejecutar en el PR |

Pruebas nuevas:

- `orders-service`: rol denegado para comprador en ambas rutas; validación de
  cotización sin parte; venta forzada a compra; restricción de tenant y de
  vendedor; comprador efectivo distinto del actor.
- `logistics-service`: el rol `vendedor` está permitido y solo puede avanzar
  órdenes con líneas propias.

## 4. Pendiente

1. **Parte → usuario:** `cliente_parte_id` es una parte de `identity.partes`,
   no un usuario. Una cotización creada por un vendedor no puede aceptarse con
   el flujo actual de comprador (`comprador_id == usuario`) salvo que la parte
   coincida con el usuario. Definir el mapeo o un `comprador_usuario_id`
   explícito en una iteración posterior.
2. **Notificaciones al comprador:** con la parte como `comprador_id`, identity
   no encuentra un usuario y no se envía correo de comprador; es preferible a
   notificar al vendedor, pero falta el mapeo para el comprador real.
3. Añadir una prueba HTTP de logística con una orden real y un vendedor ajeno
   (la prueba unitaria cubre el filtro).
4. Redeploy de producción pendiente de `v1.17.0` (ver
   [`2026-12-04-drift-produccion.md`](./2026-12-04-drift-produccion.md)).

## 5. Rollback

Sin migraciones. Revertir los commits y redesplegar. Las rutas nuevas y el rol
`vendedor` en logística desaparecen; el resto de rutas no cambia.
