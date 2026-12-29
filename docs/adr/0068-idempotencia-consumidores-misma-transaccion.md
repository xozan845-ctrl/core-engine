# ADR-0068 — Idempotencia de consumidores en la misma transacción del efecto

- **Fecha:** 2026-12-29
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0065](./0065-dlq-parking-durable-y-replay.md),
  [ADR-0066](./0066-transacciones-sin-conexiones-anidadas.md),
  [ADR-0067](./0067-inicio-empresa-resumen-metricas.md),
  `docs/rules/data/01-integridad.md` (R-DI-4),
  `docs/architecture/01-principios-y-estilo.md`

## Contexto

La auditoría P0-5 encontró que los consumidores Rabbit no cumplían
«idempotencia en la misma transacción del efecto» (R-DI-4). En
`orders-service/src/consumer.rs`, `ya_procesado()` consultaba
`orders.eventos_procesados` en una transacción propia, `checkout.transicionar()`
abría otra transacción para el efecto y `marcar_procesado()` escribía la marca en
una tercera conexión. El mismo patrón (precheck + efecto + marca separada, o un
`SELECT` previo al efecto con `INSERT ... ON CONFLICT DO NOTHING` al final) se
repetía en los 9 consumidores Rabbit del repo (`orders`, `stores`,
`notifications`, `intelligence`, `logistics`, `inventory`, `finance`,
`commissions` y `analytics`).

Consecuencias reales:

- Un fallo/crash entre el commit del efecto y la marca deja el efecto aplicado
  sin `event_id`; la reentrega vuelve a ejecutarlo o falla por transición
  inválida.
- Dos entregas concurrentes del mismo evento pasan el `SELECT` previo y ambas
  ejecutan el efecto; la segunda solo hace `ON CONFLICT DO NOTHING` al final, por
  lo que puede duplicar stock, asientos, outbox o notificaciones.
- Los consumidores dependían del contexto ambiente con `transaccion()` en lugar
  de fijar el contexto de servicio explícito en su propia transacción.

Se reprodujo en `orders-service` con PostgreSQL real: con un trigger que hace
fallar el `INSERT` en `orders.eventos_procesados`, antes del fix
`PedidosConsumer::manejar` devolvía error pero la orden quedaba en `pagada` y el
outbox contenía `payment.procesado`; tras el fix la transacción revierte y la
orden permanece en `creada`, de modo que el reintento posterior confirma una
sola vez. También se añadieron pruebas de concurrencia/rollback en los demás
consumidores.

## Decisión

1. **Claim atómico al inicio de la transacción del efecto.** Cada consumidor
   abre su transacción con `transaccion_servicio()` (contexto de servicio
   explícito) y ejecuta como primera escritura:
   ```sql
   INSERT INTO <schema>.eventos_procesados (event_id, tipo, procesado_en)
   VALUES ($1, $2, NOW())
   ON CONFLICT (event_id) DO NOTHING
   RETURNING event_id
   ```
   Si no retorna fila, la entrega es duplicada: se confirma la transacción sin
   aplicar efecto. Si retorna fila, se ejecuta el efecto (transición, stock,
   asientos, proyecciones, envíos, outbox) y se hace commit de todo junto. El
   conflicto de PK bloquea a entregas concurrentes del mismo `event_id` hasta el
   commit/rollback de la primera.
2. **Helpers `_en_tx` para compartir la conexión.** Se evitaron conexiones
   adicionales del pool dentro de la transacción (R-DB-8):
   - `orders`: `Checkout::transicionar_en_tx` y
     `OrderEventStore::historia_de_en_tx` / `TiposOrden::validar_en_tx`; el
     consumidor incluye claim, reserva de stock, lectura de orden/método,
     transición y outbox en una única transacción. Se conserva la lógica de pago
     manual confirmado (`pago_confirmado`).
   - `stores`: `Ofertas::sincronizar_stock_de_oferta_en_tx`.
   - `notifications`: `NotificacionesPort::procesar_en_tx` (con default para
     fakes) y `Plantillas::obtener_en_tx`; si el envío falla, el claim se
     revierte.
   - `market-intelligence`: variantes `_en_tx` en `AgregadorPort` y
     `CalidadDatos::registrar_invalido_en_tx` con `SAVEPOINT` para mantener la
     auditoría fire-and-forget sin abortar el claim.
   - `logistics`: `EnviosPort::preparar_envios_de_orden_en_tx`,
     `preparar_envio_en_tx` y `registrar_asignacion_en_tx`; claim, creación de
     envíos/asignaciones y `shipment.started`/`order.completado`/
     `devolucion.solicitada` comparten transacción.
   - `inventory`: `Reservas::reclamar_evento_en_transaccion` reemplaza el
     `SELECT` previo y la marca final.
   - `finance`: `reclamar()` al inicio de cada handler; se eliminó el precheck
     separado.
   - `commissions`: `reclamar_procesado()` al inicio de cada handler; la consulta
     externa de la orden se hace antes de la transacción y el efecto/outbox/marca
     se confirman juntos.
   - `analytics`: `reclamar_procesado_tx()` al inicio de cada proyección; se
     eliminó el `SELECT` previo y la marca final.
3. **Guard CI R-DI-4.** Se añade la suite
   `data-idempotencia-consumidores`
   (`scripts/rules/data/idempotencia-consumidores.test.mjs` +
   `scripts/config/consumer-idempotency.mjs`), registrada en el manifiesto. Falla
   si un consumidor no usa `transaccion_servicio()`, si conserva
   `ya_procesado`/`marcar_procesado` o un `SELECT 1` sobre
   `eventos_procesados`, o si algún `INSERT` en `<schema>.eventos_procesados` del
   repo no es un claim con `ON CONFLICT (event_id) DO NOTHING RETURNING event_id`.
4. **Pruebas de regresión.** Se añadieron pruebas reales contra PostgreSQL:
   fallo del claim revierte el efecto en `orders`, `stores`, `notifications`,
   `logistics`, `market-intelligence`, `commissions` y `analytics`; concurrencia
   de entregas duplicadas con bloqueo de tabla en `inventory` (no descuenta stock
   dos veces) y `finance` (no duplica asientos/GMV).

## Consecuencias

- Cada efecto de consumidor y su `event_id` se confirman o revierten juntos; no
  hay ventana de crash entre efecto y marca, ni duplicación por entrega
  concurrente.
- Los consumidores usan una conexión del pool con contexto `super_admin`
  explícito; no dependen del contexto ambiente de la tarea.
- Cualquier nuevo consumidor Rabbit debe seguir el patrón claim-first y usar
  helpers `_en_tx` para los accesos al dominio; la suite R-DI-4 lo verifica en
  CI.
- No hay cambios de esquema, contratos HTTP ni eventos nuevos.

## Criterios de aceptación

- `cargo test --locked` en los servicios modificados (contra PostgreSQL real)
  pasa, incluidas las pruebas nuevas de rollback/concurrencia.
- `node scripts/cli.mjs rules --only data-idempotencia-consumidores --mode repo`
  pasa y falla si se reintroduce un `SELECT` previo o un `INSERT` sin
  `RETURNING event_id`.
- `npm run lint`, `rules:check`, `cargo fmt --check` y
  `cargo clippy --locked --all-targets -- -D warnings` en verde.
