# ADR-0067: Resumen de inicio de empresa, métricas operativas y ámbito multi-negocio

- **Fecha**: 2026-12-29
- **Estado**: Aceptado (implementación inicial)
- **Ámbito**: analítica de gestión, ventas directas, finanzas de empresa, resumen de inicio
- **Referencias**: [ADR-0021](./0021-negocios-por-empresa.md),
  [ADR-0022](./0022-analytics-service.md),
  [ADR-0032](./0032-expiracion-ordenes-impagas.md),
  [ADR-0033](./0033-idempotencia-http.md),
  [ADR-0043](./0043-cierre-p0-retail-flota.md)

## Contexto

El propietario entra a `/app/empresa/inicio` y espera un resumen global de la
empresa (ventas, operación, finanzas, clientes, inventario y alertas). El
inicio actual es solo una bienvenida y la analítica existente presentaba
problemas de alcance y de verdad de datos:

- `GET /analytics/negocios` y las cohortes usaban el negocio activo del JWT, no
  la empresa completa; `/analytics/empresa` existía pero no se consumía.
- `totales.clientes_unicos` no se devolvía y la evolución por negocio se
  mezclaba en el frontend.
- Las ventas directas de empresa (`POST /orders/empresa`) con métodos manuales
  quedaban pendientes de confirmación y podían expirar por TTL, por lo que no
  llegaban a `order.completado` ni a comisiones/analítica.
- `venta.directa.acreditada` no se consumía en `analytics-service`.
- `/finanzas/kpis` y `/finanzas/tablero` leían métricas globales de plataforma
  sin `empresa_id` ni RLS; exponerlas al empresario filtraba datos de otros
  tenants.
- `analitica_negocios` no estaba mapeada a features en identity, por lo que la
  UI no podía gatear correctamente Estadísticas/Inicio.

## Decisión

1. **Ventas directas (POS)**: una venta directa del empresario con método de
   cobro inmediato (`efectivo`, `tarjeta_presencial`, `transferencia`,
   `paypal`, `otro`) registra el pago como `confirmado`. La orden sigue el
   flujo normal: al llegar `stock.reservado`, `orders-service` la pasa a
   `pagada` y emite `payment.procesado`. `credito` y `separado` conservan el
   pago pendiente.
2. **Resumen operativo de empresa**: `GET /api/v2/orders/empresa/resumen?formato=inicio`
   devuelve totales cobrados/creados, desglose por estado, serie diaria y
   clientes únicos. El ámbito por defecto es la empresa completa; ignora el
   `x-negocio` activo y solo filtra por `negocioId` si el cliente lo envía
   explícitamente.
3. **Resumen analítico de empresa**: `GET /api/v2/analytics/empresa/inicio`
   devuelve `comercial` (totales, evolución agregada por periodo y negocios),
   `clientes` (totales y retención/cohortes recientes) y `actualizado_en`.
   `GET /analytics/negocios` y `/analytics/empresa` agregan
   `totales.clientes_unicos` (distinct a nivel empresa) y `evolucion_total`.
4. **Ventas directas en analítica**: `analytics-service` consume
   `venta.directa.acreditada` y registra en `analytics.comisiones` una fila con
   `comision_cents = 0` y la participación/base del empresario, sin confundirla
   con comisión de plataforma.
5. **Composición del Inicio en frontend**: el dashboard consume endpoints de
   dominio por secciones (`/analytics/empresa/inicio`, `/orders/empresa/resumen`,
   caja/bancos/gastos/compras/cuentas-por-pagar, inventario, envíos,
   liquidaciones) con degradación parcial: una sección puede fallar sin ocultar
   las demás. Se prefieren SVG/CSS propios para respetar el presupuesto de
   bundle y la carga lazy del feature.
6. **Métricas globales fuera del tenant**: `/finanzas/kpis`,
   `/finanzas/tablero`, `/finanzas/proyecciones` (listar/crear/detalle) quedan
   reservados a `super_admin`/`platform_admin`. El empresario consume el
   resumen financiero de su empresa desde sus propios recursos de comercio/caja,
   no desde proyecciones globales.
7. **Capacidades/features**: `analitica_negocios` enciende las features
   `analitica.negocios` y `analitica.cohortes`; el frontend gatea Estadísticas
   con `analitica.negocios` (no con `inteligencia.demanda`).

## Consecuencias

- El Inicio puede mostrar el pulso real de la empresa (ventas cobradas,
  operación, finanzas, inventario, clientes, alertas) sin mezclar negocios ni
  filtrar datos de plataforma.
- Las ventas directas inmediatas dejan de expirar y alimentan el resumen
  operativo; las ventas pendientes (`credito`/`separado`) siguen el flujo de
  confirmación existente.
- El frontend hace varias lecturas de solo lectura por sección; si el volumen
  crece, se podrá consolidar en un endpoint agregado sin cambiar el contrato
  del dashboard (cada sección ya es independiente).
- Los endpoints globales de finanzas dejan de ser accesibles al empresario;
  la UI de Contabilidad debe tratar su ausencia como sección no disponible.

## Criterios de aceptación

- Una venta directa con `efectivo` avanza a `pagada` al recibir
  `stock.reservado` y emite `payment.procesado`; una con `separado` sigue
  pendiente.
- `GET /orders/empresa/resumen?formato=inicio` y
  `GET /analytics/empresa/inicio` responden con el envelope `{data,meta}`, sin
  incluir canceladas en ventas cobradas ni mezclar negocios.
- `venta.directa.acreditada` es idempotente y no aumenta
  `comisiones_cents`.
- Un empresario recibe 403 en `/finanzas/kpis`, `/finanzas/tablero` y
  `/finanzas/proyecciones`; un admin puede consultarlos.
- `analitica_negocios` aparece en el manifiesto como `analitica.negocios` y
  `analitica.cohortes`.
- `/app/empresa/inicio` muestra KPIs, gráficos y alertas con estados de carga,
  error parcial y vacío, cubierto por pruebas unitarias, de componente y E2E.
