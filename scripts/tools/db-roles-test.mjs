#!/usr/bin/env node
/**
 * Verificación de los roles PostgreSQL por servicio (R-DB-2, R-CD-7).
 *
 * Uso:
 *   DATABASE_URL_ORDERS=... DATABASE_URL_IDENTITY=... \
 *     node scripts/tools/db-roles-test.mjs
 *
 * Comprueba que cada microservicio entra con su rol NOSUPERUSER/NOBYPASSRLS,
 * conserva membresía en `authenticated` (RLS activo), tiene DML solo en su
 * esquema y únicamente los permisos cruzados mínimos documentados en la
 * migración `20261228_01_roles_por_servicio.sql`.
 */
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import pg from 'pg';
import { SERVICE_DESTINOS } from '../config/env-allowlist.mjs';

const ROLES = [
  {
    dest: 'ANALYTICS',
    role: 'core_engine_analytics',
    schema: 'analytics',
    ownTable: 'analytics.reportes_programados',
    deniedTable: 'identity.usuarios',
    crossSelect: ['identity.empresas', 'identity.negocios'],
  },
  {
    dest: 'COMMISSIONS',
    role: 'core_engine_commissions',
    schema: 'commissions',
    ownTable: 'commissions.comisiones',
    deniedTable: 'identity.usuarios',
    crossSelect: ['identity.negocios', 'orders.orden_vista'],
  },
  {
    dest: 'FIELD',
    role: 'core_engine_field',
    schema: 'field',
    ownTable: 'field.cumplimiento',
    deniedTable: 'identity.usuarios',
    crossSelect: [],
  },
  {
    dest: 'FINANCE',
    role: 'core_engine_finance',
    schema: 'finance',
    ownTable: 'finance.comprobantes',
    deniedTable: 'identity.usuarios',
    crossSelect: [
      'identity.empresas',
      'identity.negocios',
      'identity.partes',
      'orders.orden_vista',
      'stores.tiendas',
    ],
  },
  {
    dest: 'IDENTITY',
    role: 'core_engine_identity',
    schema: 'identity',
    ownTable: 'identity.empresas',
    deniedTable: 'finance.comprobantes',
    crossSelect: ['finance.configuracion_fiscal', 'finance.jurisdicciones', 'stores.tiendas'],
    crossWrite: ['finance.configuracion_fiscal:UPDATE', 'inventory.ubicaciones:INSERT'],
  },
  {
    dest: 'INTELLIGENCE',
    role: 'core_engine_intelligence',
    schema: 'intelligence',
    ownTable: 'intelligence.hechos_venta',
    deniedTable: 'identity.usuarios',
    crossSelect: [],
  },
  {
    dest: 'INVENTORY',
    role: 'core_engine_inventory',
    schema: 'inventory',
    ownTable: 'inventory.movimientos_inventario',
    deniedTable: 'identity.usuarios',
    crossSelect: [
      'identity.negocios',
      'item.item_componentes',
      'item.item_series',
      'item.items',
      'orders.orden_vista',
    ],
    crossWrite: ['item.item_series:UPDATE'],
  },
  {
    dest: 'ITEM',
    role: 'core_engine_item',
    schema: 'item',
    ownTable: 'item.items',
    deniedTable: 'identity.usuarios',
    crossSelect: ['identity.negocios', 'inventory.ubicaciones'],
  },
  {
    dest: 'LOGISTICS',
    role: 'core_engine_logistics',
    schema: 'logistics',
    ownTable: 'logistics.envios',
    deniedTable: 'identity.usuarios',
    crossSelect: [],
  },
  {
    dest: 'NOTIFICATIONS',
    role: 'core_engine_notifications',
    schema: 'notifications',
    ownTable: 'notifications.plantillas',
    deniedTable: 'identity.usuarios',
    crossSelect: [],
  },
  {
    dest: 'ORDERS',
    role: 'core_engine_orders',
    schema: 'orders',
    ownTable: 'orders.pagos',
    deniedTable: 'identity.usuarios',
    crossSelect: ['identity.negocios', 'identity.partes', 'stores.tiendas'],
  },
  {
    dest: 'PRICING',
    role: 'core_engine_pricing',
    schema: 'pricing',
    ownTable: 'pricing.cupones',
    deniedTable: 'identity.usuarios',
    crossSelect: ['item.items'],
    crossWrite: ['item.items:UPDATE'],
  },
  {
    dest: 'STORAGE',
    role: 'core_engine_storage',
    schema: 'storage',
    ownTable: 'storage.objetos',
    deniedTable: 'identity.usuarios',
    crossSelect: [],
  },
  {
    dest: 'STORES',
    role: 'core_engine_stores',
    schema: 'stores',
    ownTable: 'stores.tiendas',
    deniedTable: 'identity.usuarios',
    crossSelect: ['identity.asignaciones_personal', 'identity.negocios'],
  },
];

const SCHEMAS = ROLES.map((rol) => rol.schema);

async function conectar(url, role) {
  const client = new pg.Client({ connectionString: url });
  await client.connect();
  const actual = await client.query('SELECT current_user');
  assert.equal(actual.rows[0].current_user, role);
  return client;
}

