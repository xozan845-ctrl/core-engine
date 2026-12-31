# ADR-0081 — Backup de MinIO, PITR activo y alertas verificables

- **Fecha:** 2026-12-30
- **Estado:** Aceptado (implementado; drill ejecutado)
- **Relacionado:** [ADR-0044](./0044-backup-restore-verificado.md),
  [ADR-0054](./0054-rls-obligatorio.md)

## Contexto

El backup lógico diario de ADR-0044 dejaba el RPO en 24 h y vivía en el mismo
VPS; MinIO no tenía copia automática y el restore a un punto en el tiempo no
existía (`archive_mode=off`). Alertmanager existía pero `--config.expand-env`
no es un flag de Alertmanager 0.27 y el webhook caía a un `127.0.0.1:9095`
inexistente, por lo que las alertas no llegaban a guardia. Tampoco había
métricas de frescura de backup ni forma de verificar la entrega de una alerta
desde el repo.

## Decisión

1. **PITR activo en todos los compose.** PostgreSQL arranca con
   `wal_level=replica`, `archive_mode=on`, `archive_timeout=60` y
   `archive_command=sh /usr/local/bin/archive-wal.sh %p %f`; el entrypoint
   `postgres-wal-entrypoint.sh` prepara el volumen `pg_wal_archive`. Un sidecar
   `db-basebackup` ejecuta `infra/db/basebackup.sh` (`pg_basebackup -Ft -z -X
   stream -c fast`, checksums y retención) cada 7 días por defecto.
2. **Ensayo PITR reproducible.** `infra/db/restore-pitr.sh` restaura base +
   WAL hasta un timestamp en un directorio vacío; `scripts/tools/pitr-drill.sh`
   levanta un PostgreSQL efímero con archivo WAL, crea datos antes/durante/
   después del objetivo y comprueba que el restore solo contiene hasta el
   objetivo. Se ejecuta en el job `pitr-drill` de `backup.yml` y su evidencia
   queda en `docs/runbook-pitr.md`.
3. **MinIO respaldado.** El sidecar `minio-backup` (imagen MinIO fijada por
   digest, con `mc`) guarda snapshots diarios en el volumen `minio_backups` con
   retención. `backup.yml` hace el espejo offsite con `mc mirror` y verifica
   con `mc diff`; en ejecuciones `schedule` los preflight fallan cerrado si
   faltan `BACKUP_DATABASE_URL` o los secretos de MinIO (en manual se avisa y
   se omite).
4. **Alertas que llegan.** `infra/alertmanager/render-config.sh` valida que
   `ALERTMANAGER_WEBHOOK_URL` no esté vacía, sustituye el placeholder y arranca
   Alertmanager (sin `--config.expand-env`). `npm run alerts:verify` levanta
   Alertmanager real + receptor HTTP local y verifica la entrega en CI.
   Prometheus/node-exporter recoge las marcas de backup y se añaden alertas
   `BackupSinExito`, `BaseBackupSinExito` y `MinIOBackupSinExito` (además de
   las de DLQ/outbox existentes).
5. **Objetivos:** RPO objetivo < 15 min (WAL archivado cada 60 s), RTO < 2 h;
   el dump lógico diario se conserva como copia adicional y para restore
   selectivo.

## Consecuencias

- Positivas: recuperación a un punto en el tiempo en stage/prod, copia
  automática de objetos, alertas de backup/DLQ con entrega comprobada y fallo
  visible si falta la configuración de offsite.
- Coste: los sidecars consumen disco/red; los snapshots de MinIO y el archivo
  WAL requieren retención y monitorización de capacidad; el archivo WAL local
  no protege por sí solo la pérdida del VPS y debe replicarse al destino
  offsite configurado (el workflow lo verifica cuando hay secretos).
- Rollback: el dump lógico + `restore-verify.sh` sigue disponible si el PITR no
  aplica; nunca se revierten migraciones.

## Criterios de aceptación

- `sh scripts/tools/pitr-drill.sh` termina con `pitr-drill: OK` y deja una fila
  posterior al `recovery_target_time` fuera del restore.
- Todos los compose tienen `archive_mode=on`, `archive_command` y sidecars
  `db-basebackup`/`minio-backup`; las alertas de backup existen y están
  enlazadas a textfile metrics.
- `npm run alerts:verify` entrega una alerta de prueba al webhook y lo verifica
  en CI.
- `docs/runbook-pitr.md` y `docs/runbook-backup-restore.md` documentan el
  procedimiento y la evidencia.
