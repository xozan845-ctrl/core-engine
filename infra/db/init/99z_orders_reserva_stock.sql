-- Confirmación asíncrona de la saga de stock en orders (ADR-0013).
--
-- Una orden nace `creada` y sólo puede pasar a `pagada` cuando inventory
-- confirmó la reserva (`stock.reservado`). Esta tabla registra esa confirmación
-- localmente para que la confirmación de pago no adelante una orden que luego
-- se cancelará por falta de stock.
CREATE TABLE IF NOT EXISTS orders.reservas_stock (
  order_id     uuid PRIMARY KEY,
  reservado_en timestamptz NOT NULL DEFAULT NOW()
);

ALTER TABLE orders.reservas_stock ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS reservas_stock_admin ON orders.reservas_stock;
CREATE POLICY reservas_stock_admin ON orders.reservas_stock
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'admin'));

-- Las órdenes manuales creadas antes de este despliegue que seguían `creada`
-- pudieron procesar su reserva sin marcador; se preserva su confirmación.
INSERT INTO orders.reservas_stock (order_id)
SELECT id FROM orders.orden_vista WHERE estado = 'creada'
ON CONFLICT (order_id) DO NOTHING;
