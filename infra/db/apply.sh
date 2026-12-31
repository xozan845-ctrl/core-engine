#!/bin/sh
# Aplica migraciones SQL versionadas con ledger idempotente.
#
# - Crea `public.schema_migrations` con nombre + checksum SHA-256.
# - Si la base ya existe pero el ledger está vacío (bootstrap de un entorno
#   creado con `docker-entrypoint-initdb.d`), marca las migraciones actuales
#   como aplicadas sin re-ejecutarlas.
# - Aplica en orden lexicográfico las pendientes y falla si una ya aplicada
#   cambió de contenido (drift).
#
# Orden de aplicación:
#   1. `init/*.sql`            — esquema y datos base.
#   2. `supabase/99_rls.sql`   — políticas RLS canónicas.
#   3. `supabase/99z_rls_hardening.sql` — endurecimiento y cobertura dinámica.
#   4. `supabase/migrations/*.sql` — cambios incrementales de RLS, en orden.
#
# Regla: una migración aplicada NO se edita. Cualquier cambio posterior va en un
# archivo nuevo de `supabase/migrations/AAAAAMMDD_NN_tema.sql`.
#
# Uso: PGHOST=postgres PGUSER=... PGPASSWORD=... PGDATABASE=... sh apply.sh
set -eu

DIR="${MIGRATIONS_DIR:-/migrations}"
INIT_DIR="${DIR}/init"
RLS_MIGRATIONS_DIR="${DIR}/supabase/migrations"
PSQL="psql -v ON_ERROR_STOP=1 --no-psqlrc"

: "${PGHOST:?PGHOST es obligatorio}"
: "${PGUSER:?PGUSER es obligatorio}"
: "${PGDATABASE:?PGDATABASE es obligatorio}"

$PSQL -q -c "
  CREATE TABLE IF NOT EXISTS public.schema_migrations (
    nombre      text PRIMARY KEY,
    checksum    text NOT NULL,
    aplicado_en timestamptz NOT NULL DEFAULT NOW()
  );
  CREATE TABLE IF NOT EXISTS public.schema_version (
    id             smallint PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    version        text NOT NULL,
    actualizado_en timestamptz NOT NULL DEFAULT NOW()
  );"

# `authenticated` agrupa las políticas RLS; los roles por servicio se crean y
# actualizan a partir de `DATABASE_URL_<DESTINO>` (R-DB-2/R-CD-7).
$PSQL -q -c "
  DO \$\$
  BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
      CREATE ROLE authenticated NOLOGIN;
    END IF;
  END \$\$;"

actualizar_rol_servicio() {
  _dest="$1"
  _rol="$2"
  eval "_url=\${DATABASE_URL_${_dest}:-}"
  if [ -z "$_url" ]; then
    echo "migraciones: falta DATABASE_URL_${_dest} para el rol $_rol" >&2
    exit 1
  fi
  _resto="${_url#*://}"
  _credenciales="${_resto%%@*}"
  _pass="${_credenciales#*:}"
  if [ "$_pass" = "$_credenciales" ] || [ -z "$_pass" ]; then
    echo "migraciones: DATABASE_URL_${_dest} no incluye contraseña para $_rol" >&2
    exit 1
  fi
  # Decodifica %XX de la URL (la contraseña puede venir URL-encoded) sin
  # interpretar otros escapes del valor original.
  _pass_escape="$(printf '%s' "$_pass" | sed 's/\\/\\\\/g; s/%/\\x/g')"
  _pass_plano="$(printf '%b' "$_pass_escape")"
  _pass_sql="$(printf '%s' "$_pass_plano" | sed "s/'/''/g")"
  $PSQL -q -c "
    DO \$\$
    BEGIN
      IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '$_rol') THEN
        CREATE ROLE $_rol NOLOGIN;
      END IF;
    END \$\$;
    GRANT authenticated TO $_rol;
    ALTER ROLE $_rol LOGIN PASSWORD '$_pass_sql';
    ALTER ROLE $_rol NOSUPERUSER NOCREATEDB NOCREATEROLE NOBYPASSRLS INHERIT;"
}

actualizar_rol_servicio ANALYTICS core_engine_analytics
actualizar_rol_servicio COMMISSIONS core_engine_commissions
actualizar_rol_servicio FIELD core_engine_field
actualizar_rol_servicio FINANCE core_engine_finance
actualizar_rol_servicio IDENTITY core_engine_identity
actualizar_rol_servicio INTELLIGENCE core_engine_intelligence
actualizar_rol_servicio INVENTORY core_engine_inventory
actualizar_rol_servicio ITEM core_engine_item
actualizar_rol_servicio LOGISTICS core_engine_logistics
actualizar_rol_servicio NOTIFICATIONS core_engine_notifications
actualizar_rol_servicio ORDERS core_engine_orders
actualizar_rol_servicio PRICING core_engine_pricing
actualizar_rol_servicio STORAGE core_engine_storage
actualizar_rol_servicio STORES core_engine_stores

# El rol legado de aplicación debe poder iniciar sesión solo si se pide de
# forma explícita (dev/tests RLS); en stage/prod queda deshabilitado.
if [ -n "${CORE_ENGINE_APP_PASSWORD:-}" ]; then
  APP_PWD="$(printf '%s' "$CORE_ENGINE_APP_PASSWORD" | sed "s/'/''/g")"
  $PSQL -q -c "
    DO \$\$
    BEGIN
      IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'core_engine_app') THEN
        CREATE ROLE core_engine_app NOLOGIN;
      END IF;
      GRANT authenticated TO core_engine_app;
    END \$\$;"
  printf "ALTER ROLE core_engine_app LOGIN PASSWORD '%s';\n" "$APP_PWD" | $PSQL -q
  $PSQL -q -c "ALTER ROLE core_engine_app NOSUPERUSER NOBYPASSRLS;"
