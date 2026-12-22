-- Datos comerciales y de contacto públicos de la tienda.
--
-- Habilita la edición de nombre, descripción y contacto desde
-- `PATCH /api/v2/tiendas/{id}` y su exposición en la ficha pública. Es una
-- migración incremental e idempotente: no modifica migraciones anteriores
-- (R-DB-6).
BEGIN;

ALTER TABLE stores.tiendas
  ADD COLUMN IF NOT EXISTS correo_contacto text NOT NULL DEFAULT '',
  ADD COLUMN IF NOT EXISTS telefono text NOT NULL DEFAULT '',
  ADD COLUMN IF NOT EXISTS direccion text NOT NULL DEFAULT '',
  ADD COLUMN IF NOT EXISTS ciudad text NOT NULL DEFAULT '',
  ADD COLUMN IF NOT EXISTS departamento text NOT NULL DEFAULT '',
  ADD COLUMN IF NOT EXISTS pais text NOT NULL DEFAULT '',
  ADD COLUMN IF NOT EXISTS latitud double precision,
  ADD COLUMN IF NOT EXISTS longitud double precision;

DO $$
BEGIN
  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint WHERE conname = 'tiendas_latitud_check'
  ) THEN
    ALTER TABLE stores.tiendas
      ADD CONSTRAINT tiendas_latitud_check
      CHECK (latitud IS NULL OR (latitud >= -90 AND latitud <= 90));
  END IF;

  IF NOT EXISTS (
    SELECT 1 FROM pg_constraint WHERE conname = 'tiendas_longitud_check'
  ) THEN
    ALTER TABLE stores.tiendas
      ADD CONSTRAINT tiendas_longitud_check
      CHECK (longitud IS NULL OR (longitud >= -180 AND longitud <= 180));
  END IF;
END $$;

COMMIT;
