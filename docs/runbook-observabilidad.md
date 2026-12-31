# Runbook de observabilidad

Procedimiento operativo para las alertas definidas en
[`infra/prometheus/rules/alerts.yml`](../infra/prometheus/rules/alerts.yml).
`ALERTMANAGER_WEBHOOK_URL` es obligatoria: `infra/alertmanager/render-config.sh`
la valida y expande al arrancar (`--config.expand-env` no existe en
Alertmanager 0.27); `npm run alerts:verify` verifica la entrega real al webhook
en CI. Si Alertmanager no arranca o el webhook está vacío, las alertas no
llegan a guardia y es un incidente de operación.
Antes de intervenir, registrar la hora, la alerta, el servicio afectado y un
`x-request-id` representativo. No copiar tokens, credenciales ni PII al ticket.

## Servicio caído

1. Confirmar en Prometheus si `up` falta para una sola instancia o para todo el job.
2. Consultar estado y reinicios del contenedor; revisar sus logs JSON desde el último arranque.
3. Probar `/health` y `/metrics` desde la red `core-engine`; si ambos fallan, revisar dependencias.
4. Escalar antes de reiniciar cuando exista pérdida repetida o corrupción de datos.

## Event loop y memoria

1. Correlacionar lag, GC, heap y uso del contenedor en los dashboards Node.js/containers.
2. Revisar tráfico, consultas lentas y operaciones síncronas durante la misma ventana.
3. Capturar evidencia antes de escalar réplicas o reiniciar; comparar con el último despliegue.
4. Si la presión sigue creciendo, limitar tráfico y escalar al responsable del servicio.

## PostgreSQL

1. Revisar conexiones activas, consultas largas, locks, cache hit y espacio disponible.
2. Identificar el servicio y despliegue que originan el cambio; no terminar sesiones a ciegas.
3. Para dead tuples, validar autovacuum y programar mantenimiento fuera del pico.
4. Si hay saturación del pool con transacciones esperando conexión, revisar `pg_stat_activity` (sesiones `idle in transaction` / locks) y buscar conexiones anidadas dentro de una transacción (R-DB-8); no aumentar el pool como primera medida.
5. Escalar al responsable de datos si hay bloqueos, saturación o riesgo de capacidad.

## Outbox

1. Revisar `core_engine_outbox_pending_events` por instancia y comparar con la tasa de `core_engine_outbox_published_events_total`.
2. Si `core_engine_outbox_publish_failures_total` crece, revisar la conexión a RabbitMQ, las confirmaciones y las DLQ antes de tocar la tabla outbox.
3. Buscar en logs JSON del servicio los mensajes `Fallo al publicar evento outbox`; conservar `event_id` y `x-request-id`.
4. No borrar filas pendientes ni publicar manualmente sin evidencia: el relay reintenta en el siguiente ciclo.
5. Confirmar que el backlog vuelve a cero y que la tasa de fallos se detiene durante dos ventanas.
6. Si el backlog es de `commissions.outbox` y el tipo es `venta.directa.acreditada` o `comision.acreditada`, revisar además que `finance.ventas_lineas` tenga el subledger de la orden; sin ese evento la venta queda en “Fondos por liquidar”. Ver `docs/audits/2026-11-25-cierre-venta-directa.md`.

## RabbitMQ y DLQ

0. Si aparecen efectos duplicados o reprocesos en consumidores, revisar `<schema>.eventos_procesados` y confirmar que el consumidor reclama el `event_id` al inicio de la misma transacción del efecto (`R-DI-4`, ADR-0068); la suite `data-idempotencia-consumidores` lo valida en CI.

1. Identificar la cola, su tasa de publicación/entrega, consumidores y antigüedad del mensaje.
2. Para una DLQ, inspeccionar `x-error`, `x-intentos`, `x-request-id` y routing key en una muestra.
3. Revisar el parking durable del servicio (tabla `<schema>.dead_letters`) con
   `GET /internal/<servicio>/dead-letters?estado=pendiente` y el detalle con
   `GET /internal/<servicio>/dead-letters/{id}` usando `x-internal-key`. El
   payload original, `headers`, `error` e `intentos` quedan preservados aunque
   el broker o el proceso se reinicien.
4. Métricas de apoyo: `core_engine_dlq_messages_total` (entradas a DLQ),
   `core_engine_dlq_dead_total` (mensajes aparcados), `core_engine_dlq_replayed_total`
   (replays), `core_engine_dlq_pending_messages` (profundidad pendiente) y
   `core_engine_outbox_publish_duration_seconds` (latencia de publish+confirm).
   Alertas: `RabbitMQDLQCrecimientoSostenido`, `RabbitMQDLQProfundidad`
   (≥ 100 mensajes 10 min), `DLQDeadLettersPendientes` (> 4 h sin remediar) y
   `OutboxPublicacionLenta`.
5. Corregir primero la causa; pausar la reinyección si continúa generando mensajes muertos.
6. Reinyectar de forma controlada con
   `POST /internal/<servicio>/dead-letters/{id}/replay` (idempotente: una fila
   `reprocesado` no se vuelve a publicar) y comprobar que backlog, DLQ y
   `core_engine_dlq_pending_messages` decrecen sin nuevos errores.

## Backup y PITR

1. Alertas `BackupSinExito` (> 26 h), `BaseBackupSinExito` (> 8 días) y
   `MinIOBackupSinExito` (> 26 h) se basan en las marcas de frescura de
   `/backups/metrics` (node-exporter textfile).
2. Revisar `docker compose logs db-backup db-basebackup minio-backup` y el
   último run de `Database Backup`; ejecutar el backup manualmente si aplica.
3. Confirmar que `/wal-archive` crece y que `db-basebackup` guarda
   `base.tar.gz` + `pg_wal.tar.gz`; ejecutar `sh scripts/tools/pitr-drill.sh`.
4. Si el backup no se recupera, escalar como SEV-2; ver
   [`runbook-backup-restore.md`](./runbook-backup-restore.md) y
   [`runbook-pitr.md`](./runbook-pitr.md).

## Alertas de DLQ

Las alertas `RabbitMQDLQCrecimientoSostenido`, `RabbitMQDLQProfundidad`,
`DLQDeadLettersMuertos` y `DLQDeadLettersPendientes` cubren la DLQ del broker y
el parking durable `<schema>.dead_letters`; el procedimiento de reinserción
idempotente está en la sección RabbitMQ/DLQ de este runbook.

## Errores HTTP

1. Separar 5xx por servicio, ruta y estado; localizar un `x-request-id` en los logs JSON.
2. Correlacionar con latencia, base de datos, RabbitMQ y cambios del último despliegue.
3. Mitigar con rollback o reducción de tráfico cuando la tasa siga sobre el umbral.
4. Registrar causa, impacto y verificación de recuperación.

## Latencia HTTP

1. Comparar p95/p99 por servicio y ruta parametrizada con tasa y errores.
2. Revisar consultas lentas, backlog de colas, CPU, memoria y event-loop lag.
3. Aplicar la mitigación del componente limitante y confirmar recuperación durante dos ventanas.

## Disco

1. Identificar filesystem y consumidor de espacio; comprobar crecimiento y retención.
2. Rotar o archivar datos según política; no borrar volúmenes ni datos de aplicación sin respaldo.
3. Ampliar capacidad o reducir retención si el crecimiento supera el margen operativo.
