# ADR-0060: retiro de `scheduling-service` y del tipo de orden `reserva`

- **Fecha**: 2026-12-21
- **Estado**: Aceptado
- **Ámbito**: `api-gateway`, `orders-service`, `identity`, base de datos
  `orders`/`scheduling`, CI/CD, contratos OpenAPI y documentación
- **Referencias**: [ADR-0059](./0059-alcance-verticales-retail-flota.md),
  [ADR-0001](./0001-plataforma-multi-vertical.md),
  [ADR-0004](./0004-scheduling-service-en-rust.md),
  [plan de refactorización](../plan-verticales-retail-flota.md) (fase 5.3)

## Contexto

[ADR-0059](./0059-alcance-verticales-retail-flota.md) limitó la plataforma a
las verticales `retail` y `flota` y retiró del catálogo activo las capacidades
`historia_clinica`, `recetas` y `agenda_recursos`. `scheduling-service` era la
autoridad de recursos reservables, disponibilidad, citas y recordatorios; su
único consumidor de dominio era `orders-service` para el flujo
`tipo_orden='reserva'` con `fulfillment='onsite'`.

No existe un caso de uso confirmado de agenda para `flota` ni para `retail`, y
mantener el servicio obliga a conservar código, esquema, contratos, imágenes,
readiness y matrices de CI para una capacidad que ya no se ofrece. La decisión
D4 de ADR-0059 dejó el retiro condicionado a confirmar que no había caso de
flota; no lo hay.

## Decisión

### 1. Retirar `scheduling-service` de la plataforma activa

- Se elimina `packages/scheduling-service/` (código, Dockerfile, manifiesto,
  tests y README) y su contrato `docs/openapi/scheduling-service/`.
- Se retira de los composes `dev`/`stage`/`prod`, de las matrices de
  `release.yml`, `promote.yml` y `stage-images.yml`, de Dependabot, de
  Prometheus y de la configuración, proxy, políticas y readiness del
  `api-gateway`.
- Se retira del cliente interno, la configuración y el checkout de
  `orders-service`; `pricing-service` conserva su cotización por fechas como
  API independiente.
- El catálogo de arquitectura y la matriz de eventos se regeneran desde los
  `service.json` vigentes (15 servicios desplegables).

### 2. Política de datos de `scheduling`

Las tablas y datos históricos del esquema `scheduling` (`recursos`,
`disponibilidad`, `bloqueos`, `citas`, `recordatorios`, `outbox`) **no se
eliminan** en esta fase. Se conservan las migraciones históricas y sus
políticas RLS para auditoría/exportación y para que un restore de backups
antiguos siga siendo válido. Cualquier limpieza dura futura exige backup
verificado, comprobación de cero referencias y una ADR nueva (R-CD-5).

### 3. Tipo de orden `reserva`: retirado del catálogo activo

- Una migración incremental nueva (`20261221_05_retiro_scheduling_reserva.sql`)
  inactiva `orders.tipos_orden.reserva` (`activo=false`) y añade una guarda que
  impide crearlo o reactivarlo. Se conservan la fila, sus transiciones y las
  órdenes históricas.
- Las altas nuevas de `tipo_orden='reserva'` fallan cerrado con
  `TIPO_ORDEN_INVALIDO` (HTTP 400). El checkout deja de exigir
  `cliente_parte_id`, `recurso_id`, fechas ISO, cantidad 1 o disponibilidad
  para órdenes de ese tipo porque ya no puede crearse.
- Las transiciones de órdenes históricas siguen funcionando contra la matriz
  guardada en `orders.transiciones_orden`, aunque el tipo esté inactivo para
  altas nuevas.
- El contrato público de creación de órdenes deja de aceptar `reserva`; las
  respuestas y la proyección histórica mantienen el valor para órdenes ya
  creadas.

### 4. `fulfillment='onsite'`: se conserva sin agenda

`onsite` y la capacidad `fulfillment_onsite` **se mantienen activos**: son un
modelo de entrega/prestación en el lugar del cliente útil para servicios y
para `flota` (que ya lo tiene sembrado como capacidad de su vertical), y no
dependen de que exista agenda. Su validación en checkout sigue exigiendo la
capacidad activa del tenant, pero ya no está acoplada a `reserva` ni a
`scheduling-service`. Los datos históricos de `fulfillment_onsite` no se
modifican.

### 5. Contrato de errores y rutas

- `GET/POST /api/v2/scheduling/**`: la ruta deja de existir en el proxy, la
  política y OpenAPI; cae en el deny-by-default del gateway.
- `POST /api/v2/orders` con `tipo_orden='reserva'`: rechazo de validación
  (HTTP 400, `VALIDACION`; la capa de dominio responde `TIPO_ORDEN_INVALIDO`).
- `POST /api/v2/admin/tipos-orden` o `PATCH /api/v2/admin/tipos-orden/reserva`
  con `activo=true`: rechazo `TIPO_ORDEN_NO_SOPORTADO` en la guarda de BD.
- No se eliminan las rutas de `orders-service` ni los datos de órdenes
  históricas.

## Consecuencias

### Positivas

- Se elimina un servicio completo de la superficie operativa, imágenes,
  readiness, CI y mantenimiento de contrato.
- El alcance de la plataforma queda coherente con ADR-0059: `retail`/`flota`
  sin agenda clínica ni recursos reservables.
- Los datos históricos de agenda y las órdenes `reserva` se preservan sin
  romper replays ni transiciones de órdenes existentes.

### Negativas / costes

- `scheduling` permanece como esquema histórico sin servicio dueño hasta una
  eventual limpieza con ADR y backup.
- Cualquier necesidad futura de agenda requiere una ADR nueva, nueva
  migración de allowlist y reconstrucción del servicio o de su capacidad.
- Los clientes que llamaban a `/api/v2/scheduling/**` recibirán error de ruta
  inexistente/denegada y los que creen órdenes `reserva` recibirán 400.

### Neutras

- `fulfillment='onsite'` y `fulfillment_onsite` siguen vigentes para
  `flota` y servicios sin agenda.
- Las migraciones históricas que crean `scheduling` y siembran `reserva`
  permanecen sin editar (R-DB-6).

## Criterios de aceptación

1. No existe `packages/scheduling-service/` ni
   `docs/openapi/scheduling-service/`; `SERVICES` derivado de `service.json`
   contiene 15 servicios y los workflows de release/promote/stage-images,
   composes y `api-gateway` están alineados.
2. `orders.tipos_orden.reserva` está inactivo y una guarda de BD rechaza su
   creación/reactivación; las transiciones históricas se conservan.
3. `POST /api/v2/orders` rechaza `tipo_orden='reserva'` y el checkout ya no
   consulta `scheduling-service`; `upsert` de `onsite` sigue funcionando con
   la capacidad `fulfillment_onsite`.
4. `fulfillment_onsite` y los datos/tablas de `scheduling` permanecen sin
   cambios destructivos; no se editan migraciones históricas.
5. `npm run test:integration`, `npm run rules:check`,
   `npm run architecture:check`, `npm run swagger:export` (sin diff) y los
   tests Rust de `api-gateway`, `orders-service` y servicios afectados quedan
   verdes.
