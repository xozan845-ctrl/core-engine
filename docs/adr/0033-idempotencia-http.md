# ADR-0033 — Idempotencia HTTP en mutaciones críticas

- **Fecha:** 2026-11-19
- **Actualizado:** 2026-12-30
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0013](./0013-orders-service-en-rust.md),
  [ADR-0027](./0027-pagos-proveedor-reembolsos.md),
  [ADR-0047](./0047-onboarding-idempotente.md)

## Contexto

Un reintento de red, un doble clic o un cliente que repite `POST /orders` podía
crear dos órdenes, reservar stock dos veces o duplicar un pago. El versionado
optimista del event store protege la concurrencia del agregado, pero no la
intención del cliente.

La primera implementación vivía solo en orders-service y documentaba la
cabecera como opcional, mientras `R-DI-4` y los principios de arquitectura la
exigían en mutaciones críticas. Además, finance, commissions e inventory no
tenían idempotencia HTTP, aunque sus `POST` mueven dinero, stock y
liquidaciones.

## Decisión

1. **Política única de la cabecera `Idempotency-Key`.**
   - Es **obligatoria** en los `POST` críticos de dinero, stock y liquidaciones
     (crear orden, confirmar/reembolsar pagos, devoluciones, asientos,
     comprobantes, caja, créditos, gastos, compras, declaraciones,
     liquidaciones, dispersión, lotes/movimientos/transferencias de inventario).
   - Es **opcional en el resto** de mutaciones públicas
     (`POST/PUT/PATCH/DELETE` bajo `/api/v2/**`): si el cliente la envía, se
     aplica replay y detección de reutilización; si no la envía, la mutación se
     ejecuta normalmente.
   - Es opaca, de 8 a 255 caracteres; el gateway la reenvía al servicio de
     destino. Las rutas `/internal/**` no participan.
   - `POST /api/v2/onboarding` mantiene su idempotencia obligatoria específica
     (`identity.provisioning_jobs`, ADR-0047) y se declara como ruta delegada.
2. **Middleware y contrato compartidos.** La implementación vive en
   `packages/idempotencia-http`; cada servicio crítico la monta como middleware
   Axum y declara su tabla, retención y rutas obligatorias en
   `packages/idempotencia-http/contrato.json`. Una suite de reglas
   (`data-idempotencia-http`) cruza el contrato con OpenAPI, dependencias,
   Dockerfiles y migraciones.
3. **Alcance por actor y clave.** Cada servicio persiste en su propia tabla
   `<schema>.idempotencia_http` con PK `(actor_id, clave)` y columnas método,
   ruta, hash del cuerpo, estado, status, content-type y respuesta. Los actores
   (`x-user-id`) quedan aislados y los reintentos de otro actor no colisionan.
4. **Replay de la respuesta.** Si la clave ya está `completada` y coinciden
   método, ruta (incluida query) y hash del cuerpo, se devuelve la respuesta 2xx
   original con `Idempotency-Replayed: true` sin ejecutar el handler.
5. **Clave reutilizada.** Si la misma clave llega con otro método, ruta o
   cuerpo, se responde `422 IDEMPOTENCIA_CLAVE_REUTILIZADA`.
6. **Solicitud concurrente.** Si la clave está `en_proceso`, se responde
   `409 IDEMPOTENCIA_EN_PROCESO`; no se ejecuta el handler.
7. **Cabecera inválida o ausente en crítico.** Una clave con longitud fuera de
   8–255 responde `400 IDEMPOTENCIA_INVALIDA`. Un `POST` crítico sin cabecera
   responde `400 IDEMPOTENCIA_REQUERIDA`.
8. **Errores no se cachean.** Las respuestas no 2xx eliminan el registro para
   que el cliente pueda corregir y reintentar.
9. **Limpieza.** Un worker horario por servicio borra respuestas completadas
   con más de 7 días y registros `en_proceso` con más de 15 minutos. Los 7 días
   superan los mínimos de `R-DI-4` (24 h financiero y 1 h inventario).
10. **Cobertura.** El middleware se monta en `orders-service`,
    `finance-service`, `commissions-service`, `inventory-service` e
    `identity-service` (en identity, las mutaciones distintas de onboarding).
    El contrato público de OpenAPI documenta `Idempotency-Key` con
    `required: true` en los `POST` críticos y `required: false` en el resto.

## Consecuencias

- **Positivas:** reintentos seguros en órdenes, pagos, devoluciones,
  cotizaciones, finanzas, comisiones, inventario y onboarding; el cliente puede
  reintentar sin duplicar efectos y la política ya no depende del servicio.
- **Contrato:** `Idempotency-Key` documentada en OpenAPI; códigos
  `IDEMPOTENCIA_REQUERIDA` (400), `IDEMPOTENCIA_INVALIDA` (400),
  `IDEMPOTENCIA_EN_PROCESO` (409) y `IDEMPOTENCIA_CLAVE_REUTILIZADA` (422).
- **Datos:** migraciones `99_idempotencia_http.sql` y
  `99_idempotencia_http_multiservicio.sql`; las tablas quedan bajo RLS de
  administración/servicio y se crean con `transaccion_servicio()`.
- **Operación:** el middleware guarda la respuesta completa en `bytea`; las
  respuestas JSON de mutaciones son pequeñas. El almacenamiento crece con cada
  clave y se poda cada hora.
- **Dependencias:** los servicios críticos comparten la crate
  `idempotencia-http`; su Dockerfile copia la crate desde el contexto raíz.
- **Pendiente:** política de espera en lugar de 409 para solicitudes
  concurrentes y adopción del middleware opcional en servicios sin mutaciones
  críticas de dinero/stock/liquidaciones.

## Criterios de aceptación

- Dos `POST /orders` con la misma clave y cuerpo crean una sola orden.
- El reintento devuelve el mismo `id` y `Idempotency-Replayed: true`.
- La misma clave con otro cuerpo responde 422.
- La misma clave con otro actor no colisiona.
- Un error de validación no queda cacheado: el siguiente intento se ejecuta.
- La confirmación de un pago es idempotente con la misma clave.
- Un `POST` crítico de finance, commissions o inventory sin `Idempotency-Key`
  responde `400 IDEMPOTENCIA_REQUERIDA`; con la misma clave y cuerpo repetidos
  ejecuta una sola vez y devuelve `Idempotency-Replayed: true`.
- Una mutación no crítica sin `Idempotency-Key` sigue funcionando; si el cliente
  la envía, también se reproduce de forma idempotente.
- OpenAPI y la suite `data-idempotencia-http` fallan si un `POST` crítico queda
  sin `required: true` o si un servicio deja de usar el middleware compartido.
