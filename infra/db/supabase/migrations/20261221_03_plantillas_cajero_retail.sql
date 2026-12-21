-- Corrige el alcance de la migración 20261221_02 sin editarla (R-DB-6):
-- los permisos de comprobantes de cajero solo deben aplicarse a retail.
-- Farmacia queda fuera del alcance soportado (ADR-0059); sus plantillas se
-- retiran en la migración de soft-retire de verticales.
BEGIN;

UPDATE identity.plantillas_roles r
   SET permisos = jsonb_set(
     r.permisos,
     '{acciones}',
     COALESCE(
       (
         SELECT jsonb_agg(accion)
           FROM jsonb_array_elements_text(COALESCE(r.permisos->'acciones', '[]'::jsonb)) AS accion
          WHERE accion NOT IN (
            'facturacion.comprobantes.leer',
            'facturacion.comprobantes.emitir'
          )
       ),
       '[]'::jsonb
     ),
     true
   )
 WHERE r.vertical_id = 'farmacia'
   AND r.codigo = 'cajero';

COMMIT;
