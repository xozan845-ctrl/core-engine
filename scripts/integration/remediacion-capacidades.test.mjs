import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import test, { after, before } from 'node:test';
import pg from 'pg';
import { asegurarEsquemaFinal } from './esquema.mjs';

const connectionString = process.env.TEST_DATABASE_URL;
if (!connectionString) throw new Error('TEST_DATABASE_URL requerida para la BD efimera');
const databaseUrl = new URL(connectionString);
if (databaseUrl.pathname !== '/core_engine_test' || !['localhost', '127.0.0.1'].includes(databaseUrl.hostname)) {
  throw new Error('La suite solo acepta core_engine_test en localhost');
}

const MIGRACION = '20261222_01_remediacion_capacidades_tenants.sql';
const RETIRADAS = ['historia_clinica', 'recetas', 'agenda_recursos'];

const ids = {
  usuario: randomUUID(),
  empresaFarmacia: randomUUID(),
  empresaBelleza: randomUUID(),
  negocioFarmacia: randomUUID(),
  negocioFallback: randomUUID(),
  negocioBelleza: randomUUID(),
};

let client;

const leerMigracion = async () =>
  readFile(new URL(`../../infra/db/supabase/migrations/${MIGRACION}`, import.meta.url), 'utf8');

async function limpiar() {
  const empresas = [ids.empresaFarmacia, ids.empresaBelleza];
  await client.query('DELETE FROM identity.empresa_capacidades WHERE empresa_id = ANY($1::uuid[])', [
    empresas,
  ]);
  await client.query('DELETE FROM identity.empresas WHERE id = ANY($1::uuid[])', [empresas]);
  await client.query('DELETE FROM identity.usuarios WHERE id = $1::uuid', [ids.usuario]);
}

async function insertarCapacidadesEmpresa(empresaId, codigos) {
  for (const codigo of codigos) {
    await client.query(
      `INSERT INTO identity.empresa_capacidades (empresa_id, capacidad_codigo, config, activo)
       VALUES ($1::uuid, $2, '{}'::jsonb, true)`,
      [empresaId, codigo],
    );
  }
}

async function insertarCapacidadesNegocio(negocioId, codigos) {
  for (const codigo of codigos) {
    await client.query(
      `INSERT INTO identity.negocio_capacidades (negocio_id, capacidad_codigo, config, activo)
       VALUES ($1::uuid, $2, '{}'::jsonb, true)`,
      [negocioId, codigo],
    );
  }
}

async function sembrar() {
  await client.query('BEGIN');
  try {
    await client.query(
      `INSERT INTO identity.usuarios (id, nombre, correo, contrasena_hash, rol)
       VALUES ($1::uuid, 'Remediacion Test', $2, 'x', 'empresario')`,
      [ids.usuario, `remediacion-${ids.usuario}@example.test`],
    );
    await client.query(
      `INSERT INTO identity.empresas
         (id, nombre, creado_por, slug, estado, vertical_id, pack_codigo, pack_version, region_tributaria)
       VALUES
         ($1::uuid, 'Farmacia Migrada', $2::uuid, $3, 'activa', 'retail', 'pack_retail_ecommerce', 1, 'NI'),
         ($4::uuid, 'Belleza Archivada', $2::uuid, $5, 'inactiva', 'retail', 'pack_retail_ecommerce', 1, 'NI')`,
      [
        ids.empresaFarmacia,
        ids.usuario,
        `farm-${ids.empresaFarmacia.slice(0, 8)}`,
        ids.empresaBelleza,
        `bel-${ids.empresaBelleza.slice(0, 8)}`,
      ],
    );
    await client.query(
      `INSERT INTO identity.negocios
         (id, empresa_id, codigo, nombre, vertical_id, pack_codigo, pack_version,
          estado, es_predeterminado, creado_por)
       VALUES
         ($1::uuid, $2::uuid, 'principal', 'Farmacia Principal', 'retail', 'pack_retail_ecommerce', 1,
          'activo', true, $5::uuid),
         ($3::uuid, $2::uuid, 'sucursal', 'Farmacia Sucursal', 'retail', 'pack_retail_ecommerce', 1,
          'activo', false, $5::uuid),
         ($4::uuid, $6::uuid, 'principal', 'Belleza Principal', 'retail', 'pack_retail_ecommerce', 1,
          'inactivo', true, $5::uuid)`,
      [
        ids.negocioFarmacia,
        ids.empresaFarmacia,
        ids.negocioFallback,
        ids.negocioBelleza,
        ids.usuario,
        ids.empresaBelleza,
      ],
    );
    await client.query(
      `INSERT INTO identity.pack_migraciones
         (empresa_id, vertical_origen, pack_codigo, pack_version, capacidades_antes,
          capacidades_despues, estado, detalles)
       VALUES
         ($1::uuid, 'farmacia', 'pack_farmacia', 1, 6, 6, 'aplicado',
          '{"motivo":"vertical_no_soportada","vertical":"farmacia","limpieza_dura":true}'::jsonb),
         ($2::uuid, 'belleza', 'pack_belleza', 1, 2, 2, 'aplicado',
          '{"motivo":"vertical_no_soportada","vertical":"belleza","limpieza_dura":true}'::jsonb)`,
      [ids.empresaFarmacia, ids.empresaBelleza],
    );
    await insertarCapacidadesEmpresa(ids.empresaFarmacia, [
      'catalogo_items',
      'inventario_stock',
      'inventario_lotes',
      'codigo_barras',
      'facturacion',
      'liquidaciones',
      'fidelizacion',
      'inteligencia_mercado',
      ...RETIRADAS,
    ]);
    await insertarCapacidadesEmpresa(ids.empresaBelleza, RETIRADAS);
    await insertarCapacidadesNegocio(ids.negocioFarmacia, [
      'catalogo_items',
      'inventario_stock',
      'inventario_lotes',
      'codigo_barras',
      'facturacion',
      'liquidaciones',
      'fidelizacion',
      'inteligencia_mercado',
      ...RETIRADAS,
    ]);
    await insertarCapacidadesNegocio(ids.negocioBelleza, RETIRADAS);
    await client.query(
      `INSERT INTO identity.negocio_addons
         (negocio_id, capacidad_codigo, activo, origen, referencia)
       VALUES
         ($1::uuid, 'fidelizacion', true, 'manual', 'previo'),
         ($2::uuid, 'recetas', true, 'manual', 'previo'),
         ($3::uuid, 'agenda_recursos', true, 'manual', 'previo')`,
      [ids.negocioFarmacia, ids.negocioFarmacia, ids.negocioBelleza],
    );
    await client.query('COMMIT');
  } catch (error) {
    await client.query('ROLLBACK');
    throw error;
  }
}

