# Plan de refactorización — soporte exclusivo para las verticales `retail` y `flota`

> **Estado de ejecución (2026-12-22)**: el refactor está implementado y
> verificado; este documento se conserva como línea base histórica. Decisiones:
> [ADR-0059](./adr/0059-alcance-verticales-retail-flota.md),
> [ADR-0060](./adr/0060-retiro-scheduling-service-y-reserva.md) y
> [ADR-0061](./adr/0061-limpieza-dura-catalogo-y-scheduling.md). Las
> correcciones de cierre (fixture de integración, remediación de capacidades de
> tenants, fixtures Rust, regla de agnosticismo y limpieza documental) se
> detallan en la [guía de correcciones backend](./guia-correcciones-backend-retail-flota.md).

- **Fecha**: 2026-12-21
- **Estado**: aprobado (decisiones D1–D7 confirmadas con las recomendaciones por defecto)
- **Ámbito**: `identity-service`, `api-gateway`, base de datos `identity`,
  scripts de integración/E2E, CI, contratos OpenAPI y documentación
- **Objetivo**: que el proyecto solo permita operar con las verticales
  `retail` y `flota`. Farmacia, belleza, dental, cualquier vertical creada
  dinámicamente y cualquier pack fuera de `retail`/`flota` dejan de ser
  soportados por la plataforma.

> **Regla de oro de este refactor**: no se edita ninguna migración ya
> aplicada (`scripts/config/db-migrations.json` guarda sus hashes y
> `apply.sh` falla ante drift). Todo cambio de datos/esquema va en una
> migración nueva y el manifiesto se actualiza con
> `npm run db:migrations -- --update`.

---

## 1. Resumen ejecutivo

Hoy la plataforma se anuncia y se siembra como multi-vertical con cinco
verticales (`retail`, `farmacia`, `belleza`, `dental`, `flota`), packs
asociados a cada una, roles por vertical, capacidades clínicas/agenda/lotes
y un endpoint administrativo que permite crear verticales arbitrarias
(`POST /api/v2/packs/verticales`). Además, tests, scripts, OpenAPI,
documentación y un blueprint (`tecnologia_reparacion`) siguen reflejando ese
alcance ampliado.

El refactor se organiza en **dos bloques**:

1. **Bloque obligatorio — alcance de verticales**
   - Dejar activas y soportadas únicamente `retail` y `flota`.
   - Retirar del catálogo activo `farmacia`, `belleza`, `dental` y cualquier
     vertical creada por API.
   - Retirar los packs `pack_farmacia`, `pack_belleza` y `pack_dental`.
   - Mantener los packs de `retail` (`pack_retail_ecommerce`,
     `pack_retail_restaurante` y el histórico `pack_retail`) y `pack_flota`.
   - Bloquear en API y en BD la creación/activación de cualquier otra
     vertical o pack fuera de `retail`/`flota`.
   - Adaptar tests, CI, scripts, OpenAPI y documentación.
   - Resolver los tenants existentes que hoy estén en verticales retiradas.

2. **Bloque de simplificación (condicional, recomendado tras el bloque 1)**
   - Decidir y ejecutar la retirada de capacidades exclusivas de las
     verticales retiradas (`historia_clinica`, `recetas`, `agenda_recursos`
     y el servicio `scheduling-service`).
   - Decidir el tratamiento de `inventario_lotes`: se recomienda **conservarlo
     como add-on opcional de `retail`** para permitir migrar tenants de
     farmacia a retail sin perder trazabilidad/FEFO.
   - Limpiar código y documentación de lo retirado (fase separada y
     reversible).

### Decisiones cuya confirmación conviene dejar explícita

| # | Decisión | Recomendación | Impacto si se elige la alternativa |
|---|---|---|---|
| D1 | ¿Qué pasa con tenants existentes en `farmacia`? | Migrar a `retail` con pack retail + `inventario_lotes` activo como add-on; conservar datos y auditoría en `pack_migraciones`. | Si no hay que migrarlos, archivar/exportar y cerrar el tenant con el flujo de ciclo de vida existente. |
| D2 | ¿Qué pasa con tenants existentes en `belleza`/`dental`? | No hay vertical equivalente: exportar datos, mantener en cuarentena/archivo y no permitir nuevas altas ni activaciones. | Solo es viable eliminarlos si no existen en ningún entorno con datos que conservar. |
| D3 | ¿Se conserva `inventario_lotes`? | Sí, como add-on opcional de `retail` (inactivo por defecto). | Si se retira, desaparece `inventario_lotes` del catálogo y de `features.rs`; mayor limpieza pero farmacia no se puede migrar conservando lotes. |
| D4 | ¿Se retira `scheduling-service`? | Recomendado retirarlo si no hay un caso de flota confirmado. `flota` ya tiene `agenda_recursos` como add-on inactivo, pero ningún pack de `retail`/`flota` lo activa. | Mantenerlo como servicio opcional de flota reduce el tamaño del cambio, pero conserva una capacidad que solo usaban belleza/dental. |
| D5 | ¿Se eliminan filas históricas de `identity.verticales`/`packs` o se dejan inactivas? | Primera fase: inactivar (`activo=false`) + guardas. Fase posterior: borrar solo tras verificar cero referencias, con backup. | Borrar en el primer despliegue exige haber migrado/archivado antes a todos los tenants y packs referenciados. |
| D6 | ¿Se mantiene `pack_retail` v1? | Sí como fila histórica/deprecada (ya lo hace ADR-0057); no se ofrece en onboarding. | Eliminarlo requiere otra migración de packs y revisar `qa-harness`/fixtures que aún lo usan. |
| D7 | ¿Qué respuesta da `POST /api/v2/packs/verticales`? | Eliminar la ruta (404/405). Alternativa: responder `403`/`410` con `VERTICAL_NO_SOPORTADA`. | Si un cliente administrativo la invoca, conviene documentar la retirada en OpenAPI y avisar antes. |

> **Confirmación (2026-12-21):** D1–D7 se aprueban con la recomendación por
> defecto. La decisión queda fijada en
> [ADR-0059](./adr/0059-alcance-verticales-retail-flota.md).

---

## 2. Inventario del estado actual (evidencia encontrada)

### 2.1 Base de datos (`infra/db/init`)

Las verticales y packs actuales nacen en migraciones ya aplicadas; **no se
deben editar**, pero sirven de inventario:

| Archivo | Qué contiene hoy |
|---|---|
| `24_multi_vertical.sql` | Crea `identity.verticales`, `identity.capacidades`, `identity.vertical_capacidades`, `identity.empresa_capacidades`. Siembra las 5 verticales (`retail`, `farmacia`, `belleza`, `dental`, `flota`), capacidades base y defaults por vertical. Backfill de empresas a `retail`/`flota`. |
| `29_vertical_packs.sql` | Crea `identity.packs`, `identity.pack_capacidades`, columnas `empresas.pack_codigo/pack_version`. Siembra `pack_retail`, `pack_farmacia`, `pack_belleza`, `pack_dental`, `pack_flota`. |
| `30_pack_backfill.sql` | Asigna `pack_<vertical>` a empresas sin pack y registra auditoría en `identity.pack_migraciones`. |
| `32_pack_builder.sql` | Crea `identity.modelos_operacion` y `identity.pack_modelos`. Siembra modelos `comercio`, `comercio_trazable`, `servicios_agendados`, `logistica`, `mixto`. |
| `54_partes_registros.sql` | Asigna `historia_clinica` y `recetas` a la vertical `dental` y a su pack. |
| `61_registros_capacidad.sql` | Añade la capacidad genérica `registros` a todas las verticales/packs activos y a todas las empresas. |
| `63_gating_capacidades.sql` | Añade `operacion_campo` e `inteligencia_mercado` a todas las verticales activas; `operacion_campo` activo solo en `flota`. |
| `92_negocios_admin.sql` | Crea `identity.plantillas_roles` y siembra plantillas para `retail`, `farmacia`, `belleza`, `dental`, `flota`. |
| `99_logistica_pod.sql` | Añade `logistica_pod` a `flota` y `pack_flota`. |
| `99z_retail_packs.sql` | Crea los packs especializados de retail: `pack_retail_ecommerce` y `pack_retail_restaurante`; marca `pack_retail` como legacy. |
| `99z_retail_packs_legacy.sql` | Migra empresas/negocios de `pack_retail` a `pack_retail_ecommerce` y deja `pack_retail` como fila histórica marcada `legacy`/`deprecated`. |
| `99z_retail_packs_servicios.sql` | Permite productos y servicios en los packs especializados de retail. |
| `99z_reservas_onsite.sql` | Activa `fulfillment_onsite` para `belleza` y `dental`. |
| Varias (`58`, `69`, `70`, `71`, `74`, `86`, `93`, `99_*`) | Añaden capacidades nuevas a todas las verticales/packs activos (crédito, digital, contratos, suscripciones, mesas, fidelización, analítica, facturación electrónica, reseñas, etc.). Al retirar verticales hay que eliminar sus asignaciones. |

**Conclusión DB**: una migración nueva debe dejar el catálogo activo en dos
verticales a pesar de que las migraciones antiguas siguen sembrando cinco.
El test `scripts/integration/vertical-packs.test.mjs` y
`scripts/integration/esquema.mjs` aplican solo un subconjunto de
migraciones; hay que actualizarlos para que la BD de integración también
termine en el estado final soportado (o cargar la nueva migración en su
lista).

