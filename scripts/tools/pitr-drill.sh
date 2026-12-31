#!/bin/sh
# Ensayo reproducible de PITR (ADR-0082): arranca PostgreSQL efímero con
# archive_mode=on, toma un base backup, escribe datos antes/después del objetivo
# y restaura en una instancia nueva hasta un timestamp intermedio. Verifica que
# los datos posteriores al objetivo no reaparecen (RPO < 1 min).
#
# Uso: sh scripts/tools/pitr-drill.sh [imagen-postgres]
set -eu

IMAGEN="${1:-postgis/postgis:16-3.4-alpine}"
command -v docker >/dev/null 2>&1 || {
  echo "pitr-drill: docker es obligatorio" >&2
  exit 1
}
ROOT="$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)"
ID="pitr-drill-$$"
PRIMARY="${ID}-primary"
RESTORE="${ID}-restore"
NET="${ID}-net"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/pitr-drill.XXXXXX")"
mkdir -p "$TMP/wal" "$TMP/backups" "$TMP/restore"
chmod -R 777 "$TMP"

limpiar() {
  docker rm -f "$PRIMARY" "$RESTORE" >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
  docker run --rm -v "$TMP:/x" --entrypoint sh "$IMAGEN" -c 'chmod -R a+rwx /x' >/dev/null 2>&1 || true
  rm -rf "$TMP" 2>/dev/null || true
}
trap limpiar EXIT INT TERM

docker network create "$NET" >/dev/null
docker run -d --name "$PRIMARY" --network "$NET" \
  -e POSTGRES_USER=postgres -e POSTGRES_PASSWORD=test_only -e POSTGRES_DB=postgres \
  -e POSTGRES_HOST_AUTH_METHOD=trust \
  --entrypoint /scripts/postgres-wal-entrypoint.sh \
  -v "$ROOT/infra/db:/scripts:ro" \
  -v "$TMP/wal:/wal-archive" \
  -v "$TMP/backups:/backups" \
  "$IMAGEN" postgres -c listen_addresses='*' -c wal_level=replica -c archive_mode=on \
  -c archive_timeout=1 -c 'archive_command=sh /scripts/archive-wal.sh %p %f' \
  >/dev/null

for _ in $(seq 1 60); do
  if docker exec "$PRIMARY" pg_isready -h 127.0.0.1 -U postgres -d postgres >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
docker exec "$PRIMARY" pg_isready -h 127.0.0.1 -U postgres -d postgres >/dev/null

docker exec -i "$PRIMARY" psql -U postgres -d postgres -v ON_ERROR_STOP=1 -q <<'SQL'
CREATE TABLE pitr_prueba (id serial PRIMARY KEY, etapa text NOT NULL, creado_en timestamptz NOT NULL DEFAULT clock_timestamp());
INSERT INTO pitr_prueba (etapa) VALUES ('base');
SQL

docker exec -u postgres "$PRIMARY" env PGHOST=127.0.0.1 PGUSER=postgres PGDATABASE=postgres \
  BACKUP_DIR=/backups BACKUP_BASE_RETENCION_DIAS=0 sh /scripts/basebackup.sh
BASE_DIR="$(ls -1d "$TMP"/backups/base/core_engine_* | sort | tail -1)"
[ -f "$BASE_DIR/base.tar.gz" ] && [ -f "$BASE_DIR/pg_wal.tar.gz" ]

sleep 1
docker exec "$PRIMARY" psql -U postgres -d postgres -v ON_ERROR_STOP=1 -q \
  -c "INSERT INTO pitr_prueba (etapa) VALUES ('replay');"
TARGET="$(docker exec "$PRIMARY" psql -U postgres -d postgres -Atc \
  "SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC', 'YYYY-MM-DD HH24:MI:SS.US') || '+00';")"
sleep 1
docker exec "$PRIMARY" psql -U postgres -d postgres -v ON_ERROR_STOP=1 -q \
  -c "INSERT INTO pitr_prueba (etapa) VALUES ('despues');"
docker exec "$PRIMARY" psql -U postgres -d postgres -Atc "SELECT pg_switch_wal();" >/dev/null
for _ in $(seq 1 20); do
  if find "$TMP/wal" -type f -name '0000000*' | grep -q .; then
    break
  fi
  sleep 1
done
docker stop "$PRIMARY" >/dev/null

docker run --rm --entrypoint sh \
  -v "$ROOT/infra/db:/scripts:ro" \
  -v "$BASE_DIR:/base:ro" \
  -v "$TMP/wal:/wal-archive:ro" \
  -v "$TMP/restore:/restore" \
  "$IMAGEN" /scripts/restore-pitr.sh /base /wal-archive "$TARGET" /restore/data

docker run --rm --entrypoint sh -v "$TMP/restore:/restore" "$IMAGEN" \
  -c 'chown -R postgres:postgres /restore/data'
docker run -d --name "$RESTORE" --network "$NET" \
  -e POSTGRES_USER=postgres -e POSTGRES_PASSWORD=test_only -e POSTGRES_DB=postgres \
  -v "$TMP/restore/data:/var/lib/postgresql/data" \
  -v "$TMP/wal:/wal-archive:ro" \
  "$IMAGEN" postgres -c archive_mode=off -c listen_addresses='127.0.0.1' >/dev/null

for _ in $(seq 1 60); do
  if docker exec "$RESTORE" pg_isready -U postgres -d postgres >/dev/null 2>&1; then
    if [ "$(docker exec "$RESTORE" psql -U postgres -d postgres -Atc 'SELECT pg_is_in_recovery();' 2>/dev/null || echo 't')" = "f" ]; then
      break
    fi
  fi
  sleep 1
done
FILAS="$(docker exec "$RESTORE" psql -U postgres -d postgres -Atc \
  "SELECT string_agg(etapa, ',' ORDER BY id) FROM pitr_prueba;")"
if [ "$FILAS" != "base,replay" ]; then
  echo "pitr-drill: filas restauradas inesperadas: '$FILAS' (target=$TARGET)" >&2
  docker logs "$RESTORE" >&2 || true
  exit 1
fi
echo "pitr-drill: OK base+replay restaurados, 'despues' descartado (target=$TARGET)"
