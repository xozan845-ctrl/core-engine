# ADR-0075: Configuración operativa de logística por empresa

- **Fecha**: 2026-12-29
- **Estado**: Aceptado
- **Ámbito**: `logistics-service`, API Gateway, PostgreSQL/RLS, frontend de logística
- **Referencias**: [ADR-0010](./0010-logistics-service-en-rust.md), [ADR-0054](./0054-rls-obligatorio.md), [ADR-0002](./0002-envelope-y-desacoplamiento.md)

## Contexto

La sección "Configuración" del módulo de logística era un placeholder. No
existía un lugar tenant-safe para guardar ajustes operativos de la empresa
(nombre de la operación, contacto, hora de corte, contraentrega y
notificaciones), por lo que los empresarios no podían ajustar el módulo.

## Decisión

1. Nueva tabla `logistics.configuracion` (`infra/db/init/99c_logistica_configuracion.sql`)
   con `empresa_id` como PK, `nombre_operacion`, contacto opcional, `hora_corte`
   validada `HH:MM`, `permitir_contraentrega`, `notificar_incidencias` y
   timestamps.
2. Migración RLS `infra/db/supabase/migrations/20261229_07_logistica_configuracion.sql`:
   admin global y `empresario` limitado a su `tenant_id`; DML concedido a
   `core_engine_logistics`.
3. Dominio en `packages/logistics-service/src/envios/configuracion.rs`:
   - `obtener_configuracion` devuelve defaults no persistidos (`configurada=false`)
     cuando la empresa aún no guardó ajustes.
   - `actualizar_configuracion` hace upsert con cambios parciales; textos vacíos
     limpian campos nullable.
4. Endpoints:
   - `GET /api/v2/logistica/configuracion` (admin exige `empresa_id`; empresario
     usa su tenant).
   - `PATCH /api/v2/logistica/configuracion` (validación `VALIDACION`,
     capacidad `fulfillment_delivery` para empresario).
5. Gateway (`proxy.rs`/`policy.rs`), OpenAPI, README y ADR sincronizados.

## Consecuencias

- Configuración deja de ser placeholder y persiste ajustes por empresa con RLS.
- Cambio aditivo y compatible; rollback = redespliegue previo.
- Pruebas unitarias de validación e integración PostgreSQL con defaults, upsert,
  actualización parcial y aislamiento entre empresas.

## Criterios de aceptación

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, unitarias e
  integración PostgreSQL.
- `npm run swagger:export`, `npm run rules:check` y manifiesto de migraciones
  actualizado.
- Frontend con capas modelo/adapter/repositorio/servicio/store/página, pruebas
  y E2E (`R-E-46`) más informe Flowshot.