### 2.2 `identity-service` (código Rust)

| Archivo | Punto que hoy permite el modelo amplio |
|---|---|
| `src/dominio/packs/mod.rs` | Tests usan `pack_belleza` como ejemplo de código de pack. |
| `src/dominio/packs/escritura.rs` | `crear_vertical()` inserta cualquier vertical si el modelo existe; `crear()` acepta cualquier `vertical_codigo` activa y capacidades disponibles en esa vertical. |
| `src/dominio/packs/lectura.rs` | `listar_verticales()` devuelve todas las activas; `listar(vertical)` filtra por cualquier vertical recibida. |
| `src/http/packs.rs` | `GET /api/v2/packs/verticales`, `POST /api/v2/packs/verticales` (`crear_vertical`), `POST /api/v2/packs` y `GET /api/v2/packs?vertical_id=` sin allowlist. Tests usan `pack_retail`/`retail`. |
| `src/http/mod.rs` | Registra `POST /api/v2/packs/verticales` junto al `GET`. |
| `src/dominio/empresas/creacion.rs` | Valida `vertical` solo como `es_codigo_segmento` y luego exige que `pack` exista y coincida con la vertical. |
| `src/dominio/empresas/packs.rs` | `resolver_pack()` resuelve pack activo y valida coincidencia con la vertical actual de la empresa, pero sin allowlist de verticales. |
| `src/dominio/negocios.rs` | `crear()` acepta cualquier vertical con pack activo coincidente; `plantillas(vertical_id)` consulta cualquier vertical. |
| `src/http/onboarding.rs` | Normaliza `vertical`/`pack` del payload y llega a `Empresas::crear`; test con `belleza`/`pack_belleza`. |
| `src/dominio/features.rs` | Mapea capacidades retiradas: `agenda_recursos`, `historia_clinica`, `recetas` (y `inventario_lotes` si se decide retirar). |
| `src/dominio/registros.rs` | Mapea tipos clínicos a capacidades `historia_clinica`/`recetas`; `src/http/registros.rs` usa `historia_clinica` como ejemplo. |
| `src/seed.rs` | Siembra el tenant de plataforma con `vertical_id='flota'` y `pack_flota` (compatible; solo revisar que siga aplicando tras la limpieza). |
| `tests/http_auth.rs` | ~6.000 líneas; contiene tests que crean verticales por API (`debe_gestionar_packs_y_verticales`), usan `farmacia`/`pack_farmacia` y `belleza` como fixtures. |
| `README.md` | Documenta packs, verticales, roles, registros y endpoints amplios. |
| `service.json` | Descripción y capacidades; revisar si cambia el alcance de capacidades. |

### 2.3 `api-gateway` y contrato

- `packages/api-gateway/src/policy.rs`: permite `GET` y `POST` para
  `/api/v2/packs/(modelos-operacion|verticales)`. Si se elimina el `POST`,
  actualizar la policy y sus tests.
- `docs/openapi/identity-service/public.openapi.json`: contiene ejemplos
  `pack_belleza`, `farmacia_centro`, `farmacia`, `pack_farmacia`,
  `historia_clinica` y la operación `POST /api/v2/packs/verticales`.
  `docs/openapi/identity-service/internal.openapi.json` también debe
  revisarse si expone algo relacionado.
- `docs/api/core-engine.openapi.json` y
  `docs/api/core-engine.internal.openapi.json`: son agregados; se regeneran
  con `npm run swagger:export` (gate G-8 exige que el diff quede limpio).
- `packages/api-gateway/src/http/mod.rs`, `proxy.rs`, `policy.rs` incluyen
  el OpenAPI público embebido; cualquier cambio de rutas debe ir
  acompañado de la regeneración del agregado y de los tests de gateway.

### 2.4 Scripts, tests y CI

| Archivo | Qué cambiar |
|---|---|
| `scripts/rules/architecture/agnosticismo.test.mjs` | `VERTICALES` contiene las 5; el test `R-AR-5` exige `historia_clinica`/`recetas` en migraciones; el test del pack builder exige `pub async fn crear_vertical` y capacidad de crear verticales. Además, hoy solo inspecciona `.ts`, aunque el repo es Rust: conviene adaptarlo a `.rs` para que la regla sea efectiva. |
| `scripts/integration/vertical-packs.test.mjs` | Espera 5 verticales/packs (`pack_belleza`, `pack_dental`, `pack_farmacia`, `pack_flota`, `pack_retail`) y verifica capacidades de farmacia/belleza. Aplica solo `['01_esquemas.sql','01e_adr25_empresas.sql','24_multi_vertical.sql','29_vertical_packs.sql','30_pack_backfill.sql']`. |
| `scripts/integration/esquema.mjs` | Su lista `MIGRACIONES` aplica 24/29/etc. y deja la BD de integración con las 5 verticales. Debe quedar en estado final soportado o cargar la nueva migración. |
| `scripts/tools/multi-vertical-check.mjs` | Valida packs/regiones/migraciones/capacidades, pero no valida que la vertical de empresas/negocios/packs sea una de las soportadas. Hay que extenderlo. |
| `scripts/tools/multi-vertical-check.test.mjs` | Añadir casos de vertical no soportada (empresa, negocio, pack activo). |
| `scripts/tools/smoke-verticals.mjs` | E2E actual: crea tenant `belleza`/`pack_belleza` y hace parte/recurso/disponibilidad/cita; luego flota. Reescribir la parte belleza como retail y añadir cheques negativos. |
| `.github/workflows/e2e.yml` | Paso/comment "Run beauty and fleet E2E flows"; actualizar nombre y expectativa. |
| `.github/workflows/ci.yml` | Paso `multi-vertical:check`; renombrar/ajustar descripción si aplica. |
| `scripts/config/db-migrations.json` | Registrar la(s) migración(es) nueva(s) con `npm run db:migrations -- --update`. |
| `scripts/config/project.mjs` | Lista de scopes de commit incluye `scheduling-service`; quitar solo si se retira el servicio. |
| `scripts/tools/openapi-responses.test.mjs` | Lista `scheduling-service`; quitar si se retira el servicio. |
| `qa-harness/README.md`, `qa-harness/src/runner/runner.js` | Usan `pack_retail` (legacy, sigue soportado); opcional alinear a `pack_retail_ecommerce` por ADR-0057. |
| `security/k6/order-flow.js` | Usa `retail`/`pack_retail`; compatible. |

### 2.5 Documentación y blueprints

- `README.md`: describe 5 verticales, packs, tabla de casos de uso
  (`farmacia`, `belleza`, `dental`), tabla de verticales/capacidades,
  ejemplo de creación dinámica de `tecnologia_reparacion` y referencias a
  `demo:verticals` (belleza y flota).
- `packages/README.md`: ejemplos de rubros, tabla de capacidades con
  `historia_clinica`/`recetas`.
- `packages/identity-service/README.md`: verticales/packs/roles/registros,
  endpoints `POST /packs/verticales`, ejemplos y errores.
- `packages/scheduling-service/README.md`: describe agenda para
  belleza/dental/taller; actualizar o retirar según D4.
- `docs/architecture/01-principios-y-estilo.md` (lista de verticales),
  `02-contrato-de-servicio.md` (ejemplo `farmacia-service`),
  `04-guia-nuevo-servicio.md` ("farmacia, belleza, flota"),
  `catalogo-servicios.md` (generado por `npm run architecture:report`).
- `docs/runbook-multi-vertical.md`: habla de tres pilotos
  (farmacia/retail, belleza, flota), lista suites que hoy no existen todas
  en `scripts/integration` y cita `demo:verticals` con belleza.
- `docs/blueprints/tecnologia-reparacion.md` y
  `docs/blueprints/tecnologia-reparacion.pack.json`: ejemplo de vertical
  dinámica; deja de ser válido al cerrar `POST /packs/verticales`.
- `docs/adr/0001-plataforma-multi-vertical.md` y
  `docs/adr/0057-packs-retail-especializados.md`: históricos; no reescribir,
  añadir ADR nueva que los enmiende y actualizar índice `docs/adr/README.md`.
- `docs/decisiones.md`: referencia histórica ADR-44; añadir nota a la nueva
  ADR.
- **No tocar** `docs/audits/*` históricos ni migraciones antiguas: son
  evidencia.

### 2.6 Cambios sin commitear en el árbol de trabajo

Al momento de este plan, `git status` muestra cambios locales en
`api-gateway`, `finance-service`, `identity-service` y `orders-service`, y
dos migraciones sin trackear:

- `infra/db/supabase/migrations/20261221_01_finance_clientes_por_tienda.sql`
- `infra/db/supabase/migrations/20261221_02_finance_comprobantes_tienda.sql`
  (contiene `WHERE r.vertical_id IN ('retail', 'farmacia')` en la línea 42:
  debe pasar a considerar solo `retail` cuando se integre el alcance, o
  corregirse antes de aplicarla si aún no se aplicó).

**Acción de coordinación**: trabajar este refactor en un worktree/rama
limpia desde `develop`, o aislar y revisar primero esos cambios. No usar
`git add .` (R-GA-1). Si `20261221_02` ya se aplicó en algún entorno, no se
edita: se corrige con una migración nueva.

