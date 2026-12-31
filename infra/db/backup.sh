#!/bin/sh
# Backup lógico diario de PostgreSQL (ADR-0044).
#
# Uso:
#   DATABASE_URL=postgres://... BACKUP_DIR=/backups sh infra/db/backup.sh
#   PGHOST=postgres PGUSER=core_engine PGPASSWORD=... sh infra/db/backup.sh
#
# Genera un dump custom (pg_dump -Fc), su SHA-256 y aplica retención local.
# El envío fuera del host es responsabilidad del workflow de CI o del almacenamiento
# externo configurado por operación (ver docs/runbook-backup-restore.md).

set -eu

BACKUP_DIR="${BACKUP_DIR:-/backups}"
BACKUP_RETENCION_DIAS="${BACKUP_RETENCION_DIAS:-14}"
BACKUP_PREFIJO="${BACKUP_PREFIJO:-core_engine}"
TIMESTAMP="$(date -u +%Y%m%dT%H%M%SZ)"
NOMBRE="${BACKUP_PREFIJO}_${TIMESTAMP}.dump"
DESTINO="${BACKUP_DIR}/${NOMBRE}"
TEMPORAL="${DESTINO}.tmp"

mkdir -p "$BACKUP_DIR"

if [ -n "${DATABASE_URL:-}" ]; then
  pg_dump --format=custom --no-owner --no-privileges --file="$TEMPORAL" "$DATABASE_URL"
else
  : "${PGHOST:?PGHOST o DATABASE_URL es obligatorio}"
  : "${PGDATABASE:?PGDATABASE es obligatorio}"
  : "${PGUSER:?PGUSER es obligatorio}"
  pg_dump --format=custom --no-owner --no-privileges --file="$TEMPORAL"
fi

mv "$TEMPORAL" "$DESTINO"
sha256sum "$DESTINO" > "${DESTINO}.sha256"

# Roles y privilegios globales: sin ellos, `pg_restore --no-privileges` no
# puede recrear las políticas RLS en un clúster limpio.
GLOBALS="${BACKUP_DIR}/${BACKUP_PREFIJO}_globals_${TIMESTAMP}.sql"
if [ -n "${DATABASE_URL:-}" ]; then
  pg_dumpall --roles-only --no-role-passwords --database="$DATABASE_URL" --file="$GLOBALS"
else
  pg_dumpall --roles-only --no-role-passwords --file="$GLOBALS"
fi
sha256sum "$GLOBALS" > "${GLOBALS}.sha256"

if [ "${BACKUP_RETENCION_DIAS}" -gt 0 ] 2>/dev/null; then
  find "$BACKUP_DIR" -type f \
    \( -name "${BACKUP_PREFIJO}_*.dump" -o -name "${BACKUP_PREFIJO}_*.dump.sha256" \) \
    -mtime "+${BACKUP_RETENCION_DIAS}" -delete
fi

mkdir -p "${BACKUP_DIR}/metrics"
printf 'backup_last_success_timestamp_seconds %s\n' "$(date -u +%s)" > "${BACKUP_DIR}/metrics/backup.prom.tmp"
mv "${BACKUP_DIR}/metrics/backup.prom.tmp" "${BACKUP_DIR}/metrics/backup.prom"

echo "backup: ${DESTINO} ($(du -h "$DESTINO" | cut -f1), retención ${BACKUP_RETENCION_DIAS}d)"
