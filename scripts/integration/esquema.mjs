/**
 * Esquema final para las suites de integración (ADR-0018).
 *
 * Aplica la cadena mínima que crea `item`, `pricing` e `inventory` y retira
 * `catalog`. Evita las migraciones de PostGIS porque el job de contratos usa
 * `postgres:16-alpine`. El preludio replica los roles y helpers `auth.*` que
 * necesitan las políticas RLS de las migraciones intermedias.
 */
import { readFile } from 'node:fs/promises';

const MIGRACIONES = [
  '01_esquemas.sql',
  '01c_cqrs_catalog.sql',
  '01e_adr25_empresas.sql',
  '01f_slugs.sql',
  '01h_catalogo_por_empresa.sql',
  '01i_variantes_imagenes.sql',
  '24_multi_vertical.sql',
  '29_vertical_packs.sql',
  '30_pack_backfill.sql',
  '32_pack_builder.sql',
  '37_personal_empresa.sql',
  '77_negocios_empresa.sql',
  '78_negocios_capacidades.sql',
  '99z_negocio_addons.sql',
  '11_catalogo_productos_servicios.sql',
  '12_catalogo_operaciones_avanzadas.sql',
  '25_catalog_items.sql',
  '26_stores_items.sql',
  '42a_catalog_items_vista_reset.sql',
  '43_catalog_item_model.sql',
  '44_catalog_items_metadatos.sql',
  '48_catalog_retiro_legacy.sql',
  '53_reservas_lotes.sql',
  '59_catalog_item_tarifas.sql',
  '60_catalog_item_componentes.sql',
  '64_listas_precio_escalas.sql',
  '65_inventario_ubicaciones.sql',
  '66_item_series.sql',
  '75_inventory_schema.sql',
  '79_pricing_schema.sql',
  '81_item_schema.sql',
  '83_item_fk_externas.sql',
  '84_inventory_stock_owner.sql',
  '85_retiro_catalog.sql',
  '95_precio_stock_columnas.sql',
  '97_fiscal_tenant.sql',
  '99_regiones_tributarias.sql',
  '99z_regiones_fiscal_completo.sql',
];

const MIGRACIONES_PACKS_RETAIL = [
  '99z_retail_packs.sql',
  '99z_retail_packs_servicios.sql',
];

const MIGRACIONES_SUPABASE = [
  '20261221_04_alcance_verticales_retail_flota.sql',
  '20261221_05_retiro_scheduling_reserva.sql',
  '20261221_06_limpieza_catalogo_retirado.sql',
  '20261221_07_limpieza_scheduling_reserva.sql',
  '20261222_01_remediacion_capacidades_tenants.sql',
  '20261222_02_tienda_datos_contacto.sql',
  '20261223_01_plantillas_cajero_ofertas.sql',
  '20261223_02_rls_ofertas_personal_asignado.sql',
];

/**
 * Capacidades creadas por migraciones posteriores que el fixture mínimo no
 * carga (para no arrastrar sus tablas/dependencias) pero que los packs retail
 * especializados referencian en `identity.pack_capacidades`.
 */
const CAPACIDADES_PACKS_RETAIL = `
INSERT INTO identity.capacidades (codigo, nombre, modulo) VALUES
  ('analitica_negocios', 'Analitica de negocios', 'analytics'),
  ('contratos', 'Contratos y depositos', 'orders'),
  ('facturacion_electronica', 'Facturación electrónica y PDF', 'finanzas'),
  ('fidelizacion', 'Fidelización', 'loyalty'),
  ('fulfillment_digital', 'Entrega digital', 'orders'),
  ('inteligencia_mercado', 'Inteligencia de mercado', 'intelligence'),
  ('mesas', 'Mesas y comandas', 'orders'),
  ('registros', 'Registros operativos', 'records'),
  ('resenas_verificadas', 'Reseñas con compra verificada', 'tienda'),
  ('suscripciones', 'Suscripciones y recurrencia', 'orders'),
  ('ventas_credito', 'Ventas a credito', 'finance')
ON CONFLICT (codigo) DO NOTHING;

INSERT INTO identity.vertical_capacidades
  (vertical_codigo, capacidad_codigo, config, activo)
SELECT v.codigo, c.codigo, '{}'::jsonb, c.activo
  FROM identity.verticales v
  JOIN (VALUES
    ('analitica_negocios', true),
    ('contratos', true),
    ('facturacion_electronica', true),
    ('fidelizacion', false),
    ('fulfillment_digital', true),
    ('inteligencia_mercado', true),
    ('mesas', true),
    ('registros', true),
    ('resenas_verificadas', true),
    ('suscripciones', true),
    ('ventas_credito', true)
  ) AS c(codigo, activo) ON true
 WHERE v.codigo IN ('retail', 'flota')
ON CONFLICT (vertical_codigo, capacidad_codigo) DO NOTHING;
`;

const PRELUDIO = `
CREATE SCHEMA IF NOT EXISTS auth;
DO $$ BEGIN
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon') THEN
    CREATE ROLE anon NOLOGIN;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
    CREATE ROLE authenticated NOLOGIN;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'core_engine_app') THEN
    CREATE ROLE core_engine_app NOLOGIN;
  END IF;
END $$;
CREATE OR REPLACE FUNCTION auth.jwt() RETURNS jsonb
  LANGUAGE sql STABLE
  AS $fn$ SELECT COALESCE(NULLIF(current_setting('request.jwt.claims', true), ''), '{}')::jsonb $fn$;
CREATE OR REPLACE FUNCTION auth.uid() RETURNS uuid
  LANGUAGE sql STABLE
  AS $fn$ SELECT NULLIF(auth.jwt() ->> 'sub', '')::uuid $fn$;
CREATE OR REPLACE FUNCTION auth.rol() RETURNS text
  LANGUAGE sql STABLE
  AS $fn$ SELECT COALESCE(auth.jwt() ->> 'rol', 'anon') $fn$;
`;

/** Deja la base con el esquema final (item/pricing/inventory, sin catalog). */
export async function asegurarEsquemaFinal(client) {
  const { rows: [{ listo }] } = await client.query(
    `SELECT to_regclass('item.items') IS NOT NULL
            AND to_regnamespace('catalog') IS NULL AS listo`,
  );
  if (!listo) {
    await client.query(PRELUDIO);
    for (const nombre of MIGRACIONES) {
      const sql = await readFile(
        new URL(`../../infra/db/init/${nombre}`, import.meta.url),
        'utf8',
      );
      await client.query(sql);
    }
    await client.query(CAPACIDADES_PACKS_RETAIL);
    for (const nombre of MIGRACIONES_PACKS_RETAIL) {
      const sql = await readFile(
        new URL(`../../infra/db/init/${nombre}`, import.meta.url),
        'utf8',
      );
      await client.query(sql);
    }
  }

  // Las migraciones incrementales de Supabase son idempotentes y deben dejar
  // también la BD de integración en el estado final soportado (ADR-0059).
  for (const nombre of MIGRACIONES_SUPABASE) {
    const sql = await readFile(
      new URL(`../../infra/db/supabase/migrations/${nombre}`, import.meta.url),
      'utf8',
    );
    await client.query(sql);
  }
}