---

## 3. Modelo objetivo (estado final)

### 3.1 Verticales soportadas

- `identity.verticales`: solo `retail` y `flota` activas.
- `identity.packs` activos y ofrecidos:
  - **retail**: `pack_retail_ecommerce`, `pack_retail_restaurante`.
    `pack_retail` v1 se conserva como fila histórica/deprecada (no se
    ofrece en altas nuevas), salvo decisión contraria.
  - **flota**: `pack_flota` v1.
- Prohibido ofrecer o aceptar `farmacia`, `belleza`, `dental` o verticales
  creadas ad hoc.

### 3.2 Capacidades

| Capacidad | Decisión recomendada | Motivo |
|---|---|---|
| `catalogo_items`, `inventario_stock`, `codigo_barras`, `fulfillment_*`, `logistica_rutas`, `logistica_pod`, `operacion_campo`, `cotizaciones`, `facturacion`, `facturacion_electronica`, `liquidaciones`, `resenas_verificadas`, `analitica_negocios`, `inteligencia_mercado`, `mesas`, `contratos`, `suscripciones`, `ventas_credito`, `fidelizacion`, `registros`, `pagos`, `sala` | **Mantener** | Usadas por packs retail/flota o gating transversal. |
| `inventario_lotes` | **Mantener como add-on opcional de retail (inactivo por defecto)** (D3) | Permite migrar farmacia→retail sin perder lotes/FEFO; sigue siendo capacidad, no vertical. |
| `agenda_recursos` | **Retirar del catálogo activo** (D4) | Solo belleza/dental; en flota estaba inactiva. Si D4 = mantener scheduling, dejarlo solo como add-on opcional de flota. |
| `historia_clinica`, `recetas` | **Retirar del catálogo activo** | Exclusivas de salud (dental). Dejar los datos históricos en `identity.partes_registros` si existen. |

### 3.3 Modelos de operación

- Mantener `comercio` y `logistica`.
- Retirar/inactivar `comercio_trazable` y `servicios_agendados` (asociados a
  farmacia y belleza/dental). `mixto` solo se mantiene si se confirma que
  algún pack retail/flota lo usará; por defecto inactivar en el catálogo.

### 3.4 Invariantes verificables

1. `SELECT codigo FROM identity.verticales WHERE activo = true` devuelve
   exactamente `{retail, flota}`.
2. `SELECT DISTINCT vertical_codigo FROM identity.packs WHERE activo = true`
   es subconjunto de `{retail, flota}` y los packs activos permitidos son
   los esperados.
3. Ninguna empresa ni negocio activo tiene `vertical_id` fuera de
   `{retail, flota}`; todo tenant en vertical retirada tiene una fila de
   auditoría en `identity.pack_migraciones` con estado resuelto
   (`aplicado`) o una remediación documentada.
4. `GET /api/v2/packs/verticales` devuelve solo las dos verticales activas.
5. `POST /api/v2/packs/verticales` no crea verticales; `POST /api/v2/packs`
   y cualquier alta/edición con vertical o pack no soportado falla con error
   estructurado (`VERTICAL_NO_SOPORTADA` / `PACK_INVALIDO` /
   `PACK_VERTICAL_INCOMPATIBLE` según el caso).
6. No existe código, script activo, OpenAPI ni documentación vigente que
   ofrezca o use como flujo válido farmacia/belleza/dental; las únicas
   apariciones permitidas son migraciones históricas, auditorías históricas
   y la ADR/plan que documentan la retirada.

---

## 4. Estrategia de datos y migraciones

### 4.1 Consultas de preflight (ejecutar en réplica/lectura antes de tocar)

```sql
-- Verticales y packs actuales
SELECT codigo, activo FROM identity.verticales ORDER BY codigo;
SELECT codigo, version, vertical_codigo, activo FROM identity.packs ORDER BY 3, 1, 2;

-- Tenants afectados por vertical
SELECT vertical_id, COUNT(*) AS empresas
  FROM identity.empresas
 GROUP BY vertical_id
 ORDER BY 1;
SELECT vertical_id, COUNT(*) AS negocios
  FROM identity.negocios
 GROUP BY vertical_id
 ORDER BY 1;

-- Empresas en verticales no soportadas, separando activas de históricas/archivadas
SELECT id, nombre, vertical_id, pack_codigo, pack_version, estado
  FROM identity.empresas
 WHERE vertical_id NOT IN ('retail', 'flota')
 ORDER BY estado, vertical_id, creado_en;

SELECT n.id, n.empresa_id, n.codigo, n.vertical_id, n.pack_codigo, n.pack_version
  FROM identity.negocios n
 WHERE n.vertical_id NOT IN ('retail', 'flota')
    OR n.pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental');

-- Asignaciones y plantillas que se retirarán
SELECT vertical_codigo, COUNT(*) FROM identity.vertical_capacidades
 WHERE vertical_codigo NOT IN ('retail', 'flota') GROUP BY 1;
SELECT pack_codigo, pack_version, COUNT(*) FROM identity.pack_capacidades
 WHERE pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental') GROUP BY 1,2;
SELECT vertical_id, codigo FROM identity.plantillas_roles
 WHERE vertical_id NOT IN ('retail', 'flota') ORDER BY 1,2;

-- Auditoría de migraciones pendiente
SELECT estado, COUNT(*) FROM identity.pack_migraciones GROUP BY estado;
SELECT empresa_id, vertical_origen, pack_codigo, pack_version, estado, detalles
  FROM identity.pack_migraciones
 WHERE estado <> 'aplicado'
    OR vertical_origen NOT IN ('retail', 'flota');

-- Referencias a capacidades a retirar (para dimensionar)
SELECT 'vertical_capacidades' AS tabla, vertical_codigo AS ambito, capacidad_codigo, activo
  FROM identity.vertical_capacidades
 WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos', 'inventario_lotes')
UNION ALL
SELECT 'pack_capacidades', pack_codigo || '@' || pack_version, capacidad_codigo, activo
  FROM identity.pack_capacidades
 WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos', 'inventario_lotes');

-- Uso real de capacidades clínicas/agenda en empresas (datos a preservar)
SELECT capacidad_codigo, COUNT(*) AS empresas_activas
  FROM identity.empresa_capacidades
 WHERE activo AND capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')
 GROUP BY 1;
```

### 4.2 Migración nueva — reglas

1. **No editar** `24`, `29`, `30`, `32`, `54`, `61`, `63`, `92`, `99*` ni
   ninguna migración ya aplicada.
2. Crear una migración nueva en
   `infra/db/supabase/migrations/AAAAMMDD_NN_alcance_verticales_retail_flota.sql`
   (o el nombre que corresponda al siguiente contador disponible; `apply.sh`
   la aplica después de init/RLS/endurecimiento). Registrarla con:
   ```bash
   npm run db:migrations -- --update
   ```
   Alternativa si se necesita que una BD creada solo con
   `docker-entrypoint-initdb.d` ya nazca limpia: el runner `db-migrate`
   también ejecuta `apply.sh` en `dev/stage/prod`, y las fixtures de
   integración deben cargar la migración explícitamente.
3. La migración debe ser **idempotente** (`IF EXISTS`/`ON CONFLICT`/
   `to_regclass` para tablas que no existen en fixtures parciales como
   `esquema.mjs`).
4. Hacer backup/verificar PITR antes de entornos con datos.

### 4.3 Contenido propuesto de la migración (fase 1: soft-retire + guardas)