else
  $PSQL -q -c "
    DO \$\$
    BEGIN
      IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'core_engine_app') THEN
        ALTER ROLE core_engine_app NOLOGIN;
      END IF;
    END \$\$;"
fi

if [ ! -d "$INIT_DIR" ]; then
  echo "migraciones: no existe $INIT_DIR" >&2
  exit 1
fi

aplicadas=0

# Aplica un archivo si no está en el ledger; si ya está, verifica el checksum.
aplicar_con_ledger() {
  _archivo="$1"
  _nombre="$(basename "$_archivo")"
  _checksum="$(sha256sum "$_archivo" | cut -d' ' -f1)"
  _registrado="$($PSQL -At -c \
    "SELECT checksum FROM public.schema_migrations WHERE nombre = '$_nombre'")"
  if [ -n "$_registrado" ]; then
    if [ "$_registrado" != "$_checksum" ]; then
      echo "migraciones: $_nombre cambió después de aplicarse (drift)" >&2
      exit 1
    fi
    return 0
  fi
  echo "migraciones: aplicando $_nombre"
  $PSQL -q -c "SET request.jwt.claims = '{\"rol\":\"super_admin\"}'" -f "$_archivo"
  $PSQL -q -c "
    INSERT INTO public.schema_migrations (nombre, checksum)
    VALUES ('$_nombre', '$_checksum');"
  aplicadas=$((aplicadas + 1))
}

LEDGER_VACIO="$($PSQL -At -c 'SELECT COUNT(*) = 0 FROM public.schema_migrations')"
BASE_EXISTENTE="$($PSQL -At -c "SELECT to_regclass('identity.empresas') IS NOT NULL")"

if [ "$LEDGER_VACIO" = "t" ] && [ "$BASE_EXISTENTE" = "t" ]; then
  echo "migraciones: base existente sin ledger; se registra el baseline"
  for archivo in "$INIT_DIR"/*.sql; do
    [ -f "$archivo" ] || continue
    nombre="$(basename "$archivo")"
    checksum="$(sha256sum "$archivo" | cut -d' ' -f1)"
    $PSQL -q -c "
      INSERT INTO public.schema_migrations (nombre, checksum)
      VALUES ('$nombre', '$checksum')
      ON CONFLICT (nombre) DO NOTHING;"
  done
fi

for archivo in "$INIT_DIR"/*.sql; do
  [ -f "$archivo" ] || continue
  aplicar_con_ledger "$archivo"
done

# RLS es obligatorio. Se aplica al final, después de todas las tablas, y luego
# un endurecimiento que elimina bypass, activa FORCE RLS y cubre tablas nuevas.
for archivo in "${DIR}/supabase/99_rls.sql"; do
  [ -f "$archivo" ] || continue
  aplicar_con_ledger "$archivo"
done

# El endurecimiento es idempotente y se reaplica siempre: antes de las
# migraciones (para el estado base) y después de ellas (para cubrir tablas
# creadas por migraciones nuevas). Su registro en el ledger se actualiza sin
# fallar por drift porque su contrato es ser re-ejecutable.
reaplicar_endurecimiento() {
  _archivo="${DIR}/supabase/99z_rls_hardening.sql"
  [ -f "$_archivo" ] || return 0
  _checksum="$(sha256sum "$_archivo" | cut -d' ' -f1)"
  $PSQL -q -c "SET request.jwt.claims = '{\"rol\":\"super_admin\"}'" -f "$_archivo"
  $PSQL -q -c "
    INSERT INTO public.schema_migrations (nombre, checksum, aplicado_en)
    VALUES ('99z_rls_hardening.sql', '$_checksum', NOW())
    ON CONFLICT (nombre)
    DO UPDATE SET checksum = EXCLUDED.checksum, aplicado_en = NOW();"
}

reaplicar_endurecimiento

# Cambios incrementales de RLS posteriores al endurecimiento. Se aplican en
# orden lexicográfico y quedan registrados igual que el resto.
for archivo in "$RLS_MIGRATIONS_DIR"/*.sql; do
  [ -f "$archivo" ] || continue
  aplicar_con_ledger "$archivo"
done

# Reaplicar el endurecimiento tras las migraciones para cubrir tablas nuevas
# con RLS/FORCE y las políticas normalizadas de `platform_admin`.
reaplicar_endurecimiento

VERSION_ESQUEMA=""
for archivo in "$RLS_MIGRATIONS_DIR"/*.sql; do
  [ -f "$archivo" ] || continue
  VERSION_ESQUEMA="$(basename "$archivo")"
done
$PSQL -q -c "
  INSERT INTO public.schema_version (id, version, actualizado_en)
  VALUES (1, '${VERSION_ESQUEMA}', NOW())
  ON CONFLICT (id) DO UPDATE
  SET version = EXCLUDED.version, actualizado_en = NOW();
  REVOKE ALL ON public.schema_version FROM PUBLIC;
  GRANT SELECT ON public.schema_version TO authenticated;"

echo "migraciones: OK ($aplicadas aplicadas; esquema=$VERSION_ESQUEMA)"
