# ADR-0067: Reporte agregado de logística

- **Fecha**: 2026-12-29
- **Estado**: Aceptado
- **Ámbito**: `logistics-service`, gateway, frontend de logística
- **Referencias**: [ADR-0010](./0010-logistics-service-en-rust.md), [ADR-0002](./0002-envelope-y-desacoplamiento.md)

## Contexto

La sección "Reportes" del módulo de logística era un placeholder y no existía
una fuente agregada de envíos por estado ni montos consolidados. El detalle por
guía vive en `logistics.envios`, pero el tablero necesita un resumen estable y
económico de consultar sin exponer filas completas.

## Decisión

1. Nuevo endpoint público `GET /api/v2/logistica/reportes` en
   `logistics-service` que devuelve `total_envios`, conteos por estado
   (`en_preparacion`, `enviada`, `entregada`, `cancelada`), `monto_total` y
   `monto_entregado` (formateados con dos decimales, R-C-4/R-DO-6).
2. La agregación se calcula en PostgreSQL sobre `logistics.envios` respetando
   RLS: admin puede filtrar por `empresa_id` (UUID validado con `VALIDACION`)
   y empresario queda acotado a su tenant.
3. El gateway enruta la ruta a `logistics-service` y la política permite
   `super_admin`, `platform_admin` y `empresario`.
4. El frontend consume el endpoint en la sección `/reportes` con tarjetas y
   barras por estado, sin datos hardcodeados.

## Consecuencias

- Reportes deja de ser placeholder y muestra cifras reales por empresa o
  globales para administración.
- No requiere tablas nuevas: usa el índice de `empresa_id` y el volumen de
  `logistics.envios`; si el volumen crece se podrá materializar una vista o
  agregado por rango de fechas en otra iteración.
- Endpoint aditivo y compatible; rollback = redespliegue de la imagen previa.

## Criterios de aceptación

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, unitarias e
  integración PostgreSQL (`debe_calcular_el_resumen_de_envios_por_empresa`).
- OpenAPI público actualizado y agregado regenerado con `swagger:export`.
- Frontend con pruebas de adapter/contrato/servicio/store/componente y E2E
  (`R-E-44`), más informe Flowshot.
