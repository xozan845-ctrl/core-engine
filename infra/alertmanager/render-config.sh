#!/bin/sh
# Renderiza la plantilla de Alertmanager con ALERTMANAGER_WEBHOOK_URL y arranca
# el binario. Alertmanager 0.27 no soporta --config.expand-env; sin esta
# validación el webhook queda literal o vacío y las alertas se pierden.
set -eu
: "${ALERTMANAGER_WEBHOOK_URL:?ALERTMANAGER_WEBHOOK_URL es obligatoria para entregar alertas}"
PLANTILLA="${ALERTMANAGER_TEMPLATE:-/etc/alertmanager/alertmanager.yml}"
SALIDA="/tmp/alertmanager.$$.yml"
trap 'rm -f "$SALIDA"' EXIT INT TERM
: > "$SALIDA"
awk '
  BEGIN { url = ENVIRON["ALERTMANAGER_WEBHOOK_URL"] }
  { gsub(/\$\{ALERTMANAGER_WEBHOOK_URL\}/, url); print }
' "$PLANTILLA" > "$SALIDA"
exec /bin/alertmanager --config.file="$SALIDA" "$@"
