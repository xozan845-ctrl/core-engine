# logistics-service · envíos, flotas y ciclo logístico

`logistics-service` es el **bounded context de despacho**. Genera la guía por
orden y empresa, decide la flota (propia, de plataforma o híbrida), registra
asignaciones, avanza estados de envío y colabora con `orders` para mover el
ciclo de vida del pedido.

También expone las transiciones logísticas de la orden
(`PATCH /api/v2/orders/:id/estado`), que el gateway enruta **aquí**, no a
`orders`.

- [ADR-0010 · logistics-service en Rust](../../docs/adr/0010-logistics-service-en-rust.md)
- [ADR-0002 · envelope y desacoplamiento](../../docs/adr/0002-envelope-y-desacoplamiento.md)
- Contrato: [`docs/openapi/logistics-service/`](../../docs/openapi/logistics-service/)

---

## 1. Ficha técnica

| Campo | Valor |
|---|---|
| Crate | `logistics-service` |
| Stack | `axum` 0.8, `sqlx`, `lapin`, `reqwest` |
| Puerto | `3005` (`PORT`) |
| Esquema | `logistics` (lee `identity.negocios` en asignaciones) |
| Outbox | `logistics.outbox` |
| Capacidades | `fulfillment_delivery`, `logistica_rutas`, `logistica_pod` |
| Consume | `payment.procesado`, `order.status.updated` (cola `logistics.pagos`) |
| Publica | `shipment.started`, `order.completado` |
| Dependencias | `orders` (consulta/transición), `identity` (capacidades) |
| Tenants especiales | `PLATFORM_LOGISTICS_TENANT_ID` (flota de plataforma) |
| Expuesto al host | No |

### Variables de entorno

| Variable | Obligatoria | Default | Uso |
|---|---|---|---|
| `DATABASE_URL` | **Sí** | — | PostgreSQL |
| `RABBITMQ_URL` | **Sí** | — | Consumidor + outbox |
| `OUTBOX_TABLA` | No | `outbox` (en compose se define `logistics.outbox`) | Outbox |
| `PORT` | No | `3005` | Puerto |
| `SERVICIO` | No | `logistics-service` | Etiqueta |
| `INTERNAL_API_KEY_LOGISTICS` | Recomendada | — | Cliente orders + internos |
| `INTERNAL_API_KEY_STORAGE` | Recomendada | — | Validación de evidencia POD contra storage |
| `STORAGE_SERVICE_URL` | No | `http://storage-service:3010` | Verificación de objetos POD |
| `ORDERS_SERVICE_URL` | No | `http://orders-service:3004` | Órdenes |
| `IDENTITY_SERVICE_URL` | No | `http://identity-service:3001` | Capacidades |
| `PLATFORM_LOGISTICS_TENANT_ID` | No | `00000000-0000-4000-8000-000000000001` | Flota global |
| `INTERNAL_REQUEST_TIMEOUT_MS` | No | `3000` | Timeout interno |

---

## 2. Arquitectura interna

| Módulo | Responsabilidad |
|---|---|
| `envios/mod.rs` | Guía, proveedor, asignación, estados, transición de orden |
| `consumidor.rs` | `payment.procesado` / `order.status.updated`, idempotencia |
| `clients.rs` | Cliente interno de orders (consulta y avance) |
| `outbox.rs` | Eventos transaccionales |
| `http/envios.rs` | Handlers públicos |
| `auth.rs` | Contexto, capacidades, clave interna |
| `money.rs` | Formato de montos (`"1150.00"`) |

---

## 3. Modelo de datos

| Tabla | Contenido |
|---|---|
| `logistics.envios` | `guia`, `order_id`, `empresa_id`, `negocio_id`, `parte_id`, `proveedor_tipo`, `proveedor_tenant_id`, `monto_cents`, `estado`, evidencia POD (`pod_receptor`, `pod_notas`, `pod_foto_objeto_id`, `pod_firma_objeto_id`, `pod_capturado_en`) |
| `logistics.envio_eventos` | Historial auditable de transiciones: estado anterior/nuevo, motivo, actor y fecha (ADR-0076) |
| `logistics.asignaciones_envio` | Historial: proveedor anterior/nuevo, tenant, origen (`automatica`/`empresario`), actor |
| `logistics.eventos_procesados` | Idempotencia de eventos |
| `logistics.outbox` | Eventos pendientes |

### Invariantes

- **Una guía por `(order_id, empresa_id, negocio_id)`**: la generación es
  idempotente; si ya existe, se devuelve la misma y se registra la asignación
  automática si aplica.
- Formato de guía: `BGH-<base36(millis)>-<6 hex>`.
- `monto_cents` es el total de la orden (o la porción de la empresa) al momento
  de preparar el envío.
