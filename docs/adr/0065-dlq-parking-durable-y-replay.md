# ADR-0065 — Parking durable de DLQ, replay interno idempotente y publicación confirmada con timeouts

- **Fecha:** 2026-12-29
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0007](./0007-commissions-service-en-rust.md),
  [ADR-0008](./0008-logistics-service-en-rust.md),
  [ADR-0013](./0013-orders-service-en-rust.md),
  [ADR-0062](./0062-roles-postgresql-por-servicio.md),
  [ADR-0064](./0064-platform-admin-rls-fail-closed.md),
  `docs/decisiones.md` (ADR-08 histórico)

## Contexto

La auditoría P0-3 confirmó que el poller de DLQ descartaba silenciosamente los
mensajes agotados: al llegar a `x-intentos = REINTENTOS_MAXIMOS` hacía `ack`
sin log, métrica, tabla ni evento. Además, el off-by-one de `x-muerto` impedía
marcar el mensaje como terminal en el agotamiento normal, el backoff se
ejecutaba con `tokio::time::sleep` dentro del bucle del poller (bloqueando las
demás colas), y `publicar`/confirmas no tenían timeout ni marcaban la conexión
caída ante fallos de publicación.

La DLQ se vaciaba en segundos, por lo que la alerta de crecimiento neto no la
detectaba y los eventos de negocio (stock, pagos, comisiones, contabilidad,
notificaciones, logística) se perdían de forma definitiva. Esto contradecía
R-AR-4, los runbooks de inspección con `x-error`/`x-intentos` y el SLO de DLQ.

## Decisión

1. **Parking durable por servicio.** Cada servicio con consumidores RabbitMQ
   posee `<schema>.dead_letters` (`20261229_01_dead_letters_dlq.sql`) con
   `payload bytea` original, `headers jsonb`, `error`, `intentos`, `cola`,
   `routing_key`, estado `pendiente|reprocesado` y marcas de replay. RLS queda
   admin/servicio (`super_admin`/`platform_admin`) y cada rol sólo accede a su
   esquema (R-DB-1/R-DB-2).
2. **Sin ack destructivo.** El poller de DLQ sólo hace `ack` del mensaje después
   de confirmar la inserción en `dead_letters`. Si el parking no está disponible
   o falla la inserción, hace `nack` con requeue y lo conserva en la DLQ. El
   `x-muerto` se marca al alcanzar `REINTENTOS_MAXIMOS` (sin off-by-one).
3. **Backoff no bloqueante.** Los mensajes reintentables se reprograman en una
   tarea independiente con semáforo acotado (máximo 64 en vuelo); el poller sólo
   lee lotes acotados y nunca duerme dentro del bucle. Los mensajes terminales
   se aparcan en el mismo ciclo.
4. **Replay interno idempotente.** Endpoints por servicio
   `GET /internal/<servicio>/dead-letters`, `GET .../{id}` y
   `POST .../{id}/replay`, protegidos con `x-internal-key` y documentados en el
   contrato interno. El replay bloquea la fila con `FOR UPDATE`, republica en el
   exchange de eventos limpiando `x-muerto` y reiniciando `x-intentos`, y marca
   `reprocesado` en la misma transacción. Una segunda llamada devuelve
   `reprocesado=false` sin volver a publicar. Si el broker falla, la fila queda
   pendiente para reintentar la operación.
5. **Timeouts y reconexión.** El canal habilita `confirm_select` y cada
   `basic_publish` + confirmación individual tiene timeout (5 s cada fase). Un
   fallo o timeout registra log, devuelve `false` y marca la conexión como caída
   para que el supervisor reconecte; también se cubre el caso de solo
   publicadores (`item`, `pricing`, `storage`).
6. **Observabilidad.** Nuevas métricas de aplicación
   `core_engine_dlq_messages_total`, `core_engine_dlq_dead_total`,
   `core_engine_dlq_replayed_total`, `core_engine_dlq_pending_messages` y
   `core_engine_outbox_publish_duration_seconds` (histograma). Alertas de
   profundidad de DLQ (`RabbitMQDLQProfundidad`), mensajes muertos aparcados,
   pendientes > 4 h (`DLQDeadLettersPendientes`) y outbox lento
   (`OutboxPublicacionLenta`), además de paneles en el dashboard de outbox/DLQ.

## Consecuencias

- Los mensajes agotados permanecen recuperables aunque RabbitMQ o el proceso se
  reinicien; el operador inspecciona payload/error y decide el replay tras
  corregir la causa.
- El outbox no se desbloquea hasta que publish/confirm termina o expira; la
  conexión se recupera sin reiniciar el proceso.
- Las tablas `dead_letters` requieren migración; son aditivas y no destructivas.
- El endpoint de replay debe usarse con la causa corregida: los consumidores
  siguen siendo idempotentes por `event_id` (R-DI-4).

## Criterios de aceptación

- Ningún flujo hace `ack` de un mensaje muerto sin persistirlo en
  `dead_letters`; ningún fallo de publish/confirm queda sin timeout y sin
  reconexión.
- El replay de un `id` ya `reprocesado` responde 200 con `reprocesado=false` y
  no publica de nuevo.
- `cargo test`, `cargo clippy --locked --all-targets -- -D warnings`,
  `npm run rules:check`, `npm run architecture:check` y `npm run db:migrations`
  en verde; el smoke de stage valida el arranque con las tablas nuevas.
