# Backlog de plataforma y escala (2026-11-20)

Este documento cierra la auditoría de plataforma: **P0, P1 y P3 están
implementados**; lo que sigue es el backlog acordado, con estado actual,
disparador para hacerlo y criterio de aceptación. Vive aquí —no en READMEs—
para que las decisiones no se diluyan (R-DO-7).

## Implementado en este ciclo

| Área | Entrega | ADR / runbook |
|---|---|---|
| Backup/restore | Dump diario + MinIO + PITR activo, retención, offsite automatizado y restore drill | [ADR-0044](./adr/0044-backup-restore-verificado.md), [ADR-0081](./adr/0081-backup-minio-pitr-alertas.md), [runbook](./runbook-pitr.md) |
| Webhooks salientes | Suscripciones por tenant, HMAC, reintentos, API admin | [ADR-0045](./adr/0045-webhooks-salientes.md) |
| Cobro de plataforma | Plan `empresario_plus` USD 35/mes para >1 negocio, cobro manual | [ADR-0046](./adr/0046-suscripcion-plataforma-expansion.md) |
| Onboarding | Alta autenticada e idempotente con estado y token fresco | [ADR-0047](./adr/0047-onboarding-idempotente.md) |
| Regiones tributarias | Selección por pack/tenant, manifiesto fiscal y resolución fail-closed | [ADR-0049](./adr/0049-regiones-tributarias.md), [runbook](./runbook-regiones-tributarias.md) |
| Rotación JWT | `kid` en el header, mapa `JWT_KEYS`/`JWT_ACTIVE_KID` y ventana de convivencia sin cortar sesiones | [ADR-0055](./adr/0055-rotacion-claves-jwt.md), [runbook](./runbook-gateway-auth.md) |
| Resiliencia del gateway | Circuit breaker por destino, reintento idempotente y timeout por destino | [ADR-0056](./adr/0056-resiliencia-proxy-gateway.md) |
| Readiness profundo | `/ready` con DB + RabbitMQ + `schema_version` en los 14 servicios con BD; gateway agregando `/ready` y deploy esperando `/ready` en prod | [Cierre readiness](./audits/2026-12-03-cierre-readiness.md), [ADR-0082](./adr/0082-readiness-profundo-y-estado-compartido.md), R-MS-11 |
| Scopes de API keys y auditoría | Scopes por dominio en JWT con enforcement en gateway y servicios, rotación atómica y eventos en `identity.auditoria` | [ADR-0083](./adr/0083-api-key-scopes-auditoria.md), R-GW-10 |
| Estado compartido y resiliencia | Redis para rate limit/circuit breaker con ≥2 réplicas, outbox sin locks durante publish, poller DLQ por cola y alertas de backup verificadas | [ADR-0082](./adr/0082-readiness-profundo-y-estado-compartido.md), R-CD-16 |
| Cierre fiscal multirregión | Series por empresa/región, catálogo de tasas, exenciones, retenciones, declaraciones por tenant, formato de moneda y adaptador DGI de referencia | [ADR-0049](./adr/0049-regiones-tributarias.md) |

## Backlog priorizado

### P0/P1 — Extensiones del onboarding

| # | Tema | Estado actual | Disparador | Diseño mínimo | Aceptación |
|---|---|---|---|---|---|
| 15 | **Pre-provisión de bucket en onboarding** | `storage` se informa como `lazy`; el bucket nace en la primera subida | El frontend necesita mostrar cuota/estado antes de subir | Llamada best-effort a `GET /storage/bucket` dentro de un job asíncrono; no bloquear la empresa si falla | `storage.estado=completado` o `pendiente`, sin duplicar empresa |
| 16 | **Invitaciones dentro del onboarding** | El actor es el admin; invitar personal es un flujo aparte | Alta self-serve con equipo desde el primer día | Crear invitaciones con el flujo existente, paso best-effort y estado por invitación | El job devuelve invitaciones `enviadas|fallidas` |
| 17 | **Datos demo por pack** | `datos_demo=true` devuelve `DATOS_DEMO_NO_SOPORTADO` | Demos comerciales o piloto con datos precargados | Seed idempotente por pack, flag apagado por defecto y borrado explícito | Un tenant demo se crea y se limpia sin residuos |
| 18 | **Dominio personalizado** | `dominio_deseado` con punto devuelve `DOMINIO_NO_SOPORTADO`; guía sin implementar | Un cliente exige `tienda.sudominio.com` | Implementar `docs/guia-dominios-personalizados.md` y un paso `dominio` en el job | Dominio `pendiente|verificando|activo` sin romper el alta |
| 19 | **Retención de `provisioning_jobs`** | Sin limpieza automática | Crecimiento por altas | Worker diario que borra `completado/fallido` con más de N días | Tabla acotada y job consultable durante la ventana útil |

