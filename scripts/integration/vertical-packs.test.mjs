import assert from 'node:assert/strict';
import test, { after, before } from 'node:test';
import pg from 'pg';
import { asegurarEsquemaFinal } from './esquema.mjs';

const connectionString = process.env.TEST_DATABASE_URL;
if (!connectionString) throw new Error('TEST_DATABASE_URL requerida para la BD efimera');
const databaseUrl = new URL(connectionString);
if (databaseUrl.pathname !== '/core_engine_test' || !['localhost', '127.0.0.1'].includes(databaseUrl.hostname)) {
  throw new Error('La suite solo acepta core_engine_test en localhost');
}

let client;

before(async () => {
  client = new pg.Client({ connectionString });
  await client.connect();
  await client.query('SELECT pg_advisory_lock(38194201)');
  try {
    await asegurarEsquemaFinal(client);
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
    { codigo: 'pack_retail_ecommerce', version: 1, vertical_codigo: 'retail' },
    { codigo: 'pack_retail_restaurante', version: 1, vertical_codigo: 'retail' },
  ]);
  const { rows: retirados } = await client.query(
    `SELECT codigo FROM identity.packs
      WHERE codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental')`,
  );
  assert.deepEqual(retirados, []);
});

test('los packs retail especializados exponen su matriz de capacidades', async () => {
  const activas = async (pack) => {
    const { rows } = await client.query(
      `SELECT capacidad_codigo
         FROM identity.pack_capacidades
        WHERE pack_codigo = $1 AND pack_version = 1 AND activo = true
        ORDER BY capacidad_codigo`,
      [pack],
    );
    return rows.map((row) => row.capacidad_codigo);
  };

  assert.deepEqual(await activas('pack_retail_ecommerce'), [
    'analitica_negocios',
    'catalogo_items',
    'codigo_barras',
    'facturacion',
    'facturacion_electronica',
    'fulfillment_delivery',
    'fulfillment_digital',
    'fulfillment_pickup',
    'inventario_stock',
    'liquidaciones',
    'resenas_verificadas',
  ]);
  assert.deepEqual(await activas('pack_retail_restaurante'), [
    'analitica_negocios',
    'catalogo_items',
    'codigo_barras',
    'facturacion',
    'facturacion_electronica',
    'fulfillment_delivery',
    'fulfillment_pickup',
    'inventario_stock',
    'liquidaciones',
    'mesas',
    'resenas_verificadas',
  ]);

  const { rows: [restauranteDigital] } = await client.query(
    `SELECT activo
       FROM identity.pack_capacidades
      WHERE pack_codigo = 'pack_retail_restaurante'
        AND pack_version = 1
        AND capacidad_codigo = 'fulfillment_digital'`,
  );
  assert.equal(restauranteDigital?.activo, false);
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
