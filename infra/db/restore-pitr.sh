#!/bin/sh
# Restaura un base backup y configura PostgreSQL para recuperar hasta un
# timestamp usando el archivo WAL (ADR-0082).
#
# Uso:
#   sh infra/db/restore-pitr.sh <dir_base_backup> <wal_archive_dir> <target_time> <dest_dir>
# El directorio destino debe estar vacío; luego se arranca PostgreSQL con -D
# <dest_dir> en una instancia nueva.
set -eu
BASE="${1:?directorio de base backup}"
WAL="${2:?directorio de archivo WAL}"
TARGET="${3:?timestamp ISO-8601 de recuperación}"
DEST="${4:?directorio de datos destino}"

if [ ! -f "${BASE}/base.tar.gz" ] || [ ! -f "${BASE}/pg_wal.tar.gz" ]; then
  echo "restore-pitr: faltan base.tar.gz o pg_wal.tar.gz en ${BASE}" >&2
  exit 1
fi
if [ -d "$DEST" ] && [ -n "$(ls -A "$DEST" 2>/dev/null || true)" ]; then
  echo "restore-pitr: el destino ${DEST} debe estar vacío" >&2
  exit 1
fi
mkdir -p "$DEST"
if [ -f "${BASE}/SHA256SUMS" ]; then
  (cd "$BASE" && sha256sum -c SHA256SUMS)
fi
tar -xzf "${BASE}/base.tar.gz" -C "$DEST"
tar -xzf "${BASE}/pg_wal.tar.gz" -C "$DEST"
cat >> "${DEST}/postgresql.auto.conf" <<EOF
restore_command = 'cp ${WAL}/%f %p'
recovery_target_time = '${TARGET}'
recovery_target_action = 'promote'
EOF
touch "${DEST}/recovery.signal"
chmod 700 "$DEST"
echo "restore-pitr: datos preparados en ${DEST}; arrancar postgres -D ${DEST}"
