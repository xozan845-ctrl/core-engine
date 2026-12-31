# ADR-0082 — Readiness profundo, estado compartido del gateway y backpressure

- **Fecha:** 2026-12-30
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0056](./0056-resiliencia-proxy-gateway.md),
  [ADR-0065](./0065-dlq-parking-durable-y-replay.md),
  [ADR-0081](./0081-backup-minio-pitr-alertas.md)

## Contexto

Los `/ready` solo hacían `SELECT 1` a PostgreSQL: ni RabbitMQ ni la versión de
migraciones aplicadas se comprobaban, y `deploy.yml` en producción esperaba
solo `/health`. El rate limit y el circuit breaker vivían en memoria por
réplica, de modo que dos réplicas del gateway duplicaban los límites y no
compartían circuitos. El outbox abría una transacción, bloqueaba el lote con
`FOR UPDATE SKIP LOCKED` y esperaba la confirmación de RabbitMQ dentro de esa
transacción; el poller de DLQ compartía una tarea entre colas.

## Decisión

1. **Readiness profundo (`R-MS-11`).** Cada `/ready` comprueba:
   PostgreSQL (`ping`), RabbitMQ cuando el servicio tiene broker
   (`Rabbit::disponible`) y `public.schema_version.version` contra
   `ESQUEMA_VERSION_ESPERADA` (último archivo de `infra/db/supabase/migrations`).
   `apply.sh` mantiene `public.schema_version` (una fila) y concede solo
   `SELECT` a `authenticated` (los roles de servicio no leen
   `public.schema_migrations`). Responde `200` con `checks` si todo pasa y
   `503` si falla cualquiera. El gateway agrega esos `/ready`; el timeout por
   sonda y la caché son configurables (`READY_PROBE_TIMEOUT_MS`, `READY_CACHE_MS`)
   y `deploy.yml` espera `/ready` también en producción usando la clave interna.
2. **Estado compartido del gateway (`R-DS-6`).** `shared_store.rs` usa Redis
   (Lua atómico) para ventanas de rate limit y estados cerrado/abierto/
   semiabierto del circuit breaker. Con `REDIS_URL` el estado es común a todas
   las réplicas; `GATEWAY_REPLICAS > 1` sin `REDIS_URL` falla el arranque
   (fail-fast). Sin Redis (una réplica/tests) se conserva el comportamiento en
   memoria y, ante un fallo de Redis, se degrada al contador local registrando
   warning. Redis vive en la red interna con contraseña obligatoria.
3. **Backpressure del outbox y DLQ.** `publicar_pendientes` reclama hasta 50
   filas en una transacción corta (`WITH lote AS … FOR UPDATE SKIP LOCKED`,
   `publicado_en = NOW()` como lease de 5 min), confirma la transacción y
   publica después. Un fallo de publicación libera el lease
   (`publicado_en = NULL`); si el proceso muere, el lease vence a los 5 min
   (entrega at-least-once). El poller de DLQ lanza una tarea independiente por
   cola y el backoff de cada mensaje sigue en su propia tarea.

## Consecuencias

- Positivas: un despliegue no pasa por `/ready` si falta DB, broker o la
  migración esperada; los límites y circuitos son correctos al escalar el
  gateway; RabbitMQ lento no bloquea filas/pool de PostgreSQL; una DLQ lenta no
  retrasa otras colas.
- Coste: una dependencia Redis más en la red interna y su contraseña; el lease
  de outbox puede producir entregas duplicadas tras una caída (los consumidores
  ya son idempotentes por `event_id`/`Idempotency-Key`); la versión de esquema
  debe actualizarse en la constante al añadir migraciones (la suite lo verifica).
- Compatibilidad: `REDIS_URL` es opcional con una réplica; los contratos HTTP
  de negocio no cambian; `/ready` añade campos `checks` y `esquema_version`.

## Criterios de aceptación

- Todos los servicios con BD devuelven `checks` con `db`, `rabbitmq` y
  `esquema`; `identity-service` (sin broker) marca `rabbitmq: true` como no
  aplicable.
- `GATEWAY_REPLICAS=2` sin `REDIS_URL` no arranca; con Redis los scripts Lua
  son atómicos y el estado se comparte.
- Los 10 outbox confirman su transacción antes de `rabbit.publicar`, liberan el
  lease al fallar y los 12 Rabbit tienen poller por cola.
- `deploy.yml` falla si `/ready` no responde `status: ok` en stage o prod.
