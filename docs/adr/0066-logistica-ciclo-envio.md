# ADR-0066: Ciclo de vida auditable de envíos logísticos

- **Fecha**: 2026-12-29
- **Estado**: Aceptado
- **Ámbito**: `logistics-service`, esquema `logistics`, transiciones de envío y orden
- **Referencias**: [ADR-0010](./0010-logistics-service-en-rust.md), [ADR-0002](./0002-envelope-y-desacoplamiento.md), [ADR-0043](./0043-cierre-p0-retail-flota.md)

## Contexto

`logistics-service` validaba únicamente que el estado destino estuviera en la
lista permitida (`enviada`, `entregada`, `cancelada`), pero no la transición
desde el estado actual. Eso permitía pasar de `entregada` a `cancelada` o de
`cancelada` a `entregada`, y `PATCH /api/v2/orders/{id}/estado` podía marcar
una orden como `entregada` sin que sus envíos lo estuvieran. Además `motivo` se
aceptaba en el contrato pero no se persistía, y no quedaba trazabilidad de quién
cambió el estado ni cuándo.

## Decisión

1. **Máquina de estados del envío**: solo se permiten
   `en_preparacion → enviada | cancelada` y `enviada → entregada | cancelada`.
   `entregada` y `cancelada` son terminales; cualquier otra transición responde
   `400 TRANSICION_INVALIDA`.
2. **Historial durable**: nueva tabla `logistics.envio_eventos` con
   `envio_id`, `estado_anterior`, `estado_nuevo`, `motivo`, `actor_usuario_id`
   y `creado_en`, con índice `(envio_id, creado_en)` y RLS por tenant/rol
   (migración incremental `20261229_03_logistica_envio_eventos.sql`). La
   transición y el insert del evento ocurren en la misma transacción.
3. **Orden entregada coherente**: `avanzar_estado_orden` a `entregada` exige
   que todos los envíos de la orden estén en `entregada` (o que la orden no
   tenga envíos logísticos, p. ej. fulfillment digital/retiro); si quedan
   pendientes responde `ENVIOS_PENDIENTES`. La comprobación de POD se mantiene.
4. **POD**: se conserva la exigencia de POD antes de `entregada` cuando la
   capacidad `logistica_pod` está activa.

## Consecuencias

- Las transiciones inválidas dejan de ser posibles y cada cambio de estado tiene
  evidencia auditable con motivo y actor.
- El `PATCH` de orden ya no puede adelantar la comisión con envíos pendientes.
- Un consumidor o UI futura puede exponer el historial leyendo
  `logistics.envio_eventos` (siguiente iteración: endpoint de lectura).
- Requiere migración aditiva y política RLS nueva; el rollback es redespliegue
  de la imagen anterior sin revertir DDL (R-CD-5).

## Criterios de aceptación

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` y
  `cargo test` verdes en `logistics-service`.
- Pruebas de integración PostgreSQL: transición válida guarda evento con motivo
  y actor; transición inválida devuelve `TRANSICION_INVALIDA` sin residuos;
  orden con envíos pendientes devuelve `ENVIOS_PENDIENTES`.
- `npm run db:migrations`, `npm run rules:check` y `npm run architecture:check`
  sin drift.
