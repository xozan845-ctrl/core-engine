# Runbook — backup, restore y recuperación

Cubre el backup lógico diario, el backup de MinIO, PITR, la verificación de
restore y la respuesta ante pérdida o corrupción de datos. Decisiones:
[ADR-0044](./adr/0044-backup-restore-verificado.md) y
[ADR-0081](./adr/0081-backup-minio-pitr-alertas.md).

## 1. Objetivos

| Métrica | Valor MVP | Nota |
|---|---|---|
| RPO | < 15 min | PITR con WAL archivado (`archive_timeout=60`) + base backup semanal; el dump lógico diario es copia adicional |
| RTO | 2 h | Restore de dump o de base backup + WAL en un PostgreSQL equivalente |
| Retención local | 14 días | `BACKUP_RETENCION_DIAS` (dump), 30 días base backup (`BACKUP_BASE_RETENCION_DIAS`) y MinIO (`MINIO_BACKUP_RETENCION_DIAS`) |
| Retención offsite | 30 días | Artifact del workflow + bucket destino MinIO |
| Verificación | Cada backup manual/CI | `restore-verify.sh`, `pitr-drill.sh`, `alerts:verify` |

**PITR activo** en dev, stage y producción: `archive_mode=on`, archivo WAL en
`pg_wal_archive`, base backup en `db-basebackup` y ensayo `pitr-drill.sh` en
`backup.yml`. Ver [`runbook-pitr.md`](./runbook-pitr.md).

## 2. Componentes

- `infra/db/backup.sh`: dump custom + SHA-256 + retención + métrica de frescura.
- `infra/db/basebackup.sh`: base backup físico (para PITR) + checksums + retención.
- `infra/db/minio-backup.sh`: snapshot diario de MinIO con retención y métrica.
- `infra/db/restore-verify.sh`: restore de dump en base temporal + validación.
- `infra/db/restore-pitr.sh` y `scripts/tools/pitr-drill.sh`: restore PITR y
  ensayo reproducible en PostgreSQL efímero.
- Sidecars `db-backup`, `db-basebackup` y `minio-backup` en
  `docker-compose{,.dev,.stage}.yml`; volúmenes `db_backups`, `pg_wal_archive`
  y `minio_backups`.
- `.github/workflows/backup.yml`: dump/restore, PITR drill, MinIO mirror offsite
  con `mc diff`; en `schedule` falla cerrado si faltan secretos.
- `docs/adr/0044-backup-restore-verificado.md` y `docs/adr/0081-backup-minio-pitr-alertas.md`.

## 3. Verificación diaria

```bash
# Ver el último dump y su checksum
docker compose exec db-backup ls -lh /backups
docker compose exec db-backup sh -c 'cd /backups && sha256sum -c *.sha256'

# Forzar un backup sin esperar al ciclo
docker compose exec db-backup sh /usr/local/bin/backup.sh
```

Si el sidecar no está corriendo:

```bash
docker compose ps db-backup
docker compose logs --tail=100 db-backup
docker compose up -d db-backup
```

## 4. Restore drill (obligatorio antes de producción y mensual)

Nunca restaurar sobre la base de origen. El script crea y elimina una base
temporal:

```bash
docker compose exec db-backup sh /usr/local/bin/restore-verify.sh \
  /backups/core_engine_20260101T030000Z.dump
```

Resultado esperado: `restore verificado: base=... empresas=... esquemas=...`.

Para conservar la base temporal e inspeccionarla:

```bash
docker compose exec -e RESTORE_KEEP=1 db-backup \
  sh /usr/local/bin/restore-verify.sh /backups/<archivo>.dump
```

## 5. Restauración real (incidente)

1. **Declarar incidente** y congelar escrituras (escala el gateway o pon la API
   en mantenimiento) para no perder cambios posteriores al dump.
2. **Elegir el dump** más reciente y verificar su SHA-256.
3. **Crear una base nueva** (no sobrescribir la dañada):
   ```bash
   createdb core_engine_restore
   pg_restore --no-owner --no-privileges --dbname=core_engine_restore <archivo>.dump
   ```
