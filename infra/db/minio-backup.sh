#!/bin/sh
# Copia diaria de objetos MinIO (ADR-0082) en un snapshot con retención.
# El espejo offsite lo realiza backup.yml con mc mirror a un bucket externo.
set -eu
DIR="${MINIO_BACKUP_DIR:-/backups/minio}"
RETENCION="${MINIO_BACKUP_RETENCION_DIAS:-30}"
ENDPOINT="${MINIO_ENDPOINT:-http://minio:9000}"
: "${MINIO_ROOT_USER:?MINIO_ROOT_USER es obligatorio}"
: "${MINIO_ROOT_PASSWORD:?MINIO_ROOT_PASSWORD es obligatorio}"
TIMESTAMP="$(date -u +%Y%m%dT%H%M%SZ)"
DESTINO="${DIR}/minio_${TIMESTAMP}"
TMP="${DESTINO}.tmp"
mkdir -p "$DIR"
rm -rf "$TMP"
mkdir -p "$TMP"
mc alias set local "$ENDPOINT" "$MINIO_ROOT_USER" "$MINIO_ROOT_PASSWORD" >/dev/null
mc mirror --overwrite local "$TMP" >/dev/null
mv "$TMP" "$DESTINO"
mkdir -p /backups/metrics
printf 'backup_minio_last_success_timestamp_seconds %s\n' "$(date -u +%s)" > /backups/metrics/minio.prom.tmp
mv /backups/metrics/minio.prom.tmp /backups/metrics/minio.prom
if [ "$RETENCION" -gt 0 ] 2>/dev/null; then
  # La imagen de MinIO no incluye `find`: retención portable con date/stat.
  AHORA="$(date -u +%s)"
  LIMITE=$((RETENCION * 86400))
  for VIEJO in "$DIR"/minio_*; do
    [ -d "$VIEJO" ] || continue
    MTIME="$(date -u -r "$VIEJO" +%s 2>/dev/null || stat -c %Y "$VIEJO" 2>/dev/null || echo "$AHORA")"
    if [ $((AHORA - MTIME)) -gt "$LIMITE" ]; then
      rm -rf "$VIEJO"
    fi
  done
fi
echo "minio backup: ${DESTINO} (retención ${RETENCION}d)"