### P1 — Endurecimiento operativo y de integración

> **Cierre de pagos centralizados:** ver
> [`pendientes-cobro-dispersion.md`](./pendientes-cobro-dispersion.md) para los
> bloqueadores de credenciales, contrato de dispersión, conciliación y sandbox
> de [ADR-0053](./adr/0053-cobro-centralizado-dispersion-diaria.md).

> **Cierre de facturación electrónica:** ver
> [`pendientes-facturacion-electronica.md`](./pendientes-facturacion-electronica.md)
> para certificación DGI/proveedor, credenciales, XML/firma y decisión de
> piloto sin comprobante fiscal de [ADR-0049](./adr/0049-regiones-tributarias.md).

| # | Tema | Estado actual | Disparador | Diseño mínimo | Aceptación |
|---|---|---|---|---|---|
| 1 | **PITR real** | Implementado (2026-12-30, ADR-0081): `archive_mode=on` + `archive_timeout=60`, `wal_archive`, `db-basebackup`, `pitr-drill.sh` y restore a timestamp; RPO objetivo < 15 min | Un tenant con volumen alto o requisito de RPO < 15 min | Mantener retención y copia offsite del archivo WAL/base backup; medir RPO real en game day | Restaurar a un minuto concreto en staging y documentar RPO/RTO |
| 2 | **Scopes de API keys + auditoría de eventos** | Implementado (2026-12-31, ADR-0083): `scopes text[]` + allowlist, claim en JWT, enforcement gateway + middleware en los 14 servicios, `POST /api-keys/{id}/rotar` y eventos `api_key.creada/rotada/revocada/uso`; keys previas conservan todos los scopes | Integrador tercero o requisito de mínimo privilegio | Columna `scopes text[]` (o tabla), incluir en JWT, enforce en gateway/servicios, registrar creación/rotación/revocación/uso en `identity.auditoria` | Una key con scopes limitados no puede llamar rutas fuera de su alcance; la auditoría muestra cada evento |
| 3 | **SSRF hardening de webhooks** | Implementado (2026-12-03): bloquea IP literal, loopback, privadas, CGNAT, IPv4 mapeada y nombres que resuelven a la red interna (DNS rebinding); allowlist por tenant y egress proxy pendientes. Ver [cierre](./audits/2026-12-03-endurecimiento-ssrf-webhooks.md) | Webhooks de tenant ya operativos y auditoría de seguridad | Resolver DNS en la conexión y rechazar rangos no públicos; allowlist por tenant y egress proxy como siguiente capa | Alta de `http://127.0.0.1` rechazada; un nombre que resuelve a `127.0.0.1` tampoco se entrega |
| 4 | **Circuit breaker, reintentos y timeout por ruta en gateway** | Implementado (ADR-0056): breaker por destino, retry idempotente y timeout por destino | Latencia de un upstream afectando al resto | Estados cerrado/abierto/semiabierto, retry idempotente y timeout por destino | Un upstream caído no arrastra al gateway y se recupera solo |
| 5 | **Rotación de claves JWT (`kid`)** | Implementado (ADR-0055): `kid` en header, mapa `JWT_KEYS` y compatibilidad con tokens sin `kid` | Necesidad de rotar el secreto sin invalidar sesiones | `kid` en header, mapa de claves activas/antiguas y ventana de convivencia | Rotar el secreto sin cortar sesiones válidas |

### P2 — Escala horizontal

