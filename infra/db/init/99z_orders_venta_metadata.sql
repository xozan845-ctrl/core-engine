-- Notas y fecha de venta en la proyección de órdenes (POS de empresa).
--
-- `notas` y `fecha_venta` viven en el evento OrderCreatedEvent y se proyectan
-- a `orders.orden_vista`; `creado_en` sigue siendo el instante real de
-- registro para auditoría. La fecha de venta es una fecha calendario elegida
-- por el usuario en el POS (nullable en órdenes históricas).
BEGIN;

ALTER TABLE orders.orden_vista
  ADD COLUMN IF NOT EXISTS notas text NOT NULL DEFAULT '',
  ADD COLUMN IF NOT EXISTS fecha_venta date;

CREATE OR REPLACE FUNCTION orders.fn_aplicar_evento(
  p_event_id uuid, p_aggregate_id uuid, p_tipo text, p_payload jsonb, p_version int, p_creado_en timestamptz
) RETURNS void LANGUAGE plpgsql AS $$
DECLARE
  v_vendedor uuid; v_comprador uuid; v_tienda uuid;
  v_total int; v_comision int; v_impuesto int; v_moneda text;
  v_items jsonb; v_direccion jsonb;
  v_notas text; v_fecha_venta date;
  v_nuevo_estado text;
BEGIN
  CASE p_tipo
    WHEN 'OrderCreatedEvent' THEN
      v_vendedor := (p_payload->'items'->0->>'vendedor_id')::uuid;
      v_comprador := COALESCE(p_payload->>'comprador_id', p_payload->>'cliente_id')::uuid;
      v_tienda := (p_payload->'items'->0->>'tienda_id')::uuid;
      v_total := (p_payload->>'total_cents')::int;
      v_impuesto := COALESCE((p_payload->>'impuesto_cents')::int, 0);
      v_comision := COALESCE((p_payload->>'comision_cents')::int, 0);
      v_moneda := COALESCE(NULLIF(p_payload->>'moneda', ''), 'NIO');
      v_items := COALESCE(p_payload->'items', '[]'::jsonb);
      v_direccion := NULL;
      v_notas := COALESCE(p_payload->>'notas', '');
      v_fecha_venta := NULLIF(p_payload->>'fecha_venta', '')::date;
      INSERT INTO orders.orden_vista (
        id, vendedor_id, comprador_id, tienda_id, estado, total_cents,
        impuesto_cents, comision_cents, descuento_cupon_cents, cupon_codigo,
        moneda, items_json, direccion_envio, creado_en, tipo_orden,
        fulfillment_config, parte_id, metodo_pago, notas, fecha_venta
      )
      VALUES (
        p_aggregate_id, v_vendedor, v_comprador, v_tienda, 'creada', v_total,
        v_impuesto, v_comision,
        COALESCE((p_payload->>'descuento_cupon_cents')::int, 0),
        NULLIF(p_payload->>'cupon_codigo', ''),
        v_moneda, v_items, v_direccion, p_creado_en,
        p_payload->>'tipo_orden',
        COALESCE(p_payload->'fulfillment_config', '{}'::jsonb),
        NULLIF(p_payload->>'cliente_parte_id', '')::uuid,
        COALESCE(NULLIF(p_payload->>'metodo_pago', ''), 'simulado'),
        v_notas,
        v_fecha_venta
      );

    WHEN 'OrderStatusUpdatedEvent' THEN
      v_nuevo_estado := p_payload->>'estado';
      CASE v_nuevo_estado
        WHEN 'pagada' THEN
          UPDATE orders.orden_vista SET estado = 'pagada', pagada_en = p_creado_en, actualizado_en = NOW() WHERE id = p_aggregate_id;
        WHEN 'en_preparacion' THEN
          UPDATE orders.orden_vista SET estado = 'en_preparacion', actualizado_en = NOW() WHERE id = p_aggregate_id;
        WHEN 'enviada' THEN
          UPDATE orders.orden_vista SET estado = 'enviada', enviada_en = p_creado_en, actualizado_en = NOW() WHERE id = p_aggregate_id;
        WHEN 'entregada' THEN
          UPDATE orders.orden_vista SET estado = 'entregada', entregada_en = p_creado_en, actualizado_en = NOW() WHERE id = p_aggregate_id;
        WHEN 'cancelada' THEN
          UPDATE orders.orden_vista SET estado = 'cancelada', cancelada_en = p_creado_en, actualizado_en = NOW() WHERE id = p_aggregate_id;
        WHEN 'devuelta' THEN
          UPDATE orders.orden_vista SET estado = 'devuelta', devuelta_en = p_creado_en, actualizado_en = NOW() WHERE id = p_aggregate_id;
        ELSE
          UPDATE orders.orden_vista SET estado = v_nuevo_estado, actualizado_en = NOW() WHERE id = p_aggregate_id;
      END CASE;

    ELSE
      NULL;
  END CASE;

  INSERT INTO orders.orden_timeline (order_id, tipo, payload, version, creado_en)
  VALUES (p_aggregate_id, p_tipo, p_payload, p_version, p_creado_en);
END;
$$;

COMMIT;
