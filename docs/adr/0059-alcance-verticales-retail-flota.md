# ADR-0059: alcance de verticales soportadas — solo `retail` y `flota`

- **Fecha**: 2026-12-21
- **Estado**: Aceptado (decisiones D1–D7 confirmadas con las recomendaciones)
- **Ámbito**: `identity-service`, `api-gateway`, base de datos `identity`,
  scripts de integración/E2E, CI, contratos OpenAPI y documentación
- **Referencias**: [ADR-0001](./0001-plataforma-multi-vertical.md),
  [ADR-0021](./0021-negocios-por-empresa.md),
  [ADR-0057](./0057-packs-retail-especializados.md),
  [plan de refactorización](../plan-verticales-retail-flota.md)

## Contexto

Core Engine se sembró como una plataforma multi-vertical con cinco rubros
(`retail`, `farmacia`, `belleza`, `dental` y `flota`), packs por vertical,
plantillas de roles específicas, capacidades clínicas/de agenda y un endpoint
administrativo (`POST /api/v2/packs/verticales`) que crea verticales
arbitrarias en caliente. Esa superficie amplía el mantenimiento, los tests,
los contratos y la operación sin que exista demanda activa para farmacia,
belleza o dental.

La plataforma debe conservar el modelo de capacidades y el agnosticismo de
rubro fuera de `identity-service`, pero limitar las verticales realmente
soportadas a `retail` y `flota`. Las decisiones de producto D1–D7 quedaron
confirmadas con las recomendaciones del plan de refactorización.

## Decisión

### 1. Allowlist de verticales soportadas

Las únicas verticales soportadas son:

- `retail`
- `flota`

La allowlist es explícita en código (`VERTICALES_SOPORTADAS = ["retail",
"flota"]` en `identity-service`), en la migración de base de datos y en los
tests de contrato/CI. Cualquier alta, edición, onboarding, pack o plantilla
que use una vertical fuera de la allowlist falla de forma cerrada con
`VERTICAL_NO_SOPORTADA` (HTTP 400).

`GET /api/v2/packs/verticales` devuelve únicamente las dos verticales activas
soportadas.

### 2. Packs soportados

Los packs activos y ofrecidos quedan limitados a:

| Vertical | Packs activos/ofrecidos |
|---|---|
| `retail` | `pack_retail_ecommerce`, `pack_retail_restaurante` |
| `flota` | `pack_flota` |

- `pack_retail` v1 se conserva como fila histórica/deprecada (D6) y no se
  ofrece en altas nuevas (ADR-0057).
- `pack_farmacia`, `pack_belleza` y `pack_dental` dejan de estar activos y no
  se ofrecen.
- No se permite crear un pack activo para una vertical fuera de la allowlist.

### 3. Capacidades y modelos de operación

- Se mantiene `inventario_lotes` como add-on opcional de `retail`, inactivo
  por defecto (D3), para permitir una eventual migración de tenants de
  farmacia sin perder trazabilidad/FEFO.
- Se retiran del catálogo activo `historia_clinica`, `recetas` y
  `agenda_recursos` (D4), conservando los datos históricos existentes y sin
  borrar filas de negocio ya persistidas.
- Se mantienen `comercio` y `logistica` como modelos de operación activos.
  `comercio_trazable`, `servicios_agendados` y `mixto` quedan inactivos en el
  catálogo salvo que una fase posterior justifique otro uso.
- La retirada de `scheduling-service` y de las capacidades clínicas/de agenda
  se ejecuta en la fase condicional de simplificación, con su checklist de
  infraestructura y sin romper datos históricos.
- Las capacidades compartidas por `retail` y `flota` (catálogo, inventario,
  pagos, facturación, logística, etc.) se conservan según lo definido en
  ADR-0001 y ADR-0057.

### 4. Retiro de la creación dinámica de verticales

`POST /api/v2/packs/verticales` se retira de la API y de OpenAPI (D7): la ruta
responde 404/405 al no existir, y `crear_vertical` desaparece de la capa de
dominio y de la policy del gateway. La creación de packs queda reservada a
administradores y solo acepta verticales de la allowlist.

Una vertical futura solo puede añadirse mediante una nueva ADR que enmiende
esta decisión y un cambio explícito en la allowlist de código, migración,
packs, capacidades, contratos y tests; nunca por API ni por configuración en
caliente.

### 5. Contrato de errores y semántica de endpoints

- `VERTICAL_NO_SOPORTADA` (HTTP 400) para `POST /api/v2/empresas`,
  onboarding, `POST /api/v2/negocios`, `GET /api/v2/packs?vertical_id=`,
  `GET /api/v2/negocios/plantillas` y `POST /api/v2/packs` cuando la vertical
  recibida no pertenece a `{retail, flota}`.
- `PACK_INVALIDO` / `PACK_VERTICAL_INCOMPATIBLE` para packs inactivos,
  inexistentes o de una vertical distinta a la solicitada/actual.
- `POST /api/v2/packs` solo admite administradores y verticales soportadas.
- `GET /api/v2/packs/verticales` lista solo `retail` y `flota` activas.
- Las lecturas de datos históricos y la auditoría se conservan; las altas y
  reactivaciones fuera de alcance se rechazan también con guardas en la base
  de datos.

