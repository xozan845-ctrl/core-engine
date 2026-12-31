#!/bin/sh
# Base backup físico para PITR (ADR-0082). Guarda base.tar.gz + pg_wal.tar.gz y
# sus checksums para restaurar con restore-pitr.sh.
set -eu
BACKUP_DIR="${BACKUP_DIR:-/backups}"
RETENCION="${BACKUP_BASE_RETENCION_DIAS:-30}"
PREFIJO="${BACKUP_PREFIJO:-core_engine}"
TIMESTAMP="$(date -u +%Y%m%dT%H%M%SZ)"
DIR_BASE="${BACKUP_DIR}/base"
DESTINO="${DIR_BASE}/${PREFIJO}_${TIMESTAMP}"
TMP="${DESTINO}.tmp.$$"
mkdir -p "$DIR_BASE"
mkdir -p "$TMP"

: "${PGHOST:?PGHOST es obligatorio}"
: "${PGUSER:?PGUSER es obligatorio}"
pg_basebackup \
  --host="$PGHOST" \
  --port="${PGPORT:-5432}" \
  --username="$PGUSER" \
  --pgdata="$TMP" \
  --format=tar \
  --gzip \
  --wal-method=stream \
  --checkpoint=fast

( cd "$TMP" && sha256sum base.tar.gz pg_wal.tar.gz > SHA256SUMS )
mv "$TMP" "$DESTINO"
mkdir -p "${BACKUP_DIR}/metrics"
printf 'backup_base_last_success_timestamp_seconds %s\n' "$(date -u +%s)" > "${BACKUP_DIR}/metrics/basebackup.prom.tmp"
mv "${BACKUP_DIR}/metrics/basebackup.prom.tmp" "${BACKUP_DIR}/metrics/basebackup.prom"

if [ "$RETENCION" -gt 0 ] 2>/dev/null; then
  find "$DIR_BASE" -mindepth 1 -maxdepth 1 -type d -name "${PREFIJO}_*" -mtime "+${RETENCION}" -exec rm -rf {} +
fi
echo "basebackup: ${DESTINO} (retención ${RETENCION}d)"