4. **Validar** conteos mínimos (`identity.empresas`, `orders.ordenes`,
   `finance.asientos`) y un login de smoke. `pg_restore --no-owner
   --no-privileges` no restaura ACL ni contraseñas: antes de abrir tráfico
   ejecuta el bootstrap de `infra/db/apply.sh` con las `DATABASE_URL_<DESTINO>`
   del entorno y reaplica como owner los grants de
   `infra/db/supabase/migrations/20261228_01_roles_por_servicio.sql` (es
   idempotente; ADR-0062).
5. **Cambiar las `DATABASE_URL_<DESTINO>`** (o `DATABASE_URL` de cada servicio
   según el compose) al restore y reiniciar servicios, o renombrar las bases en
   una ventana controlada.
6. **Reabrir tráfico**, ejecutar smoke y registrar el incidente.
7. **Preservar** la base dañada para análisis; no borrarla hasta cerrar el
   postmortem.

## 6. Copia fuera del host y MinIO

Los volúmenes locales (`db_backups`, `pg_wal_archive`, `minio_backups`) viven en
el mismo VPS y no protegen por sí solos contra pérdida del host. El workflow
`Database Backup` (`schedule` diario + `workflow_dispatch`) es la copia offsite:

- `backup`: `BACKUP_DATABASE_URL` → dump + artifact 30 días.
- `restore-verify`: restaura el artifact en PostgreSQL efímero.
- `pitr-drill`: ejecuta `scripts/tools/pitr-drill.sh` en PostgreSQL efímero.
- `minio`: `mc mirror --overwrite --remove origen destino/core-engine-minio` y
  `mc diff` para verificar el espejo con `MINIO_BACKUP_*`.

En ejecuciones `schedule` el preflight falla cerrado si faltan
`BACKUP_DATABASE_URL` o los secretos de MinIO; en `workflow_dispatch` se avisa y
se omite para no publicar antes de configurar los secretos. Sin esos secretos
configurados en el environment de producción, el backup no cumple DR y las
alertas `BackupSinExito`/`BaseBackupSinExito`/`MinIOBackupSinExito` avisan.

### Restaurar MinIO

1. Elegir el snapshot local `minio_backups/minio_<timestamp>/` o el bucket
   destino del espejo offsite.
2. Con `mc` (sin sobrescribir el bucket actual sin ventana):
   `mc alias set destino <url> <user> <pass> && mc mirror <snapshot> destino/core-engine`.
3. Verificar `mc diff <snapshot> destino/core-engine` y un `HEAD` de un objeto
   existente desde `storage-service`.

## 7. PITR activo

El detalle operativo, el restore a timestamp y el ensayo reproducible están en
[`docs/runbook-pitr.md`](./runbook-pitr.md). El dump lógico se conserva para
restore selectivo y como segunda copia; no sustituye al PITR.

## 8. Fallos frecuentes

| Síntoma | Causa probable | Acción |
|---|---|---|
| `pg_dump: error: connection ...` | credenciales/red del sidecar | revisar `PG*` y `docker compose logs postgres` |
| Dump de 0 bytes | disco lleno o `pg_dump` interrumpido | liberar espacio, borrar `.tmp`, reintentar |
| `restore-verify` falla por extensión | falta PostGIS/contrib en el destino | usar `postgis/postgis:16-3.4` |
| `sha256sum -c` falla | dump corrupto | descartar y usar el artifact anterior |
| No hay dumps | sidecar detenido | `docker compose up -d db-backup` |

## 9. Responsabilidad

- **Operación:** revisar sidecars `db-backup`, `db-basebackup` y `minio-backup`,
  el artifact y las alertas `BackupSinExito`/`BaseBackupSinExito`/`MinIOBackupSinExito`;
  ejecutar `pitr-drill.sh` y `restore-verify.sh` mensualmente.
- **Backend:** mantener scripts/workflow y actualizar este runbook si cambia el
  esquema o el proveedor de PostgreSQL.
- **Antes de producción:** el restore drill debe estar ejecutado y documentado en
  el PR de promoción.
