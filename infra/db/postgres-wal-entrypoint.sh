#!/bin/sh
# Prepara el volumen de archivo WAL (propiedad del usuario postgres) y arranca
# el entrypoint oficial de la imagen de PostgreSQL (PITR, ADR-0082).
set -eu
mkdir -p /wal-archive
chown -R postgres:postgres /wal-archive
exec /usr/local/bin/docker-entrypoint.sh "$@"