```sql
BEGIN;

-- 1) Guardar auditoría mínima: dejar constancia en el log de migraciones
--    (el ledger registra el archivo). No se borran datos de tenants.

-- 2) Inactivar verticales y packs no soportados (conserva FKs históricas)
UPDATE identity.verticales
   SET activo = false
 WHERE codigo NOT IN ('retail', 'flota');

UPDATE identity.packs
   SET activo = false, actualizado_en = NOW()
 WHERE vertical_codigo NOT IN ('retail', 'flota');

-- 3) Retirar plantillas de roles de verticales no soportadas
DELETE FROM identity.plantillas_roles
 WHERE vertical_id NOT IN ('retail', 'flota');

-- 4) Retirar asignaciones de capacidades a verticales/packs no soportados
DELETE FROM identity.vertical_capacidades
 WHERE vertical_codigo NOT IN ('retail', 'flota');
DELETE FROM identity.pack_capacidades
 WHERE (pack_codigo, pack_version) IN (
   SELECT codigo, version FROM identity.packs
    WHERE vertical_codigo NOT IN ('retail', 'flota')
 );

-- 5) Capacidades exclusivas de verticales retiradas:
--    desactivar en el catálogo (según decisión D3/D4)
UPDATE identity.capacidades
   SET activo = false
 WHERE codigo IN ('historia_clinica', 'recetas', 'agenda_recursos');
-- Si D3 = conservar inventario_lotes como add-on opcional de retail:
INSERT INTO identity.vertical_capacidades
  (vertical_codigo, capacidad_codigo, config, activo)
VALUES ('retail', 'inventario_lotes', '{}'::jsonb, false)
ON CONFLICT (vertical_codigo, capacidad_codigo) DO NOTHING;

-- 6) marcar tenants pendientes de remediación (si existen)
INSERT INTO identity.pack_migraciones
  (empresa_id, vertical_origen, tipo_empresa_origen, modalidad_origen,
   pack_codigo, pack_version, capacidades_antes, capacidades_despues,
   estado, detalles)
SELECT e.id, e.vertical_id, NULL, NULL, e.pack_codigo, e.pack_version,
       (SELECT COUNT(*)::int FROM identity.empresa_capacidades ec WHERE ec.empresa_id = e.id),
       (SELECT COUNT(*)::int FROM identity.empresa_capacidades ec WHERE ec.empresa_id = e.id),
       'requiere_revision',
       jsonb_build_object('motivo', 'vertical_no_soportada', 'vertical', e.vertical_id)
  FROM identity.empresas e
 WHERE e.vertical_id NOT IN ('retail', 'flota')
ON CONFLICT (empresa_id) DO UPDATE
  SET estado = 'requiere_revision',
      detalles = EXCLUDED.detalles,
      migrado_en = NOW();

-- 7) Guardas de BD: impedir nueva creación/activación fuera de retail/flota.
--    Se permite conservar y desactivar filas históricas, pero no crearlas ni
--    reactivarlas.
CREATE OR REPLACE FUNCTION identity.fn_validar_vertical_soportada()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.codigo NOT IN ('retail', 'flota')
     AND (TG_OP = 'INSERT' OR NEW.activo) THEN
    RAISE EXCEPTION 'VERTICAL_NO_SOPORTADA: %', NEW.codigo USING ERRCODE = '23514';
  END IF;
  RETURN NEW;
END $$;
DROP TRIGGER IF EXISTS trg_verticales_soporte ON identity.verticales;
CREATE TRIGGER trg_verticales_soporte
  BEFORE INSERT OR UPDATE ON identity.verticales
  FOR EACH ROW EXECUTE FUNCTION identity.fn_validar_vertical_soportada();

CREATE OR REPLACE FUNCTION identity.fn_validar_pack_soporte()
RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.vertical_codigo NOT IN ('retail', 'flota')
     AND (TG_OP = 'INSERT' OR NEW.activo
          OR NEW.vertical_codigo IS DISTINCT FROM OLD.vertical_codigo) THEN
    RAISE EXCEPTION 'VERTICAL_NO_SOPORTADA: %', NEW.vertical_codigo USING ERRCODE = '23514';
  END IF;
  RETURN NEW;
END $$;
DROP TRIGGER IF EXISTS trg_packs_soporte ON identity.packs;
CREATE TRIGGER trg_packs_soporte
  BEFORE INSERT OR UPDATE ON identity.packs
  FOR EACH ROW EXECUTE FUNCTION identity.fn_validar_pack_soporte();

COMMIT;
```

> Nota: revisar que los triggers permitan la propia migración (por eso se
> crean después de inactivar las filas históricas), que no bloqueen cambios
> administrativos sobre filas históricas inactivas y que impidan
> `activo=true` en una vertical/pack no soportado. Añadir tests SQL de
> inserción y reactivación rechazadas. Además, `crear_vertical` debe
> desaparecer del código (defensa en profundidad).

### 4.4 Contenido propuesto — fase 2: limpieza dura (cuando no haya referencias)

Ejecutar solo después de que el preflight/remediación deje cero empresas y
negocios en verticales retiradas y cero referencias a packs retirados:

1. Borrar/archivar (según D5) `identity.pack_capacidades`,
   `identity.pack_modelos`, `identity.pack_regiones` asociados a packs
   retirados (varias FK ya tienen `ON DELETE CASCADE` desde `packs`; verificar
   `pack_regiones` que también referencia `packs` con cascada en
   `99_regiones_tributarias.sql`).
2. Borrar los packs retirados `pack_farmacia`, `pack_belleza`, `pack_dental`
   (o dejarlos inactivos si D5 elige conservarlos).
3. Borrar o dejar inactivas las verticales retiradas
   (`farmacia`, `belleza`, `dental`); si se borran y no quedan FKs, añadir
   `CHECK`:
   ```sql
   ALTER TABLE identity.verticales
     ADD CONSTRAINT verticales_soporte_check
     CHECK (codigo IN ('retail', 'flota'));
   ALTER TABLE identity.packs
     ADD CONSTRAINT packs_vertical_soporte_check
     CHECK (vertical_codigo IN ('retail', 'flota'));
   ```
4. Inactivar/borrar modelos operativos no usados (`comercio_trazable`,
   `servicios_agendados`; `mixto` según decisión).
5. Verificar que capacidades retiradas quedan `activo=false` y sin
   asignaciones en `vertical_capacidades`/`pack_capacidades`; conservar
   `identity.partes_registros` y cualquier dato clínico/agenda existente.
6. Actualizar `scripts/config/db-migrations.json` si se añade un segundo
   archivo.

### 4.5 Remediación de tenants existentes

Si el preflight devuelve filas fuera de `retail`/`flota`, **no** ejecutar la
limpieza dura ni borrar packs/verticales hasta resolverlos. Opciones por
vertical:

- **Farmacia → Retail**:
  1. Exportar/backup del tenant.
  2. Cambiar `identity.empresas.vertical_id='retail'` y
     `pack_codigo='pack_retail_ecommerce'` (o el pack retail que
     corresponda), y el negocio/negocios afectados.
  3. Reconstruir `empresa_capacidades`/`negocio_capacidades` con las
     capacidades del pack destino más los add-ons activos que se decidan
     conservar (por ejemplo `inventario_lotes` si D3 = sí).
  4. Actualizar/crear `identity.pack_migraciones` con
     `vertical_origen='farmacia'`, pack destino y
     `detalles={motivo:'migracion_vertical', ...}`, estado `aplicado`.
  5. Conservar roles existentes de la empresa (`identity.roles_empresa` ya
     son propios del tenant); revisar si se requiere mapear plantillas.
- **Belleza / Dental → sin vertical destino**:
  1. Notificar y exportar datos del tenant con el flujo de exportación
     existente (`/empresas/:id/exportacion`) o herramienta admin.
  2. Pasar el tenant a cuarentena/archivo usando el ciclo de vida existente
     (`estado='inactiva'`/`suspendida` y/o solicitud de eliminación según
     corresponda) y registrarlo en `pack_migraciones` con
     `requiere_revision` hasta el cierre formal, sin borrar tablas de
     dominio ni datos históricos.
  3. Si producto decide cerrar definitivamente, usar el flujo de ciclo de
     vida/eliminación de tenant existente (`99_tenant_eliminacion.sql`) con
     evidencia; no hacer `DELETE` manual de datos de negocio.
  4. Si se conservan filas históricas de tenants archivados que aún apuntan
     a la vertical/pack retirados, la limpieza dura de la sección 4.4 no se
     puede ejecutar todavía: se mantiene la soft-retirada (filas de catálogo
     inactivas) y `multi-vertical-check` debe aceptar esas filas solo cuando
     estén inactivas/archivadas y con auditoría de remediación; nunca
     tenants activos.

**Criterio de salida de remediación**:
`npm run multi-vertical:check` en verde y consultas del preflight devuelven
cero filas fuera de las dos verticales soportadas (salvo históricos
explícitamente archivados/desactivados de packs legacy de retail).

### 4.6 Rollback

- **Antes**: backup lógico/verificado y ventana con PITR disponible.
- La migración fase 1 solo inactiva catálogo, borra asignaciones de
  catálogo retirado y añade triggers; se puede revertir desactivando
  triggers y restaurando las filas de catálogo desde backup o desde las
  semillas históricas si fuera imprescindible (estas operaciones son de
  catálogo, nunca de datos de tenants).
- La limpieza dura (borrado de filas de catálogo) exige backup/restore o
  migración inversa que recree las filas desde el backup. Desplegar en dos
  releases (guardas/soft-retire → remediación → limpieza dura) para que un
  rollback de aplicación no dependa de filas ya borradas.
- En aplicación: liberar primero la allowlist en `identity` manteniendo
  lectura de datos históricos; si hay que volver atrás, el rollback de app
  debe coordinarse con la BD (no desplegar código viejo que cree verticales
  si los triggers/constraints ya están activos).

---

## 5. Fases de ejecución detalladas

### Fase 0 — Preparación y congelamiento (0,5–1 día)

**Objetivo**: partir de una base verde y aislar el trabajo de los cambios
locales existentes.

- [ ] Crear rama/worktree desde `develop` (por ejemplo
      `feat/verticales-retail-flota` o serie de PRs por fase). No mezclar
      con los cambios sin commitear de `finance/api-gateway/orders/identity`.
- [ ] Revisar y resolver el `farmacia` de
      `infra/db/supabase/migrations/20261221_02_finance_comprobantes_tienda.sql`
      (si es nueva, cambiar a `WHERE r.vertical_id = 'retail'`; si ya está
      aplicada en algún entorno, crear migración correctiva).
- [ ] Ejecutar baseline y guardar salida/estado:
  ```bash
  npm ci
  npm run lint
  npm run rules:check
  npm run architecture:check
  npm run db:migrations
  npm run test:engine
  npm run test:smoke
  ```
- [ ] Ejecutar consultas de preflight de la sección 4.1 en los entornos que
      correspondan y decidir D1–D7 con producto.
- [ ] Congelar una copia de `docs/openapi/` / `docs/api/` para comparar el
      diff de contrato.
