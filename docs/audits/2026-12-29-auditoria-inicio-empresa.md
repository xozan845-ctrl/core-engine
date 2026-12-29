# Auditoría del inicio de empresa (`/app/empresa/inicio`)

- **Fecha:** 2026-12-29
- **Alcance:** backend `core-engine` (analytics, orders, finance, identity,
  gateway) y frontend `frontend-ecomerce` (workspace empresa).
- **Referencia:** [ADR-0067](../adr/0067-inicio-empresa-resumen-metricas.md).

## Hallazgos principales

1. **Inicio vacío:** `company-dashboard` solo muestra saludo y contexto; no
   consulta datos ni renderiza KPIs, gráficos, alertas o acciones.
2. **Analítica con alcance y datos incorrectos:**
   - `GET /analytics/negocios` y cohortes filtran por el negocio activo del JWT;
     el frontend los usa para “Estadísticas de empresa”.
   - `totales.clientes_unicos` faltaba en la respuesta; el adapter lo mostraba
     siempre en 0.
   - `evolucion` devolvía filas por negocio y el frontend las mezclaba con
     `track period` duplicado.
3. **Ventas directas fuera del embudo:** el POS creaba la orden en `creada` con
   pago manual pendiente, solo `super_admin`/`platform_admin` podían confirmar
   y el TTL podía cancelarla; `venta.directa.acreditada` no lo consumía
   analytics.
4. **Fuga de métricas globales:** `/finanzas/kpis` y `/finanzas/tablero` leen
   `finance.metricas_mensuales`/`metricas_vendedores` (sin `empresa_id` ni RLS)
   y estaban permitidos al empresario; Contabilidad mostraba ese GMV global.
   `finance.proyecciones` también era global.
5. **Gating inconsistente:** `analitica_negocios` no estaba mapeada a features
   en identity; el frontend gateaba Estadísticas con `inteligencia.demanda`.
   El gateway bloqueaba `GET /inteligencia/**` al empresario.
6. **Sin resumen financiero/operativo/inventario/logístico:** solo existían
   listas completas o endpoints parciales; el frontend no los consumía en el
   inicio.

## Correcciones aplicadas

- Venta directa con cobro inmediato (efectivo/tarjeta presencial/
  transferencia/PayPal/otro) registra pago confirmado y avanza al confirmarse
  la reserva de stock; `credito`/`separado` siguen pendientes.
- `GET /api/v2/orders/empresa/resumen?formato=inicio`: totales, por estado,
  serie diaria y clientes únicos con ámbito empresa por defecto.
- `GET /api/v2/analytics/empresa/inicio`: comercial + clientes/retención, y
  corrección de `clientes_unicos`/`evolucion_total` en resúmenes existentes.
- `analytics-service` consume `venta.directa.acreditada` de forma idempotente.
- `/finanzas/kpis`, `/finanzas/tablero` y proyecciones globales restringidos a
  `super_admin`/`platform_admin`.
- `analitica_negocios` mapeada a `analitica.negocios`/`analitica.cohortes`.
- Dashboard de inicio con KPIs, gráficos SVG accesibles, secciones con carga
  parcial y alertas, en el frontend (PR hermano).

## Deuda / seguimiento

- Consolidar las lecturas del Inicio en un endpoint agregado si el número de
  llamadas crece (hoy cada sección degrada por separado).
- `finance.proyecciones` sigue sin `empresa_id`; se restringió a admin como
  mitigación. Si el empresario necesita proyecciones, requiere migración con
  RLS y backfill.
- Contabilidad muestra “No disponible” cuando el tablero o las proyecciones
  globales no están permitidos para el rol.
- Gateway: alinear la política de `/inteligencia/**` si el empresario debe
  consumir demanda/forecast.