### 6. Política de datos para tenants existentes (D1/D2/D5)

- **Farmacia (D1)**: los tenants existentes se migran a `retail` con el pack
  retail correspondiente y `inventario_lotes` activo como add-on cuando
  corresponda, conservando datos y auditoría en `identity.pack_migraciones`.
- **Belleza y dental (D2)**: no tienen vertical destino; se exportan/archivan
  en cuarentena, se impide cualquier nueva alta o activación y se documenta su
  remediación en `pack_migraciones`.
- **Estrategia de despliegue (D5)**: primero se inactivan filas históricas y se
  añaden guardas/triggers en una migración nueva; la limpieza dura (borrado de
  filas sin referencias) queda para una fase posterior tras verificar cero
  referencias y contar con backup/PITR.
- **Migraciones (R-DB-6)**: no se editan migraciones ya aplicadas; los cambios
  van en migraciones incrementales nuevas y el manifiesto
  `scripts/config/db-migrations.json` se actualiza con
  `npm run db:migrations -- --update`.

### 7. Enmienda a ADR-0001 y relación con ADR-0057

Esta ADR enmienda [ADR-0001](./0001-plataforma-multi-vertical.md) en el
alcance de pilotos: dejan de estar soportados los pilotos `farmacia`,
`belleza` y `dental`; se mantienen `retail` y `flota`. El modelo de
capacidades, la autonomía de servicios y el agnosticismo de rubro fuera de
`identity-service` siguen vigentes.

Se mantiene [ADR-0057](./0057-packs-retail-especializados.md): `retail`
conserva sus packs especializados `pack_retail_ecommerce` y
`pack_retail_restaurante`, `pack_retail` v1 queda histórico y los add-ons
siguen separados de los packs. La vertical `flota` conserva `pack_flota`.

## Consecuencias

### Positivas

- Se reduce la superficie de producto, documentación, contratos y tests a dos
  verticales con operación real.
- Se elimina la creación arbitraria de verticales por API y se cierran altas
  fuera de alcance en código y base de datos.
- Los tenants de farmacia pueden migrar a `retail` conservando trazabilidad de
  lotes mediante un add-on opcional.
- El frontend y los servicios de dominio siguen consumiendo el manifiesto de
  capacidades, sin ramificar por vertical.

### Negativas / costes

- Hay que coordinar la remediación de tenants existentes en farmacia, belleza
  y dental antes de cualquier limpieza dura.
- Se retiran rutas, ejemplos OpenAPI, blueprints y documentación que hoy
  promocionan verticales dinámicas; los clientes administrativos que usen
  `POST /api/v2/packs/verticales` recibirán 404/405.
- La retirada de `scheduling-service` y capacidades clínicas requiere una fase
  separada con checklist de compose, workflows y gateway.

### Neutras

- Las migraciones históricas que siembran cinco verticales se conservan sin
  editar; una migración nueva deja el catálogo activo en el estado final.
- Los datos históricos de salud/agenda permanecen en las tablas existentes
  aunque dejen de ofrecerse como capacidades activas.

## Criterios de aceptación

1. `SELECT codigo FROM identity.verticales WHERE activo = true` devuelve
   exactamente `{retail, flota}`.
2. Los packs activos tienen `vertical_codigo` en `{retail, flota}`; los packs
   ofrecidos permitidos son `pack_retail_ecommerce`, `pack_retail_restaurante`
   y `pack_flota`. `pack_retail` v1 permanece `activo=true` solo como fila
   histórica/deprecada y no se ofrece en onboarding (ADR-0057); `pack_farmacia`,
   `pack_belleza` y `pack_dental` quedan retirados (inactivados y eliminados
   por la limpieza dura de ADR-0061).
3. Ninguna empresa ni negocio activo tiene `vertical_id` fuera de
   `{retail, flota}`; los tenants afectados tienen auditoría/remediación
   documentada en `identity.pack_migraciones`.
4. `GET /api/v2/packs/verticales` devuelve solo `retail` y `flota` activas.
5. `POST /api/v2/packs/verticales` no existe en rutas, policy ni OpenAPI
   (404/405).
6. `POST /api/v2/packs`, altas de empresa, onboarding, negocios, consultas de
   packs y plantillas rechazan verticales no soportadas con
   `VERTICAL_NO_SOPORTADA` (400) y packs inválidos con `PACK_INVALIDO` /
   `PACK_VERTICAL_INCOMPATIBLE`.
7. `inventario_lotes` existe como add-on opcional de `retail` (inactivo por
   defecto) y las capacidades clínicas/de agenda no se ofrecen como activas.
8. Los tests de identidad, gateway, scripts de integración/CI, E2E y OpenAPI
   reflejan el alcance `retail`/`flota`; `npm run rules:check`,
   `npm run architecture:check`, `npm run db:migrations` y las suites Rust
   tocadas quedan verdes.
9. No queda documentación vigente ni blueprint que promocione farmacia,
   belleza, dental o la creación dinámica de verticales como flujo válido.
10. La enmienda a ADR-0001 y la relación con ADR-0057 están registradas en el
    índice de ADRs y en `docs/decisiones.md`.
