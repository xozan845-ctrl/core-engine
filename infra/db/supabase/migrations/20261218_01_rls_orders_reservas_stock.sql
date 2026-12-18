-- RLS de la confirmación local de reserva de stock de órdenes (ADR-0013).
--
-- Solo los consumidores/jobs con claim de servicio y administradores pueden
-- leer o escribir el marcador; los usuarios de negocio no lo exponen.
BEGIN;

ALTER TABLE orders.reservas_stock ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS reservas_stock_admin ON orders.reservas_stock;
CREATE POLICY reservas_stock_admin ON orders.reservas_stock
  FOR ALL TO authenticated
  USING (auth.rol() IN ('super_admin', 'admin'))
  WITH CHECK (auth.rol() IN ('super_admin', 'admin'));

COMMIT;
