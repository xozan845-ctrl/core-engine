# ADR-0057: packs especializados de Retail y add-ons por capacidad

- **Fecha**: 2026-12-12
- **Estado**: Aceptado (fase 1: packs y migración; rollout pendiente)
- **Ámbito**: `identity-service` (packs, capacidades, verticales, alta de
  empresa y manifiesto), PostgreSQL, onboarding y landing
- **Referencias**: [ADR-0001](./0001-plataforma-multi-vertical.md),
  [ADR-0019](./0019-fidelizacion-por-capacidades.md),
  [ADR-0021](./0021-negocios-por-empresa.md),
  [ADR-0049](./0049-regiones-tributarias.md)

## Contexto

La vertical es el rubro y el modelo de operación del negocio (`retail`,
`farmacia`, `belleza`, `dental`, `flota`). El pack es un preset comercial
versionado de capacidades dentro de una vertical; una misma vertical puede
tener varios packs.

Hoy `pack_retail` v1 se creó con las siete capacidades base de Retail, pero
migraciones posteriores agregaron capacidades genéricas a **todos los packs
activos** (`contratos`, `suscripciones`, `registros`, `mesas`,
`fulfillment_digital`, `inteligencia_mercado`, `ventas_credito`, etc.). El
resultado es que una empresa Retail recibe módulos de restaurante
(Mesas/Comandas) aunque su operación no los use. El frontend no tiene la culpa:
el manifiesto devuelve esas features activas y el sidebar las pinta.

También existe el riesgo inverso: crear un pack por cada combinación de
features (`pack_retail_ecommerce_fidelidad_facturacion`) multiplica el catálogo
y el soporte. El ADR-0019 ya descartó ese patrón para los add-ons.

## Decisión

### 1. Restaurante es un pack de Retail, no una vertical

`restaurante` es un segmento comercial de Retail. La vertical sigue siendo
`retail`; el pack expresa la operación concreta. No se crea una vertical nueva
ni un modelo operativo nuevo en esta fase.

### 2. Dos packs especializados v1

Se crean dos packs dentro de `retail`:

| Pack | Operación | Capacidades activas específicas |
|---|---|---|
| `pack_retail_ecommerce` | tienda online | `fulfillment_digital` |
| `pack_retail_restaurante` | salón, mesas y comandas | `mesas` |

Ambos comparten el núcleo Retail:

- `catalogo_items`
- `inventario_stock`
- `codigo_barras`
- `fulfillment_delivery`
- `fulfillment_pickup`
- `facturacion`
- `liquidaciones`

Y ambos activan las capacidades transversales de Retail 100%:

- `facturacion_electronica`
- `resenas_verificadas`
- `analitica_negocios`

Las capacidades opcionales quedan **inactivas por defecto** en ambos packs:

- `contratos`
- `suscripciones`
- `registros`
- `inteligencia_mercado`
- `ventas_credito`
- `fidelizacion`

Cada pack desactiva la capacidad específica del otro:

- `pack_retail_ecommerce` no activa `mesas`.
- `pack_retail_restaurante` no activa `fulfillment_digital`.

La matriz completa vive en
[`../../infra/db/init/99z_retail_packs.sql`](../../infra/db/init/99z_retail_packs.sql).

### 3. `pack_retail` v1 queda como legacy

`pack_retail` v1 se conserva como fila histórica (FK/auditoría) y se marca
`config.legacy/deprecated` para que el onboarding no lo ofrezca. La migración
`99z_retail_packs_legacy.sql` mueve las empresas y negocios existentes a
`pack_retail_ecommerce`, reconstruye sus capacidades con el pack nuevo y
conserva los add-ons vigentes. Las nuevas altas usan los packs especializados.
La landing y el onboarding se actualizan para enviar el pack correcto.

### 4. El frontend no filtra por vertical

El sidebar sigue dependiendo del manifiesto (`features` activas). No se
introduce ningún `if (vertical === 'retail')` ni una tabla paralela de módulos
por pack. La autoridad es el manifiesto.

### 5. Add-ons separados de packs

Un add-on es una capacidad opcional que se activa por negocio y se cobra
aparte. Estar disponible en la vertical no significa estar incluido en el pack.
Los add-ons de esta fase quedan inactivos en los packs y solo pueden activarse
si existe un entitlement:

- `identity.negocio_addons` registra el add-on comprado/habilitado por negocio,
  con origen, referencia y vigencia.
- `PATCH /empresas/:id/negocios/:id/capacidades/:capacidad` exige que la
  capacidad esté activa en el pack del negocio o en un add-on vigente.
