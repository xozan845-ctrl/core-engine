#!/bin/sh
# archive_command de PostgreSQL: copia atómica e idempotente de un segmento WAL
# al volumen /wal-archive. El envío fuera del host lo hace el workflow de backup
# o el almacenamiento configurado por operación.
set -eu
DIR="${WAL_ARCHIVE_DIR:-/wal-archive}"
SRC="${1:?segmento WAL origen}"
NAME="${2:?nombre del segmento WAL}"
mkdir -p "$DIR"
DEST="$DIR/$NAME"
if [ -f "$DEST" ]; then
  exit 0
fi
TMP="${DEST}.tmp.$$"
cp "$SRC" "$TMP"
mv "$TMP" "$DEST"