async function permisoTabla(client, tabla, privilegio) {
  const { rows } = await client.query(
    'SELECT has_table_privilege(current_user, to_regclass($1), $2) AS permite',
    [tabla, privilegio],
  );
  return rows[0].permite;
}

async function permisoTablaOid(client, oid, privilegio) {
  const { rows } = await client.query(
    'SELECT has_table_privilege(current_user, $1::oid, $2) AS permite',
    [oid, privilegio],
  );
  return rows[0].permite;
}

async function permisoFuncion(client, firma) {
  const { rows } = await client.query(
    `SELECT has_function_privilege(current_user, p.oid, 'EXECUTE') AS permite
       FROM pg_proc p
      WHERE replace(p.oid::regprocedure::text, ' ', '') = replace($1, ' ', '')`,
    [firma],
  );
  assert.equal(rows.length, 1, `No se encontró la función ${firma}`);
  return rows[0].permite;
}

async function probarRol(url, rol) {
  const client = await conectar(url, rol.role);
  try {
    const { rows: [atributos] } = await client.query(
      `SELECT rolsuper, rolbypassrls, rolcanlogin
         FROM pg_roles
        WHERE rolname = current_user`,
    );
    assert.equal(atributos.rolsuper, false, `${rol.role} no debe ser superusuario`);
    assert.equal(atributos.rolbypassrls, false, `${rol.role} no debe tener BYPASSRLS`);
    assert.equal(atributos.rolcanlogin, true, `${rol.role} debe poder iniciar sesión`);

    const membresia = await client.query(
      "SELECT pg_has_role(current_user, 'authenticated', 'MEMBER') AS miembro",
    );
    assert.equal(membresia.rows[0].miembro, true, `${rol.role} debe ser miembro de authenticated`);

    const schema = await client.query(
      'SELECT has_schema_privilege(current_user, $1, $2) AS permite',
      [rol.schema, 'USAGE'],
    );
    assert.equal(schema.rows[0].permite, true, `${rol.role} debe usar su esquema`);
    const crear = await client.query(
      'SELECT has_schema_privilege(current_user, $1, $2) AS permite',
      [rol.schema, 'CREATE'],
    );
    assert.equal(crear.rows[0].permite, false, `${rol.role} no debe crear objetos en su esquema`);

    for (const privilegio of ['SELECT', 'INSERT', 'UPDATE', 'DELETE']) {
      assert.equal(
        await permisoTabla(client, rol.ownTable, privilegio),
        true,
        `${rol.role} debe tener ${privilegio} en su propia tabla ${rol.ownTable}`,
      );
    }
    const appendOnly = {
      core_engine_orders: ['orders.eventos'],
      core_engine_finance: ['finance.asientos', 'finance.asiento_detalles'],
    }[rol.role] ?? [];
    for (const tabla of appendOnly) {
      for (const privilegio of ['UPDATE', 'DELETE']) {
        assert.equal(
          await permisoTabla(client, tabla, privilegio),
          false,
          `${rol.role} no debe tener ${privilegio} en tabla append-only ${tabla}`,
        );
      }
    }

    await assert.rejects(
      () => client.query(`SELECT 1 FROM ${rol.deniedTable} LIMIT 1`),
      (error) => error.code === '42501',
      `${rol.role} no debe poder leer ${rol.deniedTable}`,
    );

    await assert.rejects(
      () => client.query('SELECT 1 FROM public.schema_migrations LIMIT 1'),
      (error) => error.code === '42501',
      `${rol.role} no debe leer public.schema_migrations`,
    );

    // Permisos cruzados exactos: solo las lecturas/escrituras autorizadas.
    const relaciones = await client.query(
      `SELECT c.oid, n.nspname || '.' || c.relname AS tabla
         FROM pg_class c
         JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = ANY($1::text[])
          AND n.nspname <> $2
          AND c.relkind IN ('r', 'p', 'v', 'm', 'f')
        ORDER BY 2`,
      [SCHEMAS, rol.schema],
    );
    const esperadas = new Set(rol.crossSelect);
    const escriturasEsperadas = new Set(rol.crossWrite ?? []);
    for (const { oid, tabla } of relaciones.rows) {
      const lee = await permisoTablaOid(client, oid, 'SELECT');
      assert.equal(
        lee,
        esperadas.has(tabla),
        `${rol.role}: SELECT cruzado inesperado o faltante en ${tabla}`,
      );
      for (const privilegio of ['INSERT', 'UPDATE', 'DELETE']) {
        const permite = await permisoTablaOid(client, oid, privilegio);
        assert.equal(
          permite,
          escriturasEsperadas.has(`${tabla}:${privilegio}`),
          `${rol.role}: ${privilegio} cruzado inesperado o faltante en ${tabla}`,
        );
      }
    }
    for (const tabla of rol.crossSelect) {
      await client.query(`SELECT 1 FROM ${tabla} LIMIT 1`);
    }
    if (rol.role === 'core_engine_inventory') {
      const columna = await client.query(
        `SELECT has_column_privilege(current_user, 'item.items', 'actualizado_en', 'UPDATE') AS permite`,
      );
      assert.equal(
        columna.rows[0].permite,
        true,
        'core_engine_inventory necesita UPDATE(actualizado_en) para SELECT FOR UPDATE sobre item.items',
      );
      assert.equal(
        await permisoTabla(client, 'item.items', 'UPDATE'),
        false,
        'core_engine_inventory no debe tener UPDATE de tabla completa sobre item.items',
      );
    }
  } finally {
    await client.end();
  }
}

