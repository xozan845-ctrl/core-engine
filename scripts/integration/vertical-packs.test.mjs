import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import test, { after, before } from 'node:test';
import pg from 'pg';

const connectionString = process.env.TEST_DATABASE_URL;
if (!connectionString) throw new Error('TEST_DATABASE_URL requerida para la BD efimera');
const databaseUrl = new URL(connectionString);
if (databaseUrl.pathname !== '/core_engine_test' || !['localhost', '127.0.0.1'].includes(databaseUrl.hostname)) {
  throw new Error('La suite solo acepta core_engine_test en localhost');
}

const MIGRACIONES = ['01_esquemas.sql', '01e_adr25_empresas.sql', '24_multi_vertical.sql', '29_vertical_packs.sql', '30_pack_backfill.sql'];
const MIGRACIONES_SUPABASE = [
  '20261221_04_alcance_verticales_retail_flota.sql',
  '20261221_05_retiro_scheduling_reserva.sql',
  '20261221_06_limpieza_catalogo_retirado.sql',
  '20261221_07_limpieza_scheduling_reserva.sql',
];
let client;

before(async () => {
  client = new pg.Client({ connectionString });
  await client.connect();
  await client.query('SELECT pg_advisory_lock(38194201)');
  try {
    const { rows: [{ existe }] } = await client.query('SELECT to_regnamespace(\'identity\') IS NOT NULL AS existe');
    // Las suites previas dejan el esquema final con la limpieza dura aplicada;
    // re-ejecutar las semillas 24/29 sobre filas ya borradas choca con las
    // guardas de allowlist. Solo se cargan si identity aún no existe.
    if (!existe) {
      for (const name of MIGRACIONES) {
        await client.query(
          await readFile(new URL(`../../infra/db/init/${name}`, import.meta.url), 'utf8'),
        );
      }
    }
    for (const name of MIGRACIONES_SUPABASE) {
      await client.query(
        await readFile(new URL(`../../infra/db/supabase/migrations/${name}`, import.meta.url), 'utf8'),
      );
    }
  } finally {
    await client.query('SELECT pg_advisory_unlock(38194201)');
  }
});

after(async () => {
  await client?.end();
});

test('los packs activos solo cubren verticales soportadas', async () => {
  const { rows } = await client.query(
    `SELECT codigo, version, vertical_codigo
       FROM identity.packs
      WHERE activo = true
      ORDER BY codigo`,
  );
  assert.deepEqual(rows, [
    { codigo: 'pack_flota', version: 1, vertical_codigo: 'flota' },
    { codigo: 'pack_retail', version: 1, vertical_codigo: 'retail' },
  ]);
  const { rows: retirados } = await client.query(
    `SELECT codigo FROM identity.packs
      WHERE codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental')`,
  );
  assert.deepEqual(retirados, []);
});

test('los packs soportados conservan sus capacidades nucleares', async () => {
  const { rows: retail } = await client.query(
    `SELECT 1 FROM identity.pack_capacidades
      WHERE pack_codigo = 'pack_retail' AND pack_version = 1
        AND capacidad_codigo = 'catalogo_items' AND activo = true`,
  );
  const { rows: flota } = await client.query(
    `SELECT 1 FROM identity.pack_capacidades
      WHERE pack_codigo = 'pack_flota' AND pack_version = 1
        AND capacidad_codigo = 'logistica_rutas' AND activo = true`,
  );
  assert.ok(retail.length === 1);
  assert.ok(flota.length === 1);
});

test('cada pack activo expone capacidades versionadas y no se asignan capacidades retiradas', async () => {
  const { rows } = await client.query(
    `SELECT p.codigo, COUNT(pc.capacidad_codigo)::int AS capacidades,
            COUNT(pc.capacidad_codigo) FILTER (WHERE pc.activo)::int AS activas
       FROM identity.packs p
       LEFT JOIN identity.pack_capacidades pc
         ON pc.pack_codigo = p.codigo AND pc.pack_version = p.version
      WHERE p.activo = true
      GROUP BY p.codigo
      ORDER BY p.codigo`,
  );
  assert.ok(rows.every((row) => row.capacidades > 0 && row.activas > 0));
  const { rows: retiradas } = await client.query(
    `SELECT capacidad_codigo
       FROM identity.pack_capacidades
      WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')`,
  );
  assert.deepEqual(retiradas, []);
  const { rows: [lotes] } = await client.query(
    `SELECT activo FROM identity.vertical_capacidades
      WHERE vertical_codigo = 'retail' AND capacidad_codigo = 'inventario_lotes'`,
  );
  assert.equal(lotes?.activo, false);
});
