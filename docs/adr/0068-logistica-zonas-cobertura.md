# ADR-0068: Zonas de cobertura logística

- **Fecha**: 2026-12-29
- **Estado**: Aceptado
- **Ámbito**: `logistics-service`, API Gateway, PostgreSQL/RLS, frontend de logística
- **Referencias**: [ADR-0010](./0010-logistics-service-en-rust.md), [ADR-0054](./0054-rls-obligatorio.md), [ADR-0002](./0002-envelope-y-desacoplamiento.md)

## Contexto

La sección "Zonas" del módulo de logística era un placeholder. No existía una
entidad persistida para agrupar y administrar zonas de cobertura por empresa
(con código estable, color y estado activo), necesaria para organizar rutas,
repartidores y futuros filtros de cobertura.

## Decisión

1. Nueva tabla `logistics.zonas` en `infra/db/init/99b_logistica_zonas.sql` con
   `id`, `empresa_id`, `negocio_id` opcional, `nombre`, `codigo` normalizado,
   `color` opcional, `activo`, borrado lógico `eliminado_en` y timestamps.
   Índice único parcial por `(empresa_id, lower(codigo))` entre filas no
   eliminadas.
2. Migración RLS `infra/db/supabase/migrations/20261229_06_logistica_zonas.sql`:
   admin (`super_admin`/`platform_admin`) accede a todas; `empresario` solo a
   su `tenant_id` (`empresa_id`). Se concede DML al rol
   `core_engine_logistics`.
3. Dominio en `packages/logistics-service/src/envios/zonas.rs` (listar, crear,
   actualizar y borrado lógico) con validación de UUID, código y duplicados.
4. Endpoints en `logistics-service`:
   - `GET /api/v2/logistica/zonas` (filtro opcional `empresa_id` solo admin)
   - `POST /api/v2/logistica/zonas`
   - `PATCH /api/v2/logistica/zonas/{id}`
   - `DELETE /api/v2/logistica/zonas/{id}`
   Todos exigen rol admin/empresario y capacidad `fulfillment_delivery` para
   empresario; `VALIDACION` para entradas inválidas, `CONFLICTO` para código
   duplicado y `NO_ENCONTRADO` para zonas ajenas/inexistentes.
5. Gateway: ruta en `proxy.rs` y política en `policy.rs` para `super_admin`,
   `platform_admin` y `empresario`. OpenAPI y README actualizados.

## Consecuencias

- Zonas deja de ser placeholder y permite CRUD tenant-safe sobre PostgreSQL.
- El borrado es lógico para conservar trazabilidad; no se exponen zonas
  eliminadas.
- Cambio aditivo y compatible; rollback = redespliegue previo y la tabla puede
  permanecer sin uso.

## Criterios de aceptación

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, unitarias e
  integración PostgreSQL (crear/listar/actualizar/eliminar, duplicados y
  aislamiento por empresa).
- OpenAPI y agregado regenerados con `swagger:export`; manifiesto
  `scripts/config/db-migrations.json` actualizado.
- Frontend con capas modelo/adapter/repositorio/servicio/store/página, pruebas
  y E2E (`R-E-45`) más informe Flowshot.
