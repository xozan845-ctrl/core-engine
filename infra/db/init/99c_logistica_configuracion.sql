-- ADR-0075: configuracion operativa de logistica por empresa.
BEGIN;

CREATE TABLE IF NOT EXISTS logistics.configuracion (
  empresa_id              uuid PRIMARY KEY,
  nombre_operacion        text NOT NULL DEFAULT 'Operación logística'
                            CHECK (char_length(trim(nombre_operacion)) BETWEEN 2 AND 120),
  telefono_contacto       text
                            CHECK (telefono_contacto IS NULL OR char_length(telefono_contacto) <= 32),
  correo_contacto         text
                            CHECK (correo_contacto IS NULL OR char_length(correo_contacto) <= 160),
  hora_corte              text
                            CHECK (hora_corte IS NULL OR hora_corte ~ '^([01][0-9]|2[0-3]):[0-5][0-9]$'),
  permitir_contraentrega  boolean NOT NULL DEFAULT false,
  notificar_incidencias   boolean NOT NULL DEFAULT true,
  creado_en               timestamptz NOT NULL DEFAULT NOW(),
  actualizado_en          timestamptz NOT NULL DEFAULT NOW()
);

COMMIT;