- [ ] Confirmar si algún frontend/cliente consume `POST /packs/verticales`,
      `GET /packs?vertical_id=farmacia` o ejemplos de verticales retiradas.

**Criterio de salida**: baseline documentado, decisiones D1–D7 cerradas y
entorno de datos auditado.

---

### Fase 1 — ADR y contrato funcional (0,5–1 día)

**Objetivo**: fijar la decisión arquitectónica y los contratos antes de
tocar código.

- [ ] Crear `docs/adr/0059-alcance-verticales-retail-flota.md` (siguiente
      número libre tras 0058) con:
  - contexto y motivación (reducir superficie operativa y de
    mantenimiento);
  - decisión: solo `retail` y `flota`; lista de packs y capacidades
    soportadas; retiro de creación dinámica de verticales;
  - enmienda explícita a `ADR-0001` (deja de haber pilotos
    farmacia/belleza/dental) y relación con `ADR-0057` (retail mantiene sus
    packs especializados);
  - política de datos para tenants existentes (D1/D2: migrar farmacia,
    exportar/archivar belleza y dental);
  - consecuencias y criterios de aceptación;
  - proceso para añadir una vertical futura: nueva ADR + cambio explícito
    de allowlist en código/migración (no por API).
- [ ] Actualizar tabla índice `docs/adr/README.md` y añadir nota en
      `docs/decisiones.md` (ADR-44 histórico) apuntando a ADR-0059.
- [ ] Definir explícitamente contratos de error y semántica de endpoints:
  - `VERTICAL_NO_SOPORTADA` (400) para `POST /empresas`, onboarding,
    `POST /negocios`, `GET /packs?vertical_id=`, `GET /negocios/plantillas`,
    `POST /packs` con vertical no soportada.
  - `PACK_INVALIDO` / `PACK_VERTICAL_INCOMPATIBLE` para packs inactivos o de
    otra vertical.
  - `GET /api/v2/packs/verticales` → solo `retail` y `flota` activas.
  - `POST /api/v2/packs/verticales` → retirado (404/405; documentar en
    OpenAPI y AGENTS/README).
  - `POST /api/v2/packs` → permitido solo admin y solo `retail`/`flota`.
- [ ] Actualizar `docs/rules/architecture/03-conformidad.md` y
      documentación de `R-AR-5` si se añade la regla de allowlist de
      verticales (la regla de agnosticismo sigue vigente: fuera de identity
      no se ramifica por vertical).

**Criterio de salida**: ADR aprobada + semántica de API/errores acordada.

---

### Fase 2 — Migración de base de datos (1–2 días + ventana de datos)

**Objetivo**: que el catálogo activo de BD solo tenga `retail`/`flota` y
que la BD bloquee altas fuera de alcance sin perder datos.

- [ ] Crear la migración nueva (sección 4.3). Preferir nombre y ubicación
      documentados en 4.2; si se necesita una segunda migración de limpieza
      dura, crearla separada y con su propia ventana.
- [ ] Añadir `WITH`/guardas idempotentes y `to_regclass` para que la
      migración se pueda aplicar en fixtures parciales
      (`scripts/integration/esquema.mjs`, `vertical-packs.test.mjs`).
- [ ] Evaluar si se necesita tabla de auditoría adicional; si se crea
      cualquier tabla nueva, añadir `GRANT` y políticas RLS + actualizar
      `scripts/config/rls-baseline.json` si corresponde. (Recomendado:
      reutilizar `identity.pack_migraciones` y evitar tablas nuevas.)
- [ ] Ejecutar `npm run db:migrations -- --update` para actualizar el
      manifiesto.
- [ ] Actualizar fixtures de integración:
  - `scripts/integration/esquema.mjs`: incluir la nueva migración (lectura
    desde `infra/db/supabase/migrations/`) o asegurar el estado final de
    verticales/packs en la BD de test.
  - `scripts/integration/vertical-packs.test.mjs`: cargar la nueva
    migración en su lista `MIGRACIONES` y actualizar expectativas (solo
    verticales/packs soportados).
  - Revisar `scripts/integration/scheduling.test.mjs` y otros si dependen
    de semillas de verticales; no rompen por el cambio de catálogo, pero
    verificar.
- [ ] Añadir tests de integración nuevos (por ejemplo
      `scripts/integration/vertical-scope.test.mjs`):
  - `identity.verticales.activo` solo contiene retail/flota;
  - `identity.packs.activo` no contiene packs de verticales retiradas;
  - insertar/activar una vertical o pack no soportado falla por trigger;
  - `pack_migraciones` no tiene filas `requiere_revision` al cierre;
  - capacidades retiradas no están asignadas a verticales/packs activos.
- [ ] Validar en BD local efímera desde cero y en una copia con datos:
  ```bash
  sh infra/db/apply.sh
  sh infra/db/apply.sh   # segunda pasada idempotente
  ```
- [ ] Si el preflight detectó tenants: ejecutar/depurar el script de
      remediación (sección 4.5) antes de habilitar la limpieza dura; dejar
      evidencia en `identity.pack_migraciones`.

**Criterio de salida**: BD limpia desde cero y BD migrada terminan con
`activo=true` solo en retail/flota; `apply.sh` idempotente en verde; tests
de integración de BD pasan; no hay datos de tenants perdidos.

---

### Fase 3 — `identity-service`: allowlist y retiro del alta dinámica (2–3 días)

**Objetivo**: que todas las rutas de identidad rechacen verticales/packs no
soportados y que la API ya no permita crear verticales.

#### 3.1 Dominio

- [ ] Crear una fuente única de verdad en Rust (por ejemplo
      `src/dominio/verticales.rs` o helper en
      `src/dominio/packs/comunes.rs`):
      ```rust
      pub const VERTICALES_SOPORTADAS: &[&str] = &["retail", "flota"];
      pub fn validar_vertical_soportada(codigo: &str) -> Result<(), ApiError> { ... }
      ```
      con error `VERTICAL_NO_SOPORTADA` (código/mensaje estable).
- [ ] Aplicar la allowlist en:
  - `src/dominio/empresas/creacion.rs` antes de `resolver_pack` (normalizar
    trim/lowercase ya existe; validar allowlist).
  - `src/dominio/empresas/packs.rs::resolver_pack` (validar tanto la
    vertical solicitada como `pack.vertical_codigo`; evita bypass por
    `PATCH /empresas/:id/pack`).
  - `src/dominio/negocios.rs::crear` (antes de buscar pack) y
    `plantillas(vertical_id)` (rechazar vertical no soportada).
  - `src/dominio/packs/escritura.rs::crear` (validar `vertical_codigo` en
    allowlist antes de consultar `identity.verticales`, aunque la BD ya
    tenga trigger).
- [ ] Retirar `crear_vertical` de la superficie:
  - eliminar/aislar `Packs::crear_vertical` y el handler
    `http::packs::crear_vertical`;
  - retirar la ruta `POST /api/v2/packs/verticales` en `src/http/mod.rs`
    dejando solo `GET` (o cambiar a `get(packs::listar_verticales)`);
  - conservar `GET /api/v2/packs/verticales` pero filtrar además por
    allowlist y `activo=true` (defensa en profundidad).
- [ ] `http/packs.rs::listar`: si llega `vertical_id` no soportado,
      responder 400 `VERTICAL_NO_SOPORTADA` (no devolver lista vacía
      silenciosa); documentar en OpenAPI.
- [ ] `http/packs.rs::crear`: validar vertical allowlist; si la intención
      es reducir aún más el pack builder, decidir si se mantiene
      `POST /packs/modelos-operacion`; como mínimo no permitir crear
      verticales ni packs fuera de retail/flota. Actualizar tests de
      `http/packs.rs` que hoy esperan crear packs/verticales arbitrarios.
- [ ] `http/onboarding.rs`: la validación llega por `Empresas::crear`;
      añadir test explícito de rechazo. Actualizar fixture de test de
      `belleza`/`pack_belleza` a retail/flota.
- [ ] Revisar `src/dominio/features.rs`:
  - eliminar mappings de capacidades retiradas
    (`agenda_recursos`, `historia_clinica`, `recetas`, y
    `inventario_lotes` solo si D3 = retirar);
  - actualizar test `debe_mapear_las_capacidades_conocidas`.
- [ ] Revisar `src/dominio/registros.rs` y `src/http/registros.rs`:
  - si se retiran `historia_clinica`/`recetas`, quitar el mapeo clínico o
    redirigir a `registros` según decisión; conservar lectura/exportación de
    datos históricos si existen;
  - reemplazar ejemplos `"historia_clinica"` por un tipo genérico
    (`"nota"`, `"inspeccion"`).
- [ ] `src/dominio/packs/mod.rs`: actualizar tests para usar `pack_retail`/
      `pack_flota`/`pack_retail_ecommerce` y añadir caso de vertical no
      soportada.
- [ ] `src/seed.rs`: confirmar que sigue creando tenant plataforma con
      `flota`/`pack_flota`; no requiere cambios funcionales si el pack sigue
      activo.

#### 3.2 Tests Rust