- Un envío con proveedor fijo **no** permite reasignación (`ASIGNACION_FIJA`);
  solo el modo híbrido deja elegir.
- Solo el tenant proveedor puede avanzar el estado de su envío.
- Estados de envío: `en_preparacion` (inicial), `enviada`, `entregada`,
  `cancelada`. Transiciones válidas (ADR-0066): `en_preparacion → enviada | cancelada`
  y `enviada → entregada | cancelada`; los estados terminales no se revierten.
- `logistics.envio_eventos` registra cada transición con motivo y actor.
- Una orden solo puede pasar a `entregada` cuando todos sus envíos están
  `entregada` (o la orden no genera envíos logísticos); si no, `ENVIOS_PENDIENTES`.
- La capacidad `logistica_pod` exige receptor y foto/firma antes de `entregada`.
  `POST /api/v2/envios/{id}/prueba-entrega` guarda la evidencia una sola vez por
  envío: un duplicado responde `POD_YA_REGISTRADO` y un envío en estado final
  responde `ENVIO_FINALIZADO`.
- Estados de orden que logística puede fijar: `en_preparacion`, `enviada`,
  `entregada`, `cancelada`, `devuelta`.

---

## 4. Selección de flota

La flota se deriva de las capacidades activas de la empresa/negocio:

| Capacidades | Proveedor |
|---|---|
| `logistica_rutas` + `fulfillment_delivery` | **Híbrido**: el empresario elige (`empresa` o `plataforma`) |
| Solo `logistica_rutas` | Flota **propia** (`proveedor_tipo=empresa`) |
| Solo `fulfillment_delivery` | Flota de **plataforma** (`proveedor_tipo=plataforma`) |

- La flota de plataforma vive en `PLATFORM_LOGISTICS_TENANT_ID`.
- La asignación automática no sobrescribe una existente
  (`ON CONFLICT DO NOTHING`).
- El empresario puede asignar en modo híbrido con
  `POST /api/v2/empresarios/me/envios/{id}/asignacion` indicando
  `{tipo: "empresa"|"plataforma"}`.

---

## 5. Flujo de despacho

```
payment.procesado
  → consultar orden en orders (items por empresa)
  → agrupar líneas por (empresa, negocio)
  → preparar un envío por grupo (guía idempotente)
  → elegir proveedor según capacidades
  → outbox: shipment.started

order.status.updated
  └─ entregada → outbox: order.completado (comisiones devengan)

PATCH /envios/{id}/estado
  → actualizar envío
  → si todos los envíos de la orden están en estado aceptado
    → POST /internal/orders/{id}/transicion (estado equivalente)
```

La transición de la orden es **agregada**: solo avanza cuando no quedan envíos
pendientes. Así una orden con varias empresas/flotas no se marca `entregada`
hasta que todas lo estén.

---

## 6. API pública

| Método | Ruta | Rol |
|---|---|---|
| PATCH | `/api/v2/orders/{id}/estado` | logística/empresario/admin |
| GET | `/api/v2/admin/envios` | admin (filtros `estado`, `empresa_id`, `negocio_id`, `limite`, paginación keyset con `cursor`) |
| GET | `/api/v2/empresarios/me/envios` | empresario de la empresa activa (mismos filtros de estado/negocio/cursor) |
| GET | `/api/v2/logistica/reportes` | admin/empresario (resumen agregado de envíos y montos) |
| GET/PATCH | `/api/v2/logistica/configuracion` | admin/empresario (configuración operativa por empresa) |
| GET/POST | `/api/v2/logistica/zonas` | admin/empresario (zonas de cobertura) |
| PATCH/DELETE | `/api/v2/logistica/zonas/{id}` | admin/empresario (edición/borrado lógico) |
| POST | `/api/v2/empresarios/me/envios/{id}/asignacion` | empresario (modo híbrido) |
| PATCH | `/api/v2/envios/{id}/estado` | flota activa (según `proveedor_tenant_id`) |
| POST | `/api/v2/envios/{id}/prueba-entrega` | flota activa (evidencia POD: receptor y foto/firma) |

La capacidad `fulfillment_delivery` se exige al crear/preparar envíos; el modo
propio exige `logistica_rutas`; `logistica_pod` exige la prueba de entrega antes
de marcar `entregada`.

---

## 7. Eventos

### Consume (`logistics.pagos`)

| Evento | Efecto |
|---|---|
| `payment.procesado` | Prepara guía(s) y emite `shipment.started` |
| `order.status.updated` | Si `entregada` → `order.completado` |
| `field.parada.completada` | Si trae `envio_id`, registra POD de la parada y entrega el envío de la empresa |

