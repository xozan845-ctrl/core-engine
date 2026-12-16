-- Clientes de comercio ↔ partes universales.
--
-- Los clientes creados después del backfill de `36_partes_compatibilidad` se
-- guardaban solo en `finance.workspace_registros`; al vender con ese cliente,
-- `orders.orden_vista.parte_id` violaba la FK a `identity.partes` (500).
-- Se crea la parte faltante, se enlaza `parte_id` y se expone `buyerId` para
-- que la venta use un identificador de parte válido. Idempotente.
BEGIN;

WITH candidatos AS (
  SELECT r.id AS legacy_id,
         r.tenant_id AS empresa_id,
         CASE WHEN trim(COALESCE(r.datos->>'company', '')) <> '' THEN 'organizacion' ELSE 'persona' END AS tipo,
         trim(COALESCE(r.datos->>'name', '')) AS nombre,
         trim(COALESCE(r.datos->>'company', '')) AS nombre_comercial,
         jsonb_build_object(
           'origen', 'finance.workspace_registros:clientes',
           'legacy_id', r.id::text
         ) AS metadata,
         e.creado_por
    FROM finance.workspace_registros r
    JOIN identity.empresas e ON e.id = r.tenant_id
   WHERE r.recurso = 'clientes'
     AND r.eliminado_en IS NULL
     AND r.parte_id IS NULL
     AND trim(COALESCE(r.datos->>'name', '')) <> ''
     AND NOT EXISTS (
       SELECT 1
         FROM identity.partes p
        WHERE p.empresa_id = r.tenant_id
          AND p.eliminado_en IS NULL
          AND p.metadata->>'origen' = 'finance.workspace_registros:clientes'
          AND p.metadata->>'legacy_id' = r.id::text
     )
)
INSERT INTO identity.partes
  (empresa_id, tipo, nombre, nombre_comercial, metadata, creado_por)
SELECT empresa_id, tipo, nombre, nombre_comercial, metadata, creado_por
  FROM candidatos;

UPDATE finance.workspace_registros r
   SET parte_id = p.id,
       actualizado_en = NOW()
  FROM identity.partes p
 WHERE r.recurso = 'clientes'
   AND r.eliminado_en IS NULL
   AND r.parte_id IS NULL
   AND p.empresa_id = r.tenant_id
   AND p.eliminado_en IS NULL
   AND p.metadata->>'origen' = 'finance.workspace_registros:clientes'
   AND p.metadata->>'legacy_id' = r.id::text;

UPDATE finance.workspace_registros
   SET datos = jsonb_set(datos, '{buyerId}', to_jsonb(parte_id::text), true),
       actualizado_en = NOW()
 WHERE recurso = 'clientes'
   AND eliminado_en IS NULL
   AND parte_id IS NOT NULL
   AND COALESCE(datos->>'buyerId', '') <> parte_id::text;

COMMIT;