- [ ] Actualizar `packages/identity-service/tests/http_auth.rs`:
  - `debe_gestionar_packs_y_verticales` (línea ~1004): ya no debe crear una
    vertical `vert_*`; reescribirlo para:
    - verificar `GET /packs/verticales` devuelve exactamente retail/flota;
    - verificar que `POST /packs/verticales` falla (404/405) o que
      `POST /packs` con `vertical_codigo` no soportada falla con
      `VERTICAL_NO_SOPORTADA`;
    - verificar pack builder permitido dentro de retail/flota si se conserva.
  - Tests con `farmacia` en `debe_crear_negocios_y_acotar_roles_e_invitaciones`
    (~4799, ~5081) y `debe_cambiar_y_conservar_el_negocio_activo_de_la_sesion`
    (~5241): cambiar fixture a un segundo negocio retail con pack retail
    permitido o a flota, preservando el objetivo del test (multi-negocio,
    plantillas, cambio de negocio activo). Añadir caso negativo con
    `farmacia`/`belleza`/`dental` esperando `VERTICAL_NO_SOPORTADA`.
  - Mantener y revisar tests de packs retail especializados
    (`debe_separar_las_features_de_los_packs_retail_especializados`,
    `debe_migrar_el_tenant_legacy_al_pack_retail_ecommerce`, etc.).
- [ ] Añadir tests unitarios en `src/dominio/...` para
      `validar_vertical_soportada` y para los helpers de migración de pack.
- [ ] Ejecutar `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`
      y `cargo test` en `packages/identity-service` (con
      `TEST_DATABASE_URL` para tests `*_pg`/`*_http`).
- [ ] Si D4 retira `agenda_recursos`: revisar cualquier test de identity que
      la use (`features.rs`); si D3 conserva `inventario_lotes`, actualizar
      docs/tests que lo describían como solo farmacia.

#### 3.3 OpenAPI de identity

- [ ] Editar la fuente versionada
      `docs/openapi/identity-service/public.openapi.json`:
  - quitar la operación `POST /api/v2/packs/verticales`;
  - actualizar ejemplos `pack_belleza`, `farmacia_centro`, `farmacia`,
    `pack_farmacia`, `historia_clinica` a ejemplos retail/flota/genéricos;
  - añadir enum `["retail","flota"]` a campos de vertical donde aplique y
    documentar errores 400 de vertical no soportada;
  - actualizar descripciones de packs/verticales/features.
- [ ] Revisar `docs/openapi/identity-service/internal.openapi.json` si
      corresponde.
- [ ] Ejecutar `npm run swagger:export` y verificar que solo cambian los
      agregados esperados; revisar tests `scripts/tools/openapi-*.test.mjs`.

**Criterio de salida**: ningún endpoint permite crear/operar verticales no
soportadas; tests Rust verdes; OpenAPI/agregados sincronizados.

---

### Fase 4 — `api-gateway` y política de rutas (0,5–1 día)

- [ ] Actualizar `packages/api-gateway/src/policy.rs` para retirar el
      permiso `POST` de `/api/v2/packs/verticales` (mantener `GET` si se
      conserva el listado). Revisar la regla contigua de
      `/api/v2/packs/(modelos-operacion|verticales)` y la política de
      `POST /api/v2/packs`.
- [ ] Revisar tests de políticas/OpenAPI del gateway (incluye tests que
      cargan `docs/api/core-engine.openapi.json` embebido): actualizar si
      referencian la ruta retirada.
- [ ] Coordinar con los cambios locales ya existentes en
      `packages/api-gateway/src/auth.rs` y `policy.rs` (no sobrescribir).
- [ ] Verificar que el proxy genérico de `/api/v2/packs` no necesita cambios
      de routing si solo se elimina una operación.

**Criterio de salida**: `cargo test` de gateway en verde y contrato de
rutas consistente con OpenAPI.

---

### Fase 5 — Simplificación de capacidades y servicios (condicional)

> Ejecutar por separado y solo tras confirmar D3/D4. No mezclar con la
> migración de alcance si se quiere mantener el cambio pequeño y reversible.

#### 5.1 `inventario_lotes` como add-on de retail (si D3 = conservar)

- [ ] Migración: añadir `(retail, inventario_lotes)` a
      `identity.vertical_capacidades` con `activo=false`; revisar si se
      añade también a `pack_retail_ecommerce`/`pack_retail_restaurante` como
      add-on inactivo (decisión de producto; al menos debe poder activarse
      desde add-ons).
- [ ] Verificar activación de add-ons (`identity-service/src/dominio/capacidades/addons.rs`)
      y `features.rs`; no romper `pricing-service`/`inventory-service` que
      exigen `inventario_lotes`.
- [ ] Actualizar README de `inventory-service` y documentación de
      capacidades para indicar que es add-on opcional de retail.

#### 5.2 Retiro de capacidades clínicas y de agenda (si D4 = retirar)

- [ ] Confirmar tratamiento de datos existentes en
      `identity.partes_registros` y `scheduling.*`: conservar tablas/datos
      históricos; no borrar tablas en la misma migración de catálogo.
- [ ] `identity-service`: quitar mappings de `historia_clinica`, `recetas`,
      `agenda_recursos` de `features.rs`; limpiar mapeos en
      `registros.rs`/`http/registros.rs`; actualizar tests y OpenAPI.
- [ ] `inventory-service`, `pricing-service`, `item-service` si quedan
      referencias a lotes que no se conservan (si D3 = retirar):
      desactivar/limpiar código y `service.json`, tests y docs; revisar
      `scripts/config/architecture-baseline.json` por si cambia deuda
      `cross-schema`.
- [ ] `scripts/rules/architecture/agnosticismo.test.mjs`: quitar
      `historia_clinica`/`recetas` de la lista de capacidades base exigidas
      en migraciones (si dejan de estar en el catálogo activo; las
      migraciones históricas seguirán conteniendolas, pero la regla debe
      reflejar el modelo actual).
- [ ] Añadir/actualizar tests de integración de capacidades retiradas: una
      capacidad inactiva no se puede activar en un pack ni usar en un
      endpoint (error `CAPACIDAD_NO_ACTIVA`/`CAPACIDAD_NO_DISPONIBLE`).

#### 5.3 Retiro de `scheduling-service` (si D4 = retirar el servicio)

Checklist completo para no dejar referencias rotas:

- [ ] Verificar que ningún flujo retail/flota usa scheduling:
  - `orders-service` usa scheduling solo para `tipo_orden='reserva'`
    (`src/checkout/ejecutar.rs`, `src/clients/consultas.rs`,
    `src/clients/mod.rs`, `src/config.rs`, `src/checkout/mod.rs` tests);
  - `api-gateway` lo referencia en `config.rs`, `proxy.rs`,
    `readiness.rs`, `policy.rs`, `service.json`, tests de metrics/logs;
  - `scripts/integration/scheduling.test.mjs` prueba el esquema/servicio.
  Si se retira, hay que decidir también el futuro de `tipo_orden='reserva'`
  y `fulfillment='onsite'` (probablemente requieren otra ADR o se mantienen
  como tipos de orden sin agenda; no eliminarlos sin análisis).
- [ ] Borrar `packages/scheduling-service/` (código, Dockerfile, README,
  `service.json`, tests) o dejarlo no desplegable; retirar su OpenAPI de
  `docs/openapi/scheduling-service/` para que `swagger:aggregate` no falle.
- [ ] Actualizar infraestructura y despliegue:
  - `docker-compose.dev.yml`, `docker-compose.yml`, `docker-compose.stage.yml`
    (servicio y comentarios "15 microservicios");
  - `.github/workflows/release.yml`, `promote.yml`, `stage-images.yml`
    (listas explícitas de servicios), `.github/dependabot.yml`;
  - `packages/api-gateway/service.json` (dependencia sync), `config.rs`,
    `proxy.rs`, `readiness.rs`, `policy.rs`, tests;
  - `packages/orders-service/service.json` y clientes/config si se elimina
    la integración;
  - `scripts/config/project.mjs` (scope `scheduling-service`),
    `scripts/tools/openapi-responses.test.mjs`;
  - `docs/architecture/catalogo-servicios.md` y
    `docs/architecture/matriz-eventos.md` (regenerar con
    `npm run architecture:report`).
- [ ] `docs/adr` nueva o enmienda que justifique retirar el servicio y qué
      pasa con `agenda_recursos`/`sala` y tablas `scheduling` (mantener datos
      históricos; no `DROP` sin backup/ADR).
- [ ] Ejecutar CI completo (matriz se deriva de `service.json`, así que
      borrar el manifiesto elimina el job automáticamente; revisar
      workflows con listas hardcodeadas).
- [ ] Rollback: mantener imagen/commit anterior y considerar dejar el
      servicio sin tráfico antes de borrar código.

**Criterio de salida**: decisión D3/D4 ejecutada sin romper retail/flota;
tests, compose y CI coherentes.

---

### Fase 6 — Scripts, CI y tests de alcance (1–2 días)

- [ ] `scripts/rules/architecture/agnosticismo.test.mjs`:
  - `VERTICALES = ['retail', 'flota']`;
  - añadir lista de verticales retiradas prohibidas en código/scripts
    activos;
  - adaptar `archivosDePaquetes()` a `.rs` de `src/` (hoy solo `.ts`, lo
    que hace la regla poco efectiva en este monorepo Rust) y excluir tests
    si se desea; validar que no aparezcan ramificaciones por vertical fuera
    de identity;
  - test de capacidades base: actualizar lista a capacidades soportadas
    (`catalogo_items`, `registros`, `operacion_campo`, etc.);
  - sustituir el test que exige `pub async fn crear_vertical` por uno que
    exija que **no exista** creación arbitraria de verticales y que exista
    la validación de allowlist (`VERTICAL_NO_SOPORTADA` / allowlist);
  - revisar el test de alta de empresa con `vertical_id`/`pack_codigo`
    obligatorios (sigue vigente).
