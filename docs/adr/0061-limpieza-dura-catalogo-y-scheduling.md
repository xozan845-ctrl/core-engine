# ADR-0061: limpieza dura del catálogo retirado, `scheduling` y `reserva`

- **Fecha**: 2026-12-21
- **Estado**: Aceptado
- **Ámbito**: base de datos `identity`, `orders` y `scheduling`, migraciones,
  tests de integración, documentación y contratos
- **Referencias**: [ADR-0059](./0059-alcance-verticales-retail-flota.md),
  [ADR-0060](./0060-retiro-scheduling-service-y-reserva.md),
  [plan de refactorización](../plan-verticales-retail-flota.md)

## Contexto

ADR-0059 dejó pendiente la limpieza dura del catálogo retirado hasta agotar la
soft-retirada y verificar que no hubiera referencias de tenants. ADR-0060
retiró `scheduling-service` y el tipo de orden `reserva`, pero conservó el
esquema histórico `scheduling` y las filas del catálogo retirado. El propietario
del proyecto confirma que los datos actuales son solo de prueba, que el
proyecto no está en producción y que se ejecute la limpieza final sin preservar
esos históricos de catálogo/agenda.

## Decisión

### 1. Limpieza dura del catálogo (`20261221_06_limpieza_catalogo_retirado.sql`)

- Reubica cualquier tenant de prueba que apunte a verticales/packs retirados:
  farmacia → `retail`/`pack_retail_ecommerce`; belleza y dental conservan sus
  filas pero se marcan inactivas y con el pack retail de destino para liberar
  las FKs. Las filas `pack_migraciones` pendientes pasan a `aplicado` con marca
  `limpieza_dura`.
- Borra asociaciones y filas de `pack_farmacia`, `pack_belleza` y
  `pack_dental` (`pack_capacidades`, `pack_modelos`, `pack_regiones`, `packs`).
- Borra plantillas y asignaciones de verticales retiradas y las filas de
  `identity.verticales` fuera de `{retail, flota}`.
- Borra los modelos operativos no soportados `comercio_trazable`,
  `servicios_agendados` y `mixto` (y sus vínculos `pack_modelos`).
- Añade `CHECK` de allowlist en `identity.verticales` (`verticales_soporte_check`)
  y `identity.packs` (`packs_vertical_soporte_check`), manteniendo los triggers
  de guarda de ADR-0059.
- Las capacidades retiradas (`historia_clinica`, `recetas`, `agenda_recursos`)
  permanecen inactivas y sin asignaciones; `inventario_lotes` sigue como add-on
  inactivo de `retail`.

### 2. Limpieza dura de `scheduling` y `reserva` (`20261221_07_limpieza_scheduling_reserva.sql`)

- Borra la fila `orders.tipos_orden.reserva` y sus transiciones en
  `orders.transiciones_orden`; mantiene la guarda `trg_tipos_orden_vigentes`
  reforzada para rechazar cualquier alta/edición de `reserva` con
  `TIPO_ORDEN_NO_SOPORTADO`.
- Ejecuta `DROP SCHEMA IF EXISTS scheduling CASCADE`, eliminando tablas, datos y
  políticas RLS del esquema histórico. Las migraciones de init que lo crean no
  se editan (R-DB-6): en una base nueva se crean y esta migración los retira.
- `fulfillment='onsite'` y `fulfillment_onsite` se conservan activos.
- Las pruebas de integración dejan de cargar el esquema `scheduling` como
  fixture activo; `orders-tipos-retiro.test.mjs` valida el estado final sin
  `reserva`.

## Consecuencias

### Positivas

- El estado final de la base coincide con el alcance real: solo `retail` y
  `flota`, solo packs soportados y sin esquema/servicio de agenda.
- Los triggers y `CHECK` impiden reintroducir catálogo retirado por SQL o API.

### Negativas / costes

- Se pierden los datos históricos de `scheduling` y la fila/transiciones de
  `reserva` (asumido: datos de prueba y proyecto no productivo).
- Un rollback de aplicación a una versión que espere `scheduling` requeriría
  restaurar un backup previo o una migración inversa (R-CD-5/R-CD-13).

### Neutras

- Las migraciones históricas y el manifiesto conservan los archivos originales;
  la limpieza va en dos migraciones incrementales nuevas.

## Criterios de aceptación

1. `identity.verticales` contiene solo `retail` y `flota`; `identity.packs` no
   contiene `pack_farmacia`, `pack_belleza` ni `pack_dental`.
2. `identity.modelos_operacion` no contiene los modelos retirados y existen los
   `CHECK` de allowlist.
3. El esquema `scheduling` no existe al aplicar todas las migraciones;
   `orders.tipos_orden` no contiene `reserva` y su guarda rechaza altas.
4. `npm run test:integration`, `npm run multi-vertical:check`,
   `npm run db:migrations`, `npm run rules:check`, `npm run architecture:check`
   y `npm run swagger:export` (sin diff) quedan verdes.
