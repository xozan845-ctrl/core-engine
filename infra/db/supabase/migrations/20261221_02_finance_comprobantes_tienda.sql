-- Aísla comprobantes por tienda y habilita permisos específicos para cajeros.
-- Los comprobantes vinculados a órdenes conservan su tienda histórica.
BEGIN;

ALTER TABLE finance.comprobantes
  ADD COLUMN IF NOT EXISTS tienda_id uuid;

UPDATE finance.comprobantes c
   SET tienda_id = o.tienda_id
  FROM orders.orden_vista o
 WHERE o.id = c.orden_id
   AND c.tienda_id IS NULL;

CREATE INDEX IF NOT EXISTS idx_comprobantes_tienda_creado
  ON finance.comprobantes (tienda_id, creado_en DESC)
  WHERE tienda_id IS NOT NULL;

INSERT INTO identity.permisos (codigo, modulo, nombre, descripcion) VALUES
  ('facturacion.comprobantes.leer', 'finance', 'Leer comprobantes', 'Consultar comprobantes de la tienda asignada.'),
  ('facturacion.comprobantes.emitir', 'finance', 'Emitir comprobantes', 'Emitir facturas para ventas de la tienda asignada.')
ON CONFLICT (codigo) DO UPDATE
  SET modulo = EXCLUDED.modulo,
      nombre = EXCLUDED.nombre,
      descripcion = EXCLUDED.descripcion,
      activo = true;

-- Mantiene las acciones actuales y hace la actualización idempotente.
UPDATE identity.plantillas_roles r
   SET permisos = jsonb_set(
     r.permisos,
     '{acciones}',
     (
       SELECT jsonb_agg(DISTINCT accion)
         FROM (
           SELECT jsonb_array_elements_text(COALESCE(r.permisos->'acciones', '[]'::jsonb)) AS accion
           UNION ALL SELECT 'facturacion.comprobantes.leer'
           UNION ALL SELECT 'facturacion.comprobantes.emitir'
         ) acciones
     ),
     true
   )
 WHERE r.vertical_id IN ('retail', 'farmacia')
   AND r.codigo = 'cajero';

-- Policy restrictive: no amplía permisos existentes y exige coincidencia exacta
-- de tienda para personal con rol empresarial; sin tienda asignada, falla cerrado.
ALTER TABLE finance.comprobantes ENABLE ROW LEVEL SECURITY;
DROP POLICY IF EXISTS comprobantes_tienda_restrictiva ON finance.comprobantes;
CREATE POLICY comprobantes_tienda_restrictiva ON finance.comprobantes
  AS RESTRICTIVE FOR ALL TO authenticated
  USING (
    auth.rol() IN ('super_admin', 'admin')
    OR NULLIF(auth.jwt() ->> 'rol_empresa_id', '') IS NULL
    OR (
      NULLIF(auth.jwt() ->> 'tienda_id', '') IS NOT NULL
      AND tienda_id::text = auth.jwt() ->> 'tienda_id'
    )
  )
  WITH CHECK (
    auth.rol() IN ('super_admin', 'admin')
    OR NULLIF(auth.jwt() ->> 'rol_empresa_id', '') IS NULL
    OR (
      NULLIF(auth.jwt() ->> 'tienda_id', '') IS NOT NULL
      AND tienda_id::text = auth.jwt() ->> 'tienda_id'
    )
  );

COMMIT;