before(async () => {
  client = new pg.Client({ connectionString });
  await client.connect();
  await client.query('SELECT pg_advisory_lock(38194201)');
  try {
    await asegurarEsquemaFinal(client);
    await limpiar();
    await sembrar();
    await client.query(await leerMigracion());
  } finally {
    await client.query('SELECT pg_advisory_unlock(38194201)');
  }
});

after(async () => {
  if (client) {
    try {
      await limpiar();
    } finally {
      await client.end();
    }
  }
});

async function capacidadesActivas(negocioId) {
  const { rows } = await client.query(
    `SELECT capacidad_codigo
       FROM identity.negocio_capacidades
      WHERE negocio_id = $1::uuid AND activo = true
      ORDER BY capacidad_codigo`,
    [negocioId],
  );
  return rows.map((row) => row.capacidad_codigo);
}

async function snapshot() {
  const negocios = [ids.negocioFarmacia, ids.negocioFallback, ids.negocioBelleza];
  const empresas = [ids.empresaFarmacia, ids.empresaBelleza];
  const negocioCapacidades = await client.query(
    `SELECT negocio_id, capacidad_codigo, config, activo
       FROM identity.negocio_capacidades
      WHERE negocio_id = ANY($1::uuid[])
      ORDER BY negocio_id, capacidad_codigo`,
    [negocios],
  );
  const negocioAddons = await client.query(
    `SELECT negocio_id, capacidad_codigo, activo, origen, referencia, fin_en
       FROM identity.negocio_addons
      WHERE negocio_id = ANY($1::uuid[])
      ORDER BY negocio_id, capacidad_codigo`,
    [negocios],
  );
  const empresaCapacidades = await client.query(
    `SELECT empresa_id, capacidad_codigo, config, activo
       FROM identity.empresa_capacidades
      WHERE empresa_id = ANY($1::uuid[])
      ORDER BY empresa_id, capacidad_codigo`,
    [empresas],
  );
  const migraciones = await client.query(
    `SELECT empresa_id, estado, detalles
       FROM identity.pack_migraciones
      WHERE empresa_id = ANY($1::uuid[])
      ORDER BY empresa_id`,
    [empresas],
  );
  return {
    negocioCapacidades: negocioCapacidades.rows,
    negocioAddons: negocioAddons.rows,
    empresaCapacidades: empresaCapacidades.rows,
    migraciones: migraciones.rows,
  };
}

test('ADR-0059/0061: no quedan capacidades retiradas activas en ningún nivel', async () => {
  const { rows: [{ pendientes }] } = await client.query(
    `SELECT (
       (SELECT COUNT(*)::int FROM identity.empresa_capacidades
         WHERE capacidad_codigo = ANY($1::text[]) AND activo)
       + (SELECT COUNT(*)::int FROM identity.negocio_capacidades
           WHERE capacidad_codigo = ANY($1::text[]) AND activo)
       + (SELECT COUNT(*)::int FROM identity.negocio_addons
           WHERE capacidad_codigo = ANY($1::text[]) AND activo)
     ) AS pendientes`,
    [RETIRADAS],
  );
  assert.equal(pendientes, 0);
});