- [ ] `scripts/tools/multi-vertical-check.mjs`:
  - añadir consultas de `identity.verticales` y `identity.negocios`;
  - extender `validarCierre({ verticales, negocios, ... })` para reportar:
    - vertical activa no soportada;
    - pack activo con vertical no soportada;
    - empresa/negocio con vertical no soportada o pack de otra vertical;
    - (si se desea) ausencia de `retail` o `flota`;
  - actualizar `scripts/tools/multi-vertical-check.test.mjs` con casos
    negativos y mantener compatibilidad del test base (incluir campos
    nuevos con valores por defecto vacíos para no romper llamadas
    existentes).
- [ ] `scripts/tools/smoke-verticals.mjs`:
  - reemplazar el bloque `Belleza` por un flujo `Retail` (por ejemplo alta
    de tenant con `pack_retail_ecommerce`, verificación de manifiesto/
    capacidades y un flujo mínimo de catálogo/stock; el flujo completo
    retail ya está en `smoke.mjs`);
  - añadir verificaciones negativas: `GET /packs/verticales` solo devuelve
    retail/flota; `POST /empresas` con `farmacia`/`pack_farmacia` devuelve
    4xx con código esperado; `POST /packs/verticales` no crea vertical;
  - conservar el flujo `Flota` (vehículo → ruta → parada) tal cual.
- [ ] `.github/workflows/e2e.yml`: renombrar paso/comentario "Run retail
      and fleet E2E flows"; si `demo:verticals` cambia de nombre, actualizar
      `package.json` y `scripts/cli.mjs`/README.
- [ ] `.github/workflows/ci.yml`: descripción del paso
      `multi-vertical:check` (el comando puede conservarse para no romper
      enlaces/herramientas).
- [ ] `scripts/integration/vertical-packs.test.mjs`:
  - nombre/test "los packs activos cubren las verticales soportadas";
  - expectativa de packs activos según migraciones cargadas (solo retail/
    flota; incluir packs retail especializados si se amplía la lista de
    migraciones del fixture);
  - sustituir chequeos de `pack_farmacia`/`pack_belleza` por:
    - `pack_flota` incluye `logistica_rutas`/`operacion_campo`/etc.;
    - `pack_retail_ecommerce`/`pack_retail_restaurante` según fixture;
    - `pack_farmacia`/`pack_belleza`/`pack_dental` no están activos.
- [ ] `scripts/integration/esquema.mjs`: incorporar la migración nueva en
      la carga de la BD de integración (o actualizar las expectativas del
      esquema); verificar que `npm run test:integration` termina con una BD
      donde `multi-vertical:check` pasa.
