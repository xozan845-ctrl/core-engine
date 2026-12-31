# Runbook — PITR y recuperación a un punto en el tiempo

Estado actual: **PITR activo en los compose de dev, stage y producción**
([ADR-0081](./adr/0081-backup-minio-pitr-alertas.md)). El dump lógico diario se
mantiene como copia adicional y para restauración selectiva.

## 1. Configuración activa

- PostgreSQL: `wal_level=replica`, `archive_mode=on`, `archive_timeout=60` y
  `archive_command=sh /usr/local/bin/archive-wal.sh %p %f`.
- Volumen `pg_wal_archive` montado en `/wal-archive` y preparado por
  `infra/db/postgres-wal-entrypoint.sh` (propiedad de `postgres`).
- Sidecar `db-basebackup`: `infra/db/basebackup.sh` ejecuta `pg_basebackup
  -Ft -z -X stream -c fast` cada `BACKUP_BASE_INTERVALO_SEGUNDOS` (7 días por
  defecto) con checksums y retención (`BACKUP_BASE_RETENCION_DIAS`, 30 días).
- Sidecar `db-backup`: dump lógico diario con retención (`BACKUP_RETENCION_DIAS`).
- Para producción, el volumen local no sustituye la copia offsite: configurar
  los secretos de `backup.yml` (`BACKUP_DATABASE_URL`, `MINIO_BACKUP_*`) para
  que el workflow programado falle cerrado si faltan y copie dump/base/WAL y
  MinIO fuera del host según la operación.

## 2. Ensayo PITR reproducible

```bash
sh scripts/tools/pitr-drill.sh
```

El script levanta un PostgreSQL efímero con archivo WAL, crea filas `base`,
`replay` y `despues`, toma un base backup, captura el timestamp objetivo entre
`replay` y `despues`, detiene el primario y restaura en una instancia nueva con
`infra/db/restore-pitr.sh`. Falla si el restore no contiene exactamente
`base,replay`. El job `pitr-drill` de `.github/workflows/backup.yml` ejecuta
este ensayo semanalmente (y manualmente).

Evidencia ejecutada (2026-12-30, PostgreSQL `postgis/postgis:16-3.4-alpine`):

```
basebackup: /backups/base/core_engine_20261231T014141Z (retención 0d)
restore-pitr: datos preparados en /restore/data
pitr-drill: OK base+replay restaurados, 'despues' descartado (target=2026-12-31 01:41:45.010966+00)
```

## 3. Restore real a un timestamp

1. Congelar escrituras (gateway o modo mantenimiento) y declarar incidente.
2. Elegir el base backup más reciente en `/backups/base/core_engine_*` y
   verificar `SHA256SUMS`.
3. Ejecutar en una instancia **nueva** (nunca sobre la base dañada):

   ```bash
   sh infra/db/restore-pitr.sh /backups/base/<base> /wal-archive \
     "2026-12-31 01:41:45.010966+00" /var/lib/postgresql/data_restore
   ```

   El script extrae `base.tar.gz` + `pg_wal.tar.gz`, configura
   `restore_command`, `recovery_target_time` y `recovery_target_action=promote`
   y crea `recovery.signal`.
4. Arrancar PostgreSQL con `-D /var/lib/postgresql/data_restore` (con
   `archive_mode=off` en la instancia restaurada), esperar a que
   `pg_is_in_recovery()` sea `false`, validar conteos (`identity.empresas`,
   `orders.ordenes`, `finance.asientos`) y un login de smoke.
5. Cambiar `DATABASE_URL_<DESTINO>` al restore, reiniciar servicios, reabrir
   tráfico, ejecutar smoke y registrar el incidente. Preservar la base dañada.
6. Si el PITR no es aplicable, usar el dump lógico y
   `docs/runbook-backup-restore.md`.

## 4. Drill obligatorio y métricas

- Mensual: restaurar el último base backup + WAL hasta un minuto concreto en
  staging y registrar el run/ID en la tabla de evidencia de este runbook.
- RPO objetivo **< 15 min** (`archive_timeout=60` + WAL archiving); RTO objetivo
  **< 2 h**.
- Alertas: `BaseBackupSinExito` (> 8 días), `BackupSinExito` (> 26 h) y
  `MinIOBackupSinExito` (> 26 h); la frescura se expone vía node-exporter
  textfile (`/backups/metrics`).
- Si el drill falla o no hay base backup reciente, no se declara PITR operativo:
  escalar como incidente y volver al dump lógico hasta corregir.

## 5. Rollback

El rollback de código sigue siendo redesplegar el digest anterior
(`R-CD-13`). Nunca se revierten migraciones; para datos se restaura en una
instancia nueva y se cambian las URLs. Mientras PITR no esté validado en un
entorno, el respaldo es el dump lógico + `restore-verify.sh`.
