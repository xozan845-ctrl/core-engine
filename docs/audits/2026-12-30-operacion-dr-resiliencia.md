# Auditoría P1-4 — Operación, DR y resiliencia (2026-12-30)

## Veredicto de severidad

**Riesgo alto operativo y de continuidad** para un SaaS que cobra y factura:
RPO de 24 h sin PITR, backup lógico y MinIO en el mismo VPS sin copia automática
de objetos, un solo nodo de PostgreSQL/RabbitMQ/MinIO, readiness que solo hacía
`SELECT 1`, rate limit/circuit breaker por réplica, `deploy.yml` de producción
esperando solo `/health`, alertas sin webhook operativo y outbox reteniendo
locks durante la confirmación de RabbitMQ. **No se observó explotación
alta/crítica confirmada en runtime**; las remediaciones eliminan el riesgo de
pérdida de datos y de falsos verdes operativos.

## Reproducción antes del cambio

| Hueco | Evidencia reproducida |
|---|---|
| Sin PITR | `docs/runbook-backup-restore.md` y `docs/runbook-pitr.md` declaraban RPO 24 h y `archive_mode=off` en el compose; dump y MinIO en el mismo VPS; MinIO sin sidecar de backup |
| Readiness parcial | Los 14 `/ready` solo hacían `SELECT 1` (o `ping` de BD); no consultaban RabbitMQ ni migraciones; `deploy.yml` en prod hacía `curl /health` y salía con «healthy» |
| Gateway sin estado compartido | `RateLimit` y `CircuitBreakers` con `Mutex<HashMap>` por proceso; el README y el backlog #6 lo documentaban como límites duplicados con varias réplicas |
| Outbox con locks durante la red | `publicar_pendientes` abría una transacción, ejecutaba `FOR UPDATE SKIP LOCKED` y llamaba `rabbit.publicar` antes de `tx.commit` (hasta 50 eventos × timeout de 5 s con filas bloqueadas) |
| Poller DLQ compartido | `activar_reintento` recorría las colas secuencialmente dentro de una tarea |
| Alertas no entregables | `alertmanager.yml` se lanzaba con `--config.expand-env` (flag inexistente en Alertmanager 0.27) y la URL caía a `127.0.0.1:9095`; no había verificación de entrega ni alertas de frescura de backup |

## Remediación y verificación

- **PITR activo** en dev/stage/prod: `archive_mode=on`, `archive_timeout=60`,
  `archive_command` al volumen `wal_archive`, sidecar `db-basebackup` semanal,
  `restore-pitr.sh` y `scripts/tools/pitr-drill.sh` (job en `backup.yml`).
  Ensayo ejecutado: `pitr-drill: OK base+replay restaurados, 'despues'
  descartado (target=2026-12-31 01:41:45.010966+00)`.
- **MinIO y offsite**: sidecar `minio-backup` con snapshots/retención, métrica
  de frescura y workflow `backup.yml` con `mc mirror` + `mc diff`; en
  `schedule` falla cerrado si faltan `BACKUP_DATABASE_URL` o secretos MinIO.
- **Readiness profundo**: 14 servicios comprueban DB + RabbitMQ (si aplica) +
  `public.schema_version` (tabla creada por `apply.sh`, `SELECT` para
  `authenticated`); `deploy.yml` espera `/ready` en stage y prod con
  `x-internal-key`; gateway con `READY_PROBE_TIMEOUT_MS`.
- **Estado compartido**: Redis (servicio en compose, contraseña obligatoria) y
  scripts Lua atómicos para rate limit/circuit breaker; `GATEWAY_REPLICAS > 1`
  sin `REDIS_URL` falla al arrancar; fallback local con warning si Redis cae.
- **Backpressure**: los 10 outbox reclaman en transacción corta, hacen commit y
  publican fuera de la transacción con lease de 5 min y liberación al fallar;
  las 12 colas Rabbit tienen poller DLQ en tarea independiente.
- **Alertas**: `render-config.sh` valida/expande `ALERTMANAGER_WEBHOOK_URL` y
  arranca Alertmanager 0.27 sin flags inválidos; `npm run alerts:verify`
  verificó la entrega real (`Alertmanager entregó la alerta de prueba al
  webhook configurado`) y se ejecuta en CI; se añadieron alertas
  `BackupSinExito`, `BaseBackupSinExito` y `MinIOBackupSinExito` además de las
  de DLQ/outbox existentes.

## Reglas y documentación

[ADR-0081](../adr/0081-backup-minio-pitr-alertas.md),
[ADR-0082](../adr/0082-readiness-profundo-y-estado-compartido.md),
`R-CD-16`, actualizaciones de `R-MS-11`/`R-DS-6`/`R-TM-5`, suite
`delivery-operacion`, y runbooks
[`runbook-backup-restore.md`](../runbook-backup-restore.md) /
[`runbook-pitr.md`](../runbook-pitr.md) /
[`runbook-observabilidad.md`](../runbook-observabilidad.md).

## Pendiente fuera de alcance

Alta disponibilidad/failover de PostgreSQL, RabbitMQ y MinIO (varios nodos o
servicios gestionados) y réplica de lectura dedicada (backlog #7): requieren
infraestructura y presupuesto externos; el PITR y el backup offsite reducen el
RPO/RTO mientras se decide.
