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

async function rechazarEnTransaccion(sql, patron) {
  await client.query('BEGIN');
  try {
    await assert.rejects(client.query(sql), patron);
  } finally {
    await client.query('ROLLBACK');
  }
}

test('ADR-0059: solo retail y flota permanecen activas', async () => {
  const { rows } = await client.query(
    `SELECT codigo FROM identity.verticales WHERE activo = true ORDER BY codigo`,
  );
  assert.deepEqual(
    rows.map((row) => row.codigo),
    ['flota', 'retail'],
  );
});

test('ADR-0059: los packs activos solo pertenecen a verticales soportadas', async () => {
  const { rows: activos } = await client.query(
    `SELECT codigo, vertical_codigo
       FROM identity.packs
      WHERE activo = true
      ORDER BY codigo`,
  );
  assert.ok(activos.length > 0);
  assert.ok(activos.every((pack) => ['retail', 'flota'].includes(pack.vertical_codigo)));
  const { rows: retirados } = await client.query(
    `SELECT codigo
       FROM identity.packs
      WHERE codigo IN ('pack_farmacia', 'pack_belleza', 'pack_dental')
        AND activo = true`,
  );
  assert.deepEqual(retirados, []);
});

test('ADR-0059: las guardas de BD rechazan crear o reactivar verticales y packs fuera de alcance', async () => {
  await rechazarEnTransaccion(
    `INSERT INTO identity.verticales (codigo, nombre, modelo_operacion)
     VALUES ('veterinaria', 'Veterinaria', 'comercio')`,
    /VERTICAL_NO_SOPORTADA/,
  );
  await rechazarEnTransaccion(
    `UPDATE identity.verticales SET activo = true WHERE codigo = 'farmacia'`,
    /VERTICAL_NO_SOPORTADA/,
  );
  await rechazarEnTransaccion(
    `INSERT INTO identity.packs (codigo, version, vertical_codigo, nombre)
     VALUES ('pack_veterinaria', 1, 'veterinaria', 'Veterinaria')`,
    /VERTICAL_NO_SOPORTADA/,
  );
  await rechazarEnTransaccion(
    `UPDATE identity.packs SET activo = true WHERE codigo = 'pack_farmacia' AND version = 1`,
    /VERTICAL_NO_SOPORTADA/,
  );

  await client.query('BEGIN');
  try {
    const { rows } = await client.query(
      `INSERT INTO identity.packs (codigo, version, vertical_codigo, nombre)
       VALUES ('pack_retail_prueba', 1, 'retail', 'Prueba')
       RETURNING codigo`,
    );
    assert.equal(rows[0].codigo, 'pack_retail_prueba');
  } finally {
    await client.query('ROLLBACK');
  }
});

test('ADR-0059: las capacidades clínicas/de agenda quedan retiradas y sin asignaciones activas', async () => {
  const retiradas = `('historia_clinica', 'recetas', 'agenda_recursos')`;
  const { rows: capacidadesActivas } = await client.query(
    `SELECT codigo FROM identity.capacidades
      WHERE codigo IN ${retiradas} AND activo = true`,
  );
  assert.deepEqual(capacidadesActivas, []);

  const { rows: verticales } = await client.query(
    `SELECT capacidad_codigo FROM identity.vertical_capacidades
      WHERE capacidad_codigo IN ${retiradas}`,
  );
  assert.deepEqual(verticales, []);

  const { rows: packs } = await client.query(
    `SELECT capacidad_codigo FROM identity.pack_capacidades
      WHERE capacidad_codigo IN ${retiradas}`,
  );
  assert.deepEqual(packs, []);

  const { rows: empresas } = await client.query(
    `SELECT empresa_id FROM identity.empresa_capacidades
      WHERE capacidad_codigo IN ${retiradas} AND activo = true`,
  );
  assert.deepEqual(empresas, []);

  const { rows: [lotes] } = await client.query(
    `SELECT activo FROM identity.vertical_capacidades
      WHERE vertical_codigo = 'retail' AND capacidad_codigo = 'inventario_lotes'`,
  );
  assert.equal(lotes?.activo, false);
});

test('ADR-0059: no quedan migraciones de tenants en requiere_revision tras una BD limpia', async () => {
  const { rows: [{ pendientes }] } = await client.query(
    `SELECT COUNT(*)::int AS pendientes
       FROM identity.pack_migraciones
      WHERE estado = 'requiere_revision'`,
  );
  assert.equal(pendientes, 0);
});
