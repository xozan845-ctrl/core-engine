# ADR-0070: Integración field-service ↔ logistics-service por parada completada

- **Fecha**: 2026-12-29
- **Estado**: Aceptado
- **Ámbito**: `field-service`, `logistics-service`, PostgreSQL, RabbitMQ, compose
- **Referencias**: [ADR-0008](./0008-field-service-en-rust.md), [ADR-0010](./0010-logistics-service-en-rust.md), [ADR-0002](./0002-envelope-y-desacoplamiento.md), [ADR-0054](./0054-rls-obligatorio.md)

## Contexto

Las paradas de `field-service` y los envíos de `logistics-service` operaban sin
vínculo: completar una parada en campo no actualizaba el envío logístico, y
`field-service` no publicaba eventos (perfil `core`, sin outbox funcional) pese
a declarar `field.outbox` en su manifiesto y compose. Se necesita una
integración asíncrona que respete R-AR-2 (sin mutaciones críticas por HTTP
síncrono) y R-AR-3 (outbox en la misma transacción).

## Decisión

1. **Vínculo explícito**: `field.paradas` incorpora `envio_id` opcional y
   evidencia POD opcional (`pod_receptor`, `pod_foto_objeto_id`,
   `pod_firma_objeto_id`, `pod_notas`) vía
   `infra/db/init/99d_field_parada_envio.sql`. El API de paradas acepta
   `envioId`, `podReceptor`, `podFotoObjetoId`, `podFirmaObjetoId` y
   `podNotas`, validados por DTO; al listar/actualizar se exponen como
   `envio_id`, `pod_*`.
2. **Perfil transactional en field-service**: `service.json` declara
   `publishes: ["field.parada.completada"]`; se añaden `src/outbox.rs` y
   `src/rabbit.rs` (publicación confirmada con timeouts y reconexión), y
   `main.rs` conecta RabbitMQ, arranca el publicador del outbox y lo cierra en
   el apagado. `Config` lee `RABBITMQ_URL` y `OUTBOX_TABLA` (fail-fast) y el
   compose aporta `RABBITMQ_URL` a `field-service`.
3. **Evento**: al pasar una parada de `completada=false` a `true`, en la misma
   transacción del UPDATE se inserta `field.parada.completada` en
   `field.outbox` con `empresa_id`, `ruta_id`, `parada_id`, `envio_id`,
   `pedido_id`, `parte_id`, `receptor` (POD o nombre de la parada),
   `pod_foto_objeto_id`, `pod_firma_objeto_id`, `pod_notas` y
   `completada_en`; repetir el estado no duplica el evento.
4. **Consumo en logistics-service**: `logistics-service` declara consumir
   `field.parada.completada` (cola `logistics.pagos`) y su consumidor
   idempotente por `event_id` llama a `entregar_por_parada`:
   - valida que el envío pertenezca a la empresa del evento y no esté
     `entregada`/`cancelada` ni sin flota;
   - registra el POD operativo de la parada y avanza el envío a `entregada`
     (propagando la transición de la orden cuando todos los envíos quedan
     entregados);
   - eventos sin `envio_id` o envíos ya finalizados se registran como
     procesados sin mutar nada.

## Consecuencias

- La operación de campo y la logística quedan coordinadas por eventos, sin
  escrituras cruzadas de esquemas (R-DB-1) ni llamadas síncronas críticas.
- `field-service` gana dependencia operativa de RabbitMQ; los entornos deben
  definir `RABBITMQ_URL` (ya disponible en compose y `.env`).
- La evidencia POD de la parada se conserva en el evento y en el envío; si no
  se aporta foto/firma, la parada completada sigue siendo la evidencia
  operativa de la entrega (documentado para auditoría).
- Pruebas: integración PostgreSQL de `field-service` (evento único, payload y
  no duplicación), integración de `logistics-service` (consumo idempotente,
  POD, transición de orden, evento sin envío) y unitarias de outbox/consumidor.

## Criterios de aceptación

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` y tests de
  `field-service` y `logistics-service` en verde.
- `npm run rules:check`, `npm run swagger:export`, manifiesto de migraciones y
  reporte de arquitectura actualizados.