test('ADR-0059/0061: el negocio farmacia->retail se reconstruye desde su pack', async () => {
  const { rows: packActivas } = await client.query(
    `SELECT capacidad_codigo
       FROM identity.pack_capacidades
      WHERE pack_codigo = 'pack_retail_ecommerce'
        AND pack_version = 1
        AND activo = true
      ORDER BY capacidad_codigo`,
  );
  const esperadas = [
    ...new Set([
      ...packActivas.map((row) => row.capacidad_codigo),
      'inventario_lotes',
      'fidelizacion',
      'inteligencia_mercado',
    ]),
  ].sort();
  assert.deepEqual(await capacidadesActivas(ids.negocioFarmacia), esperadas);

  const { rows: addons } = await client.query(
    `SELECT capacidad_codigo, activo, origen, referencia
       FROM identity.negocio_addons
      WHERE negocio_id = $1::uuid
      ORDER BY capacidad_codigo`,
    [ids.negocioFarmacia],
  );
  const porCodigo = new Map(addons.map((fila) => [fila.capacidad_codigo, fila]));
  assert.deepEqual(porCodigo.get('inventario_lotes'), {
    capacidad_codigo: 'inventario_lotes',
    activo: true,
    origen: 'legacy',
    referencia: 'migracion_farmacia_retail',
  });
  assert.deepEqual(porCodigo.get('inteligencia_mercado'), {
    capacidad_codigo: 'inteligencia_mercado',
    activo: true,
    origen: 'legacy',
    referencia: 'migracion_farmacia_retail',
  });
  assert.equal(porCodigo.get('fidelizacion')?.activo, true);
  assert.equal(porCodigo.get('fidelizacion')?.origen, 'manual');
  assert.equal(porCodigo.get('fidelizacion')?.referencia, 'previo');
  assert.equal(porCodigo.get('recetas')?.activo, false);
});

test('ADR-0059/0061: el negocio legacy sin filas propias se reconstruye y conserva lotes', async () => {
  const { rows: packActivas } = await client.query(
    `SELECT capacidad_codigo
       FROM identity.pack_capacidades
      WHERE pack_codigo = 'pack_retail_ecommerce'
        AND pack_version = 1
        AND activo = true
      ORDER BY capacidad_codigo`,
  );
  const esperadas = [
    ...new Set([...packActivas.map((row) => row.capacidad_codigo), 'inventario_lotes']),
  ].sort();
  assert.deepEqual(await capacidadesActivas(ids.negocioFallback), esperadas);

  const { rows: [lotes] } = await client.query(
    `SELECT activo, origen, referencia
       FROM identity.negocio_addons
      WHERE negocio_id = $1::uuid AND capacidad_codigo = 'inventario_lotes'`,
    [ids.negocioFallback],
  );
  assert.deepEqual(lotes, {
    activo: true,
    origen: 'legacy',
    referencia: 'migracion_farmacia_retail',
  });
});

test('ADR-0059/0061: empresa_capacidades es la unión de las capacidades de sus negocios', async () => {
  const { rows: empresa } = await client.query(
    `SELECT capacidad_codigo, activo
       FROM identity.empresa_capacidades
      WHERE empresa_id = $1::uuid
      ORDER BY capacidad_codigo`,
    [ids.empresaFarmacia],
  );
  const { rows: union } = await client.query(
    `SELECT nc.capacidad_codigo, bool_or(nc.activo) AS activo
       FROM identity.negocio_capacidades nc
       JOIN identity.negocios n ON n.id = nc.negocio_id
      WHERE n.empresa_id = $1::uuid
      GROUP BY nc.capacidad_codigo
      ORDER BY nc.capacidad_codigo`,
    [ids.empresaFarmacia],
  );
  assert.deepEqual(empresa, union);
  assert.ok(empresa.some((fila) => fila.capacidad_codigo === 'inventario_lotes' && fila.activo));
});

test('ADR-0059/0061: la migración deja marca de remediación y es idempotente', async () => {
  const { rows: [migracion] } = await client.query(
    `SELECT estado, detalles
       FROM identity.pack_migraciones
      WHERE empresa_id = $1::uuid`,
    [ids.empresaFarmacia],
  );
  assert.equal(migracion.estado, 'aplicado');
  assert.equal(migracion.detalles.limpieza_dura, true);
  assert.equal(migracion.detalles.capacidades_remediadas, true);

  const antes = await snapshot();
  await client.query(await leerMigracion());
  const despues = await snapshot();
  assert.deepEqual(despues, antes);
});
