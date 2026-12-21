# Runbook — alcance de verticales `retail` y `flota` (ADR-0059)

Este runbook cubre la migración al alcance soportado (`retail` y `flota`), la
remediación de tenants existentes en verticales retiradas y la verificación de
que el catálogo activo cumple ADR-0059. La migración es **forward-only**: no se
editan migraciones aplicadas ni se borran datos de tenants.

## Precondiciones

1. Confirmar backup/PITR del entorno objetivo antes de aplicar la migración.
2. Revisar la migración
   `infra/db/supabase/migrations/20261221_04_alcance_verticales_retail_flota.sql`
   (soft-retire + guardas) y su registro en `scripts/config/db-migrations.json`.
3. Ejecutar el preflight SQL de la sección 4.1 de
   [`docs/plan-verticales-retail-flota.md`](./plan-verticales-retail-flota.md)
   en una réplica de lectura y conservar la salida.
4. Confirmar que el despliegue usa imágenes actualizadas (ADR-0059) antes de
   exponer las altas a usuarios.

## Preflight y remediación de tenants

- **Vertical activa**: solo `retail` y `flota`. Cualquier vertical/pack fuera
  de la allowlist queda inactivo y no puede crearse ni reactivarse (triggers
  `trg_verticales_soporte` y `trg_packs_soporte`).
- **Farmacia → `retail`** (D1): migrar el tenant a `retail` con
  `pack_retail_ecommerce` o `pack_retail_restaurante` según su operación y
  activar `inventario_lotes` como add-on cuando necesite lotes/FEFO. Conservar
  la evidencia en `identity.pack_migraciones`.
- **Belleza y dental** (D2): no tienen vertical destino; exportar/archivar y
  impedir nuevas altas o activaciones, documentando la remediación en
  `identity.pack_migraciones`.

Consultas de control:

```sql
SELECT codigo, activo FROM identity.verticales ORDER BY codigo;
SELECT codigo, version, vertical_codigo, activo FROM identity.packs ORDER BY 3, 1, 2;

SELECT id, nombre, vertical_id, pack_codigo, pack_version, estado
  FROM identity.empresas
 WHERE vertical_id NOT IN ('retail', 'flota')
 ORDER BY estado, vertical_id;

SELECT id, empresa_id, codigo, vertical_id, pack_codigo, pack_version
  FROM identity.negocios
 WHERE vertical_id NOT IN ('retail', 'flota')
    OR pack_codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental');

SELECT empresa_id, vertical_origen, pack_codigo, pack_version, estado, detalles
  FROM identity.pack_migraciones
 WHERE estado <> 'aplicado'
    OR vertical_origen NOT IN ('retail', 'flota');
```

Una fila en `requiere_revision` detiene la promoción hasta completar la
remediación documentada. No se edita una migración ya aplicada (R-DB-6); un
cambio posterior se entrega como migración incremental nueva.

## Verificación automatizada

```bash
TEST_DATABASE_URL=postgres://core_engine_test:test_only@127.0.0.1:5432/core_engine_test \
  npm run test:integration
TEST_DATABASE_URL=postgres://core_engine_test:test_only@127.0.0.1:5432/core_engine_test \
  npm run multi-vertical:check
```

Suites de integración vigentes en `scripts/integration/`:

| Suite | Qué fija |
|---|---|
| `00-inventory-stock.test.mjs` | Proyección de stock y reservas de `inventory` |
| `00-item-items.test.mjs` | Fuente única de `item.items`, variantes e imágenes |
| `orders-types.test.mjs` | Tipos de orden y fulfillment por línea |
| `orders-tipos-retiro.test.mjs` | ADR-0060: `reserva` inactivo, guarda de BD y transiciones/fulfillment históricos |
| `field-rls.test.mjs` | Aislamiento RLS de las tablas de flota |
| `scheduling.test.mjs` | Solapamiento GiST del esquema histórico de agenda |
| `vertical-packs.test.mjs` | Packs activos y capacidades de `retail`/`flota` |
| `vertical-scope.test.mjs` | Allowlist, triggers de guarda y capacidades retiradas |

`multi-vertical:check` valida verticales activas, packs activos, regiones,
capacidades y que empresas/negocios no queden en verticales no soportadas. El
E2E de stack completo ejecuta `npm run demo` y `npm run demo:verticals`
(flujos `retail` y `flota`, incluidas comprobaciones negativas de alcance).

## Comprobaciones manuales de API

- `GET /api/v2/packs/verticales` devuelve exactamente `retail` y `flota`.
- `POST /api/v2/empresas`, onboarding y `POST /api/v2/empresas/:id/negocios`
  con una vertical fuera de la allowlist responden `400 VERTICAL_NO_SOPORTADA`.
- `GET /api/v2/packs?vertical_id=farmacia` y
  `GET /api/v2/negocios/plantillas?vertical_id=farmacia` responden
  `400 VERTICAL_NO_SOPORTADA`.
- `POST /api/v2/packs/verticales` está retirado (404/405; en el borde puede
  responder 403 por deny-by-default) y no crea verticales.
- Un pack inactivo o de otra vertical produce `PACK_INVALIDO` o
  `PACK_VERTICAL_INCOMPATIBLE`.
- Un tenant `retail` conserva catálogo/inventario y un tenant `flota` conserva
  rutas/vehículos; `inventario_lotes` solo se activa como add-on de `retail`.

## Rollback

No se revierte el historial de migraciones ni se ejecutan `DROP`/`DELETE`
destructivos (R-CD-5, R-DB-6). Ante un incidente:

1. Desactivar nuevas altas o capacidades afectadas y redesplegar la imagen
   anterior según `R-CD-13`.
2. Conservar las filas históricas y la evidencia de `pack_migraciones`.
3. Corregir con un hotfix o una migración incremental nueva revisada por ADR.

El detalle de decisiones D1–D7 y el plan de fases viven en
[`docs/adr/0059-alcance-verticales-retail-flota.md`](./adr/0059-alcance-verticales-retail-flota.md)
y [`docs/plan-verticales-retail-flota.md`](./plan-verticales-retail-flota.md).
