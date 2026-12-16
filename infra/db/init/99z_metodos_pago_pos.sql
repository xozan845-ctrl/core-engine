-- Métodos de pago del POS de empresa.
--
-- El frontend de ventas expone efectivo, tarjeta, transferencia, PayPal, otro
-- y pago separado. La pasarela online `tarjeta` nace inactiva (ADR-0048), así
-- que el cobro presencial con tarjeta usa un código manual propio que no
-- dispara un cargo externo. Los métodos manuales quedan pendientes de
-- confirmación, igual que efectivo y transferencia.
BEGIN;

INSERT INTO orders.metodos_pago
  (codigo, nombre, requiere_confirmacion, activo, config)
VALUES
  ('tarjeta_presencial', 'Tarjeta presencial', true, true, '{}'::jsonb),
  ('paypal', 'PayPal', true, true, '{}'::jsonb),
  ('otro', 'Otro', true, true, '{}'::jsonb),
  ('separado', 'Pago separado', true, true, '{}'::jsonb)
ON CONFLICT (codigo) DO UPDATE
SET nombre = EXCLUDED.nombre,
    requiere_confirmacion = EXCLUDED.requiere_confirmacion,
    activo = EXCLUDED.activo,
    config = EXCLUDED.config,
    actualizado_en = NOW();

COMMIT;