async function probarFunciones(role, firma, esperado) {
  const client = await conectar(process.env[`DATABASE_URL_${role.dest}`], role.role);
  try {
    assert.equal(
      await permisoFuncion(client, firma),
      esperado,
      `${role.role}: EXECUTE sobre ${firma} debe ser ${esperado}`,
    );
  } finally {
    await client.end();
  }
}

async function probarRlsConRolIdentity(url) {
  const client = await conectar(url, 'core_engine_identity');
  const tenantA = randomUUID();
  const tenantB = randomUUID();
  const userA = randomUUID();
  const userB = randomUUID();
  await client.query('BEGIN');
  try {
    await client.query("SELECT set_config('request.jwt.claims', $1, true)", [
      JSON.stringify({ rol: 'super_admin' }),
    ]);
    await client.query(
      `INSERT INTO identity.usuarios (id, nombre, correo, contrasena_hash, rol, tenant_id)
       VALUES ($1, 'A', $2, 'x', 'empresario', $3),
              ($4, 'B', $5, 'x', 'empresario', $6)`,
      [
        userA,
        `roles-a-${userA}@example.test`,
        tenantA,
        userB,
        `roles-b-${userB}@example.test`,
        tenantB,
      ],
    );
    await client.query("SELECT set_config('request.jwt.claims', $1, true)", [
      JSON.stringify({ sub: userA, rol: 'empresario', tenant_id: tenantA }),
    ]);
    const filas = await client.query(
      'SELECT id FROM identity.usuarios WHERE id = ANY($1::uuid[])',
      [[userA, userB]],
    );
    assert.deepEqual(
      filas.rows.map((fila) => fila.id),
      [userA],
      'core_engine_identity debe seguir sujeto a RLS por tenant',
    );
  } finally {
    await client.query('ROLLBACK').catch(() => {});
    await client.end();
  }
}

async function main() {
  for (const rol of ROLES) {
    const variable = `DATABASE_URL_${rol.dest}`;
    if (!process.env[variable]) {
      throw new Error(`Falta ${variable} para probar el rol ${rol.role}`);
    }
  }
  assert.deepEqual(
    ROLES.map((rol) => rol.dest),
    SERVICE_DESTINOS.slice().sort(),
    'La matriz de roles debe cubrir todos los destinos de env-allowlist',
  );

  for (const rol of ROLES) {
    await probarRol(process.env[`DATABASE_URL_${rol.dest}`], rol);
  }

  const porRol = Object.fromEntries(ROLES.map((rol) => [rol.role, rol]));
  const funciones = [
    [porRol.core_engine_analytics, 'item.marcar_series_vendidas(uuid, uuid[], integer)', false],
    [porRol.core_engine_identity, 'inventory.crear_ubicacion_predeterminada(uuid, uuid)', true],
    [porRol.core_engine_identity, 'finance.actualizar_region_fiscal(uuid, text)', true],
    [porRol.core_engine_inventory, 'item.marcar_series_vendidas(uuid, uuid[], integer)', true],
    [porRol.core_engine_inventory, 'item.liberar_series(uuid, uuid[], uuid)', true],
    [porRol.core_engine_inventory, 'item.devolver_series(uuid, uuid[], uuid)', true],
    [porRol.core_engine_pricing, 'item.marcar_tipo_precio(uuid, uuid, text)', true],
    [porRol.core_engine_pricing, 'finance.actualizar_region_fiscal(uuid, text)', false],
  ];
  for (const [rol, firma, esperado] of funciones) {
    await probarFunciones(rol, firma, esperado);
  }

  const intelligence = await conectar(
    process.env.DATABASE_URL_INTELLIGENCE,
    'core_engine_intelligence',
  );
  try {
    const { rows } = await intelligence.query(
      `SELECT matviewname, matviewowner
         FROM pg_matviews
        WHERE schemaname = 'intelligence'
          AND matviewname IN ('mv_resumen_ejecutivo', 'mv_tendencias')
        ORDER BY matviewname`,
    );
    assert.equal(rows.length, 2);
    for (const fila of rows) {
      assert.equal(
        fila.matviewowner,
        'core_engine_intelligence',
        `La vista materializada ${fila.matviewname} debe pertenecer al rol de intelligence`,
      );
    }
  } finally {
    await intelligence.end();
  }

  await probarRlsConRolIdentity(process.env.DATABASE_URL_IDENTITY);
  console.log('✅ Roles PostgreSQL por servicio y RLS verificados.');
}

main().catch((error) => {
  console.error(`❌ ${error.message}`);
  process.exit(1);
});