- [ ] `package.json`: actualizar `description` ("plataforma para verticales
      retail y flota" o equivalente) y, si aplica, nombre de script
      `demo:verticals` (mantener alias si se documenta).
- [ ] `qa-harness`: opcional alinear `pack_retail` → `pack_retail_ecommerce`
      y README; no es bloqueante porque `pack_retail` sigue existiendo como
      histórico.
- [ ] Buscar restos con (excluyendo `target/`, `node_modules/`, `.agents/`,
      `.archify/`, `.serena/` y `vendor/` para evitar artefactos/cachés):
  ```bash
  rg -n "farmacia|belleza|dental|tecnologia_reparacion|agenda_recursos|historia_clinica|recetas|pack_belleza|pack_farmacia|pack_dental" \
    --glob '!**/target/**' --glob '!node_modules/**' --glob '!.agents/**' \
    --glob '!.archify/**' --glob '!.serena/**' --glob '!vendor/**' \
    packages scripts .github README.md docs/architecture docs/runbook-*.md docs/blueprints
  ```
  (excepciones esperadas: migraciones históricas en `infra/db/init`,
  `docs/audits/*`, la nueva ADR/plan y menciones históricas de ADR-0001/
  0057; idealmente ninguna en código activo, OpenAPI ni docs de uso).

**Criterio de salida**: reglas, integración, smoke y CI reflejan y
defienden el alcance de dos verticales.

---

### Fase 7 — Documentación, OpenAPI y blueprints (1 día)

- [ ] `README.md`:
  - introducción/descripción: solo `retail` y `flota`; quitar ejemplos de
    farmacia/belleza/dental/taller/restaurante como vertical (aclarar que
    restaurante es pack dentro de retail);
  - tablas de verticales, packs y capacidades reducidas a lo soportado;
  - flujo de onboarding: packs `pack_retail_ecommerce`,
    `pack_retail_restaurante`, `pack_flota`;
  - reemplazar ejemplo `tecnologia_reparacion` por un ejemplo retail/flota
    o retirarlo;
  - actualizar `demo:verticals` (retail y flota) y comandos de pruebas.
- [ ] `packages/README.md`: solo retail/flota; actualizar tabla de
      capacidades (sin `historia_clinica`/`recetas`; añadir nota de
      `inventario_lotes` como add-on retail si D3).
- [ ] `packages/identity-service/README.md`: endpoints de packs/verticales
      (sin POST verticales), errores nuevos, templates de roles (solo
      retail/flota), ejemplos, registros, notas de packs retail.
- [ ] `packages/scheduling-service/README.md`: si D4 = mantener, actualizar
      su alcance (solo add-on opcional de flota); si D4 = retirar, se
      elimina con el paquete.
- [ ] `packages/inventory-service/README.md`: ajustar descripción de
      `inventario_lotes` si cambia de farmacia a add-on retail.
- [ ] `docs/architecture/01-principios-y-estilo.md` (lista de verticales),
      `04-guia-nuevo-servicio.md` (ejemplo de vertical),
      `02-contrato-de-servicio.md` (ejemplo negativo `farmacia-service`
      puede quedar como anti-ejemplo, pero revisar redacción).
- [ ] `docs/runbook-multi-vertical.md`: reescribir como runbook de alcance
      retail/flota o crear `docs/runbook-verticales-retail-flota.md` y
      actualizar enlaces:
      - preflight SQL de la sección 4.1;
      - remediación de tenants farmacia/belleza/dental;
      - verificación `multi-vertical:check`, `demo:verticals`;
      - rollback;
      - quitar pilotos belleza/farmacia y alinear la lista de suites con
        las que realmente existen en `scripts/integration` (hoy el runbook
        menciona suites que no están en el repo).
- [ ] `docs/blueprints/tecnologia-reparacion.md` y `.pack.json`: retirarlos
      del flujo activo (borrarlos o moverlos a un archivo histórico con
      nota "vertical no soportada; el alta dinámica de verticales fue
      retirada por ADR-0059").
- [ ] `docs/openapi/*` y `docs/api/*`: tras editar la fuente de identity y
      cualquier otro spec afectado, ejecutar `npm run swagger:export`;
      verificar que no queden ejemplos `farmacia_centro`, `pack_farmacia`,
      `pack_belleza`, `historia_clinica` en ejemplos vigentes.
- [ ] Regenerar catálogo de arquitectura:
      `npm run architecture:report` (y confirmar que
      `docs/architecture/catalogo-servicios.md`/matriz de eventos quedan
      sincronizados).
- [ ] Actualizar `docs/rules/test/README.md`/`06-estandares-cobertura.md` y
      `docs/rules/_meta/*` solo en la parte descriptiva del alcance
      (no reescribir histórico de auditoría); si se añade una regla nueva,
      documentarla en `docs/rules/architecture/03-conformidad.md`.
- [ ] No modificar `docs/audits/*` ni ADRs anteriores (salvo el índice
      `docs/adr/README.md` para añadir la nueva).

**Criterio de salida**: documentación y contratos solo anuncian `retail` y
`flota`; enlaces y comandos actualizados; agregados OpenAPI y catálogo sin
diff pendiente.

---

### Fase 8 — Verificación integral y despliegue (1–2 días)

#### 8.1 Comandos de verificación (en orden)

```bash
npm ci
npm run db:migrations

# Gobernanza y arquitectura
npm run lint
npm run rules:check
npm run architecture:check
npm run test:engine
npm run test:smoke

# Base de datos efímera + integración (requiere TEST_DATABASE_URL local)
sh infra/db/apply.sh
sh infra/db/apply.sh   # idempotencia
npm run test:integration
npm run multi-vertical:check

# Servicios Rust tocados (mínimo identity, gateway; si aplica, inventory/orders)
cd packages/identity-service
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cd ../api-gateway
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked

# Contratos generados
npm run swagger:export
git diff --exit-code docs/openapi docs/api docs/architecture
```

- [ ] Si hay entorno dev/stage completo:
  `docker compose -f docker-compose.dev.yml up -d --build`,
  `npm run demo`, `npm run demo:verticals`.
- [ ] Revisar logs del stack sin errores inesperados (`nivel:error`).
- [ ] Ejecutar `npm run release:check` / gates de release aplicables.

#### 8.2 Verificaciones manuales de API (contra gateway)

```bash
# Debe devolver solo retail y flota
curl -s -H "Authorization: Bearer $TOKEN" \
  http://localhost:8080/api/v2/packs/verticales

# Debe fallar (404/405 o error estructurado, según D7)
curl -s -o /tmp/resp -w "%{http_code}\n" -X POST \
  -H "Authorization: Bearer $ADMIN_TOKEN" \
  -H "content-type: application/json" \
  -d '{"codigo":"veterinaria","nombre":"Veterinaria","modelo_operacion":"comercio"}' \
  http://localhost:8080/api/v2/packs/verticales

# Debe fallar con VERTICAL_NO_SOPORTADA
curl -s -o /tmp/resp -w "%{http_code}\n" -X POST \
  -H "Authorization: Bearer $EMP_TOKEN" \
  -H "content-type: application/json" \
  -d '{"nombre":"Farmacia X","vertical_id":"farmacia","pack_codigo":"pack_farmacia"}' \
  http://localhost:8080/api/v2/empresas

# Retail y flota deben seguir funcionando
curl -s -H "Authorization: Bearer $TOKEN" \
  "http://localhost:8080/api/v2/packs?vertical_id=retail"
curl -s -H "Authorization: Bearer $TOKEN" \
  "http://localhost:8080/api/v2/packs?vertical_id=flota"
```

#### 8.3 Criterios de aceptación globales

- [ ] `identity.verticales` activas = `{retail, flota}`; no se pueden crear
      nuevas verticales por API ni por SQL (trigger/constraint).
- [ ] Packs activos = solo los de retail/flota; packs retirados inactivos/
      ausentes; altas nuevas solo con packs soportados.
- [ ] Empresas/negocios activos sin vertical retirada; si existían, todos
      remediados y auditados en `identity.pack_migraciones`; cero filas
      `requiere_revision` al cierre.
- [ ] `GET /packs/verticales`, `GET /packs?vertical_id`, onboarding,
      creación de negocios y pack builder rechazan verticales no
      soportadas con errores estructurados y tests que lo prueban.
- [ ] `npm run rules:check`, `architecture:check`, `test:integration`,
      `multi-vertical:check`, tests Rust tocados y `swagger:export` (diff
      limpio) en verde.
- [ ] `demo` y `demo:verticals` (retail + flota) en verde.
- [ ] Documentación y OpenAPI no anuncian verticales/capacidades retiradas;
      blueprint `tecnologia_reparacion` retirado; búsqueda de restos solo
      devuelve migraciones/auditorías/ADR históricos.
- [ ] Sin nuevos hallazgos altos/críticos de seguridad; cobertura de
      servicios tocados no baja de los umbrales de `service.json`;
      `baseline:guard` sin deuda nueva.

---

## 6. Matriz de riesgos y mitigaciones

| Riesgo | Probabilidad | Impacto | Mitigación |
|---|---|---|---|
| Tenants reales en farmacia/belleza/dental con datos que no se pueden perder | Media | Alto | Preflight SQL obligatorio + fase soft-retire + remediación antes de limpieza dura; backup/PITR; exportación para belleza/dental; auditoría en `pack_migraciones`. |
| Romper FKs al borrar verticales/packs aún referenciados | Media | Alto | Primero inactivar y bloquear altas; borrar solo con cero referencias; orden de borrado hijos→padres; tests en BD efímera. |
| Drift de migraciones por editar archivos ya aplicados | Alta si se improvisa | Alto | No editar init antiguos; archivo nuevo en `supabase/migrations`; `npm run db:migrations -- --update`; revisar checksum en CI. |
| Fixtures de integración con BD parcial (`esquema.mjs`, `vertical-packs.test.mjs`) fallan o dejan 5 verticales | Alta | Medio | SQL idempotente y tolerante a `to_regclass`; actualizar listas de migraciones de fixtures; ejecutar `multi-vertical:check` sobre la misma BD. |
| Tests Rust grandes (`http_auth.rs`) usan farmacia/belleza como fixtures y se rompen en masa | Alta | Medio | Estrategia mecánica: reemplazar fixtures por retail/flota conservando la intención; añadir tests negativos; ejecutar solo identity primero. |
| Conflicto con cambios locales sin commitear (gateway policy/auth, finance, orders, migraciones 20261221) | Alta | Medio | Trabajar en worktree/rama limpia; commit/revisión previa; corregir referencia a `farmacia` en la migración 20261221_02 antes de aplicarla. |
| OpenAPI agregado desincronizado (gate G-8) | Media | Medio | Editar fuente versionada + `npm run swagger:export`; ejecutar tests `openapi-*`; diff limpio. |
| Quedan referencias a verticales retiradas en docs/scripts/blueprints | Alta | Bajo/Medio | `rg` de control, actualizar README/runbook/blueprint, regla de agnosticismo ampliada a `.rs`/scripts. |
| Eliminar `inventario_lotes` rompe migración de farmacia o código de inventory/pricing | Media | Medio | D3 recomendada: conservarlo como add-on retail; si se retira, fase separada con pruebas de capacidades y sin borrar datos de tablas. |
| Eliminar `scheduling-service` rompe `orders-service` (`reserva`/`onsite`), gateway y CI | Alta si no se planifica | Alto | Fase condicional con checklist completo; decisión explícita sobre `tipo_orden='reserva'` y `onsite`; mantener esquema histórico; actualizar workflows con listas hardcodeadas. |
| Operación de tenants en vertical retirada durante despliegue | Media | Medio | Fase expand/contract: primero ocultar/rechazar altas y nuevas activaciones, comunicar a tenants, remediar, luego limpieza; monitorear errores 400/410. |
| Cambio de comportamiento para frontend/consumidores | Media | Medio | Documentar en ADR/OpenAPI; añadir tests de error; coordinar retirada de POST verticales y ejemplos; mantener GET de verticales/packs para selector. |

---

## 7. Orden de PRs sugerido

1. **PR-0 · docs**: este plan + ADR-0059 (y actualización de índice ADR).
2. **PR-1 · db**: migración soft-retire/guardas + manifiesto + fixtures de
   integración + tests SQL de alcance.
3. **PR-2 · identity**: allowlist, retiro de `crear_vertical`/POST, limpieza
   de `features.rs`/`registros.rs`, tests Rust, OpenAPI de identity y
   agregados.
4. **PR-3 · gateway**: política de rutas y tests.
5. **PR-4 · scripts/CI/E2E**: agnosticismo (Rust), multi-vertical-check,
   smoke-verticals retail/flota, workflows y docs de tests.
6. **PR-5 · docs**: READMEs, arquitectura, runbook, blueprint, regeneración
   de catálogo/OpenAPI si quedó algo pendiente.
7. **PR-6 · datos (si hay tenants)**: migración/remediación farmacia→retail y
   exportación/archivo belleza/dental + evidencia `pack_migraciones`, y
   después limpieza dura.
8. **PR-7 (opcional, D4) · scheduling-service/capacidades clínicas**:
   retirada aislada con su propia ADR/enmienda y checklist de infraestructura.

Cada PR debe pasar CI por sí solo; los PR-1 y PR-6 pueden requerir
coordinación de despliegue/ventana si hay entornos con datos.

---

## 8. Anexo: comandos útiles de búsqueda

```bash
# Verticales retiradas en código/scripts/docs activos
rg -n "farmacia|belleza|dental|tecnologia_reparacion" \
  --glob '!**/target/**' --glob '!node_modules/**' --glob '!.agents/**' \
  --glob '!.archify/**' --glob '!.serena/**' --glob '!vendor/**' \
  packages scripts .github README.md docs/architecture docs/runbook-*.md docs/blueprints

# Packs y capacidades retiradas
rg -n "pack_farmacia|pack_belleza|pack_dental|agenda_recursos|historia_clinica|recetas" \
  --glob '!**/target/**' --glob '!node_modules/**' --glob '!.agents/**' \
  --glob '!.archify/**' --glob '!.serena/**' --glob '!vendor/**' \
  packages scripts .github docs/openapi docs/api README.md docs/runbook-*.md

# Uso de endpoints a restringir
rg -n "packs/verticales|packs\?vertical_id|models-operacion|modelos-operacion" \
  --glob '!**/target/**' --glob '!node_modules/**' packages scripts docs

# Migraciones vigentes / hash
npm run db:migrations
```

### Comandos de aceptación de datos

```sql
-- Debe devolver retail y flota únicamente
SELECT codigo FROM identity.verticales WHERE activo = true ORDER BY codigo;

-- No debe devolver filas
SELECT codigo, vertical_codigo
  FROM identity.packs
 WHERE activo = true
   AND vertical_codigo NOT IN ('retail', 'flota');

-- No debe devolver filas (salvo, si D2 archiva tenants, únicamente filas
-- históricas estado <> 'activa' con auditoría de remediación; nunca activas)
SELECT id, vertical_id, estado
  FROM identity.empresas
 WHERE vertical_id NOT IN ('retail', 'flota');

-- No debe devolver filas
SELECT id, vertical_id
  FROM identity.negocios
 WHERE vertical_id NOT IN ('retail', 'flota');

-- Debe devolver cero pendientes al cierre
SELECT COUNT(*) FROM identity.pack_migraciones WHERE estado <> 'aplicado';
```
