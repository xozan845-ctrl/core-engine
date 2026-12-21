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

let client;

async function migracion(nombre) {
  return readFile(
    new URL(`../../infra/db/supabase/migrations/${nombre}`, import.meta.url),
    'utf8',
  );
}

before(async () => {
  client = new pg.Client({ connectionString });
  await client.connect();
  await client.query('SELECT pg_advisory_lock(38194201)');
  try {
    await client.query('DROP SCHEMA IF EXISTS orders CASCADE');
    await client.query('CREATE SCHEMA orders');
    const tipos = await readFile(
      new URL('../../infra/db/init/80_tipos_orden.sql', import.meta.url),
      'utf8',
    );
    await client.query(tipos);
    await client.query(await migracion('20261221_05_retiro_scheduling_reserva.sql'));
    await client.query(await migracion('20261221_07_limpieza_scheduling_reserva.sql'));
  } finally {
    await client.query('SELECT pg_advisory_unlock(38194201)');
  }
});

after(async () => {
  await client?.end();
});

test('ADR-0060/0061: reserva se elimina del catálogo y los demás tipos siguen activos', async () => {
  const { rows } = await client.query(
    `SELECT codigo, activo
       FROM orders.tipos_orden
      ORDER BY codigo`,
  );
  assert.deepEqual(rows, [
    { codigo: 'compra', activo: true },
    { codigo: 'cotizacion', activo: true },
    { codigo: 'orden_servicio', activo: true },
  ]);
});

test('ADR-0061: se eliminan las transiciones históricas de reserva y el esquema scheduling', async () => {
  const { rows: [{ total }] } = await client.query(
    `SELECT COUNT(*)::int AS total
       FROM orders.transiciones_orden
      WHERE tipo_codigo = 'reserva'`,
  );
  assert.equal(total, 0);
  const { rows: [{ existe }] } = await client.query(
    `SELECT to_regnamespace('scheduling') IS NOT NULL AS existe`,
  );
  assert.equal(existe, false);
});

test('ADR-0061: la guarda rechaza cualquier alta de reserva y la migración es idempotente', async () => {
  await client.query('BEGIN');
  try {
    await assert.rejects(
      client.query(
        `INSERT INTO orders.tipos_orden (codigo, nombre, activo, config)
         VALUES ('reserva', 'Reserva', false, '{}'::jsonb)`,
      ),
      /TIPO_ORDEN_NO_SOPORTADO/,
    );
  } finally {
    await client.query('ROLLBACK');
  }

  const limpieza = await migracion('20261221_07_limpieza_scheduling_reserva.sql');
  await client.query(limpieza);
  const { rows: [{ total }] } = await client.query(
    `SELECT COUNT(*)::int AS total FROM orders.tipos_orden WHERE codigo = 'reserva'`,
  );
  assert.equal(total, 0);
});

test('ADR-0060: fulfillment onsite se conserva activo', async () => {
  const fulfillments = await readFile(
    new URL('../../infra/db/init/81_fulfillments.sql', import.meta.url),
    'utf8',
  );
  await client.query(fulfillments);
  const { rows: [onsite] } = await client.query(
    `SELECT activo FROM orders.fulfillments WHERE codigo = 'onsite'`,
  );
  assert.equal(onsite.activo, true);
});