- El empresario solo puede leer sus add-ons; el alta/revocación se hace por la
  API interna `POST /internal/negocios/addons` con `x-internal-key`
  (billing/admin), o por una migración administrativa.
- Las capacidades activas heredadas fuera del pack se backfillean como add-ons
  `legacy` para no romper tenants existentes.

### 6. Precio separado de entitlement

`identity.packs` no lleva precio. El precio y el periodo viven en el catálogo
comercial (`identity.planes_plataforma` o un catálogo de planes por pack en una
fase posterior). Un pack es un conjunto de entitlements, no una tarifa.

### 7. Contexto de negocio en el workspace

La API ya expone `GET /auth/negocios` y `POST /auth/negocio-activo`. El
workspace empresarial carga los negocios del usuario y, si la sesión no trae un
negocio activo, cambia al predeterminado. Con varios negocios muestra un
selector; el menú se calcula con el manifiesto del negocio, no con la unión de
la empresa. El manifiesto agregado de empresa queda como fallback legacy para
sesiones sin negocio.

### 8. Gobierno del catálogo

- Un pack publicado no se reescribe: un cambio de composición usa una versión
  nueva del mismo pack o un código nuevo si es otra oferta.
- No se crea un pack por combinación de features ni por cliente.
- El máximo operativo recomendado es **2 a 4 packs por vertical**; si crece más,
  se agrega segmentación de catálogo (familia/segmento) antes de seguir.
- La creación de packs declara capacidades explícitas y solo acepta capacidades
  ya disponibles en la vertical. No promueve capacidades a
  `vertical_capacidades` como efecto lateral.
- Cambiar el pack de una empresa actualiza el pack de sus negocios, recalcula
  el resumen de empresa y conserva los add-ons activos.

## Consecuencias

### Positivas

- Un negocio Retail Ecommerce no ve Mesas/Comandas; un restaurante sí las ve.
- El catálogo queda acotado a operaciones reales, no a combinaciones infinitas.
- Permite precios distintos por segmento y add-ons sin duplicar verticales.
- No requiere cambio de esquema: el modelo ya soporta varios packs por vertical.
- El frontend sigue siendo agnóstico y consume el manifiesto.

### Negativas / costes

- Hay que mantener dos packs, sus regiones, modelos y pruebas.
- `pack_retail` v1 queda como fila histórica sin uso en altas; los tenants
  existentes se migran a Retail Ecommerce. La fila no se elimina para no romper
  referencias históricas de migración/auditoría.
- El catálogo comercial de precios por pack/add-on sigue pendiente; el
  entitlement ya está separado, pero facturar el add-on es una fase posterior.
- El workspace empresa conserva el manifiesto agregado como fallback legacy
  cuando la sesión no tiene negocio; el selector de negocio cubre el caso
  normal de un empresario con varios negocios.

### Neutras

- La vertical Retail conserva su modelo `comercio`; restaurante se modela con
  la capacidad `mesas`, no con un vertical nuevo.
- Las regiones fiscales se copian de `pack_retail` (Nicaragua como
  predeterminada).

## Criterios de aceptación

1. `pack_retail_ecommerce` y `pack_retail_restaurante` existen con versión 1,
   vertical `retail`, modelos y región predeterminada.
2. El manifiesto de una empresa con `pack_retail_ecommerce` incluye
   `catalogo.items`, `fulfillment.digital`, `tienda.resenas` y no incluye
   `ordenes.mesas` ni `ordenes.comandas`.
3. El manifiesto de una empresa con `pack_retail_restaurante` incluye
   `ordenes.mesas` y `ordenes.comandas` y no incluye `fulfillment.digital`.
4. Ambos manifiestos excluyen las features de los add-ons inactivos:
   `ordenes.contratos`, `ordenes.suscripciones`, `registros.genericos`,
   `inteligencia.demanda`, `finanzas.credito` y las de fidelización.
5. `pack_retail` v1 queda como histórico; sus empresas/negocios se migran a
   `pack_retail_ecommerce` conservando add-ons activos.
6. `npm run db:migrations` reconoce la migración nueva.
7. Los tests de identidad cubren los dos manifiestos y el catálogo de packs.
8. La landing envía `pack_retail_ecommerce` por defecto y
   `pack_retail_restaurante` para el flujo de restaurante.
9. `PATCH` de capacidades rechaza add-ons sin entitlement; la API interna los
   otorga y el empresario no puede auto-otorgárselos.
10. La creación de packs no modifica `identity.vertical_capacidades`.
11. Un cambio de pack actualiza los negocios y conserva los add-ons activos.
12. El workspace empresarial carga los negocios y permite cambiar el activo;
    el menú usa el manifiesto del negocio seleccionado.