Idempotencia por `event_id` en `logistics.eventos_procesados` con reclamo
atómico (`INSERT ... ON CONFLICT DO NOTHING RETURNING`): dos entregas
concurrentes del mismo evento procesan una sola vez y un fallo libera el claim
para el reintento. La preparación de la guía usa `ON CONFLICT DO NOTHING` y
devuelve la fila ganadora ante carreras.

### Publica

| Evento | Consumidores |
|---|---|
| `shipment.started` | notifications, intelligence |
| `order.completado` | commissions, analytics, notifications |

> `order.completado` se emite desde logística porque es el punto donde la
> entrega física se confirma; es el disparador real de la comisión (RN-04/07).
> `devolucion.solicitada` pertenece a `orders-service` (dueño único, R-MS-14):
> logistics no la duplica al consumir `order.status.updated`.

---

## 8. Seguridad y multi-tenancy

- Toda consulta filtra por `empresa_id`; el avance de envío exige
  `proveedor_tenant_id` igual al tenant activo.
- El empresario solo ve envíos de su empresa; admin ve todos.
- La transición de orden valida que la orden contenga líneas de la empresa
  activa (`ACCESO_DENEGADO` si no).
- Las capacidades se consultan por empresa y negocio.
- La evidencia POD (`foto_objeto_id`/`firma_objeto_id`) se valida contra
  `GET /internal/storage/objetos/{id}?tenant_id=…`; si storage no responde se
  falla cerrado con `SERVICIO_NO_DISPONIBLE` (ADR-0072).
- `x-internal-key` para llamadas a orders.
- El ciclo de vida del tenant (`/internal/logistics/tenant/exportar` y
  `/purgar`) incluye `envios`, `asignaciones_envio`, `outbox` y
  `dead_letters` relacionadas con la empresa; no deja eventos con sus
  identificadores tras la purga.

---

## 9. Observabilidad y operación

- `/health`, `/metrics`, `/docs`, `/docs-json`.
- Logs JSON con `order_id`, `guia` y `estado` en las operaciones clave.
- Outbox cada segundo; supervisor RabbitMQ y reintento cada 10 s.
- Apagado ordenado.

### Diagnóstico frecuente

| Síntoma | Causa |
|---|---|
| `ASIGNACION_FIJA` | Se intentó reasignar un envío no híbrido |
| `ENVIO_NO_ENCONTRADO` | Envío de otra empresa o flota |
| Sin guía tras pagar | `payment.procesado` no consumido o capacidad inactiva |
| Orden no avanza | Quedan envíos de otras empresas sin estado final |
| `SERVICIO_NO_DISPONIBLE` al preparar/transicionar | `orders-service` no responde (se propaga 503 en vez de simular orden inexistente) |

---

## 10. Pruebas

```bash
cd packages/logistics-service
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

- `tests/envios_pg.rs`: guía idempotente, proveedor por capacidades,
  asignación, avance agregado y transición de orden.
- Tests unitarios de `generar_guia`, validación de estados y montos.

---

## 11. Referencias

- [ADR-0010](../../docs/adr/0010-logistics-service-en-rust.md)
- [ADR-0002](../../docs/adr/0002-envelope-y-desacoplamiento.md)
- [Contrato público](../../docs/openapi/logistics-service/public.openapi.json)
- [Contrato interno](../../docs/openapi/logistics-service/internal.openapi.json)
- [README de paquetes](../README.md)

## DLQ y parking durable (`logistics.dead_letters`)

- Cada fallo de consumidor reintenta hasta `REINTENTOS_MAXIMOS`; al agotarse, el poller aparca el mensaje en `logistics.dead_letters` con el payload original (`bytea`), cabeceras, `error` e intentos antes de hacer `ack` en RabbitMQ (sin descarte silencioso).
- El backoff de los reintentos corre en tareas independientes con semáforo acotado; el poller no duerme dentro del bucle.
- La publicación en RabbitMQ espera la confirmación individual con timeouts de 5 s por fase; un fallo marca la conexión para reconexión.
- Endpoints internos (requieren `x-internal-key`):
  - `GET /internal/logistics/dead-letters?estado=pendiente|reprocesado&limite=50`
  - `GET /internal/logistics/dead-letters/{id}`
  - `POST /internal/logistics/dead-letters/{id}/replay` (idempotente; una fila `reprocesado` no se publica de nuevo)
- Métricas: `core_engine_dlq_messages_total`, `core_engine_dlq_dead_total`, `core_engine_dlq_replayed_total`, `core_engine_dlq_pending_messages`.
- Métricas de outbox: `core_engine_outbox_pending_events`, `core_engine_outbox_published_events_total`, `core_engine_outbox_publish_failures_total` y `core_engine_outbox_publish_duration_seconds`.
