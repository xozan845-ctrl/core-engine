# ADR-0069: Retiro de la participación configurable del vendedor y participación empresarial dinámica por oferta

- **Fecha:** 2026-12-29
- **Estado:** Aceptado
- **Reemplaza parcialmente:** ADR-25 histórico (participación del vendedor,
  `docs/decisiones.md`) y ADR-0058 (reparto del margen de reventa)

## Contexto

El ADR-25 histórico introdujo `participacion_porcentaje` como porcentaje configurable de
las ventas netas que recibe el vendedor, con el remanente para el empresario.
El campo se almacenaba en usuarios, asignaciones, invitaciones, tiendas,
ofertas, pedidos, comisiones y analítica, y viajaba en el JWT y en la cabecera
`x-user-participacion`.

El modelo económico del negocio solo necesita tres conceptos: el margen de la
oferta (precio de reventa menos precio base), la comisión de plataforma (12 %
por defecto) y la participación empresarial sobre el margen de reventa. La
comisión debe calcularse sobre el **margen de reventa**, no sobre el precio de
venta completo, para no absorber el margen del revendedor cuando el producto
tiene poca rotación. Además, la participación empresarial debe ser justa: los
productos con alta rotación aportan un porcentaje mayor del margen y los de
baja rotación el mínimo.

## Decisión

1. Se elimina por completo `participacion_porcentaje` del dominio del vendedor:
   UI de invitaciones, asignaciones y tiendas, contratos OpenAPI, claim JWT,
   cabecera `x-user-participacion`, tablas `identity.usuarios`,
   `identity.asignaciones_personal`, `stores.tiendas`
   (`commissions.comisiones` y `analytics.comisiones`), metadata de
   invitaciones y consumidores de eventos.
2. El reparto por línea de venta con vendedor queda así:
   - `margen_reventa = max(0, venta_neta − precio_base_línea)` (después de
     descuentos y cupones, antes de impuestos).
   - `comision_plataforma = round(margen_reventa × COMMISSION_RATE)`; se cobra
     primero y corresponde a la plataforma. `COMMISSION_RATE` sigue
     configurable y por defecto es `0.12` (12 %).
   - `participacion_empresa_cents = round(margen_reventa × porcentaje / 100)`,
     separada de la comisión. El porcentaje efectivo está entre **7 % y 35 %**.
   - El empresario recibe el **precio base de la línea más la participación
     empresarial**; el vendedor recibe el remanente del margen:
     `vendedor = max(0, margen_reventa − comision_plataforma − participacion_empresa)`.
   - Si la venta no supera el precio base, no hay margen: la comisión y la
     participación son 0 y el empresario recibe lo cobrado, sin montos negativos.
3. La participación empresarial es **por oferta/producto**, dinámica e
   inteligente:
   - Valor automático (cuando la oferta no tiene override): se calcula con las
     unidades del producto vendidas en los últimos 30 días en órdenes pagadas
     o posteriores (excluye canceladas y devueltas). Tramos: 0–7 unidades → 7 %;
     8–16 → 14 %; 17–30 → 22 %; más de 30 unidades → 35 %.
   - Override manual opcional por oferta (`stores.ofertas.participacion_empresa_porcentaje`),
     válido solo entre 7 y 35 %; `NULL` significa automático. Se puede editar
     desde `PATCH /api/v2/vendedores/productos/{id}` y desde la pantalla de
     ofertas del vendedor.
   - El porcentaje efectivo y los montos se congelan en la línea del pedido y en
     la comisión (`commissions.comisiones.participacion_empresa_porcentaje`).
4. `orders-service` conserva `precio_base_unitario_cents` en el snapshot de la
   línea de la orden y calcula el porcentaje efectivo al crear la orden. Las
   migraciones `20261229_02_participacion_sin_vendedor.sql`,
   `20261229_03_participacion_empresa_dinamica.sql` y
   `20261229_04_participacion_empresa_max_35.sql` son forward-only: las ventas
   históricas conservan sus montos congelados y no se recalculan.

## Consecuencias

- Desaparecen `PARTICIPACION_INVALIDA` por porcentaje de vendedor y
  `PARTICIPACION_EMPRESA_EXCEDE_VENTA`; el reparto siempre suma el total cobrado
  y no produce montos negativos.
- Los contratos públicos de identidad y tiendas dejan de exponer
  `participacion_porcentaje`; el JWT y las cabeceras internas dejan de
  transportarlo.
- `commissions.comisiones.monto_empresario_cents` representa el precio base del
  empresario (o el restante mínimo si no alcanza) y
  `participacion_empresa_cents` registra la participación del margen por
  separado, ahora con su porcentaje efectivo.
- El checkout consulta la rotación de los últimos 30 días en `orders.orden_vista`;
  si la consulta falla, degrada al mínimo del 7 %.

## Criterios de aceptación

- La comisión de plataforma se calcula como 12 % del margen de reventa
  (`venta_neta − precio_base`) y no sobre el precio de venta completo.
- La participación empresarial automática aplica los tramos 0–7 → 7 %,
  8–16 → 14 %, 17–30 → 22 % y más de 30 unidades → 35 %.
- El override manual de la oferta acepta solo enteros entre 7 y 35; `null` o
  vacío vuelve al cálculo automático por rotación.
- El vendedor no expone ni configura `participacion_porcentaje` en UI, DTO,
  JWT, cabeceras internas, tablas ni consumidores de eventos.
- Los montos de cada venta quedan congelados en la orden y en la comisión; una
  devolución compensa de forma proporcional sin montos negativos.
- Las migraciones son forward-only y los contratos OpenAPI, README y ADR están
  sincronizados con los campos y rangos vigentes.