| # | Tema | Estado actual | Disparador | Diseño mínimo | Aceptación |
|---|---|---|---|---|---|
| 6 | **Rate limit y caché distribuidos** | Implementado para rate limit y circuit breaker (2026-12-30, ADR-0082): Redis compartido con `REDIS_URL`; con `GATEWAY_REPLICAS > 1` es obligatorio. La caché de lectura queda para otro ciclo | Más de una réplica del gateway o picos entre instancias | Extender Redis a caché de lectura solo cuando se mida contención | Dos réplicas comparten el mismo límite/circuito y no duplican conteos |
| 7 | **Réplicas de lectura** | Una `DATABASE_URL` para lectura/escritura | Reportes/analytics compitiendo con checkout | `DATABASE_REPLICA_URL` y pool de lectura separado por servicio; consistencia explícita | Reportes leen de réplica sin afectar la latencia de escritura |
| 8 | **Búsqueda dedicada** | Trigram GIN en PostgreSQL (`99_busqueda_trigram.sql`) | Catálogo > ~1M ítems o búsqueda semántica/facetada | Índice externo (OpenSearch/Meilisearch) con outbox de indexación y fallback a SQL | Búsqueda con facetas y relevancia sin degradar checkout |
| 9 | **OpenTelemetry real** | `OTEL_EXPORTER_OTLP_ENDPOINT` en `.env*`, sin crate ni exportador; logs JSON + Prometheus/Grafana propios | Necesidad de trazas entre servicios o correlación con APM | `tracing` + `opentelemetry-otlp` en un crate compartido, propagación W3C y muestreo configurable | Una orden se sigue de gateway a finance en el APM |

### P3 — Producto/plataforma

| # | Tema | Estado actual | Disparador | Diseño mínimo | Aceptación |
|---|---|---|---|---|---|
| 10 | **Pasarela de cobro de la suscripción** | Cobro manual con confirmación admin | Volumen de altas o cobro recurrente automático | Adaptador Stripe/BAC/POS sobre `suscripciones_plataforma`, webhook firmado y conciliación | Un pago activa/renueva sin intervención manual |
| 11 | **Factura/impuestos de la suscripción** | No se emite comprobante de plataforma | Requisito fiscal del SaaS | Serie/impuesto de plataforma separado de la facturación del tenant | El tenant descarga su comprobante de suscripción |
| 12 | **Plugin/SDK de capacidades** | Capacidad nueva = migración + código + `features.rs` + guard (ADR-0001); `packs` compone y `extensiones` da esquemas JSON | Un tercero debe añadir una capacidad sin tocar el core | Contrato de plugin (WASM/sidecar), registro firmado, versión y sandbox | Un plugin se registra/activa por tenant sin recompilar el core |
| 13 | **Rotación de refresh tokens** | Misma `jti` al renovar (`docs/decisiones.md`) | Requisito de seguridad de sesiones | Rotación con detección de reuso y cierre selectivo | Un refresh reutilizado revoca la familia |
| 14 | **Cobro en el alta del rol empresario** | El plan se exige al crear la primera empresa/negocio según los cupos; el registro sigue siendo libre | El producto decida cobrar antes de crear la primera empresa | Paso de pago en el registro o en el primer `POST /empresas`, con suscripción `pendiente` y bloqueo de la creación hasta confirmar | Un empresario sin pago no crea su primera empresa; un comprador no se ve afectado |

## Qué no se hará ahora (y por qué)

- **No** se usa Redis como caché general ni para lógica de negocio: solo es el
  estado compartido del gateway cuando hay ≥2 réplicas (ADR-0082); con una
  réplica/tests se conserva el estado local.
- **No** se cambia PostgreSQL por un motor de búsqueda: el trigram cubre el MVP
  y el costo operativo de un índice externo no se justifica todavía.
- **No** se convierte la plataforma en un motor de plugins: ADR-0001 decide
  explícitamente no construir un ERP universal ni un workflow genérico.
- **No** se amplía el RPO del PITR sin restore drill: ya está activo con
  `archive_mode=on`, base backup y ensayo `pitr-drill.sh` (ADR-0081); cualquier
  cambio de retención o archivo WAL exige actualizar el runbook y evidencia.

## Cómo se prioriza

1. Un ítem entra al sprint solo si tiene **disparador de negocio** (contrato,
   incidente o límite medido), no por completitud.
2. Toda capacidad nueva sigue el proceso de ADR-0001: migración aditiva + ADR +
   OpenAPI + `features.rs` + guard + tests.
3. Los ítems de seguridad (PITR, scopes, SSRF) se revisan en cada
   promoción a producción.
