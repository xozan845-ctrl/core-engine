import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { readRlsStatus } from './db.mjs';

// Autotest del motor: la cobertura RLS debe leer también las migraciones
// incrementales, no solo `99_rls.sql` (R-SB-2).

test('readRlsStatus cuenta políticas declaradas en migraciones RLS', () => {
  const root = mkdtempSync(join(tmpdir(), 'core-db-'));
  try {
    const init = join(root, 'infra/db/init');
    const rlsMigrations = join(root, 'infra/db/supabase/migrations');
    mkdirSync(init, { recursive: true });
    mkdirSync(rlsMigrations, { recursive: true });

    writeFileSync(join(init, '01_tabla.sql'), 'CREATE TABLE demo.items (id uuid);\n');
    writeFileSync(join(root, 'infra/db/supabase/99_rls.sql'), '');
    writeFileSync(
      join(rlsMigrations, '20261212_01_rls_demo.sql'),
      [
        'ALTER TABLE demo.items ENABLE ROW LEVEL SECURITY;',
        'CREATE POLICY items_tenant ON demo.items FOR SELECT TO authenticated USING (true);',
        '',
      ].join('\n'),
    );

    assert.deepEqual(readRlsStatus(root), [
      { table: 'demo.items', rls: true, policies: 1 },
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

// La cobertura dinámica de 99z_rls_hardening.sql (DO $$ sobre
// information_schema.tables) no es DDL literal: el checker debe reconocerla
// en lugar de mantener un baseline ciego (R-SB-2).
test('readRlsStatus reconoce el barrido dinámico de 99z_rls_hardening.sql', () => {
  const root = mkdtempSync(join(tmpdir(), 'core-db-'));
  try {
    const init = join(root, 'infra/db/init');
    const supabase = join(root, 'infra/db/supabase');
    mkdirSync(init, { recursive: true });
    mkdirSync(supabase, { recursive: true });

    writeFileSync(join(init, '01_tabla.sql'), 'CREATE TABLE app.items (id uuid);\n');
    writeFileSync(join(init, '02_otra.sql'), 'CREATE TABLE otro.fuera (id uuid);\n');
    writeFileSync(join(supabase, '99_rls.sql'), '');
    writeFileSync(
      join(supabase, '99z_rls_hardening.sql'),
      [
        'DO $$',
        'BEGIN',
        '  FOR r IN',
        '    SELECT c.table_schema, c.table_name',
        '      FROM information_schema.tables c',
        "     WHERE c.table_schema = ANY (ARRAY['app'])",
        '  LOOP',
        "    EXECUTE format('ALTER TABLE %I.%I ENABLE ROW LEVEL SECURITY', r.table_schema, r.table_name);",
        "    EXECUTE format('CREATE POLICY rls_hardening_tenant ON %I.%I FOR ALL USING (true)', r.table_schema, r.table_name);",
        '  END LOOP;',
        'END $$;',
        '',
      ].join('\n'),
    );

    assert.deepEqual(readRlsStatus(root), [
      { table: 'app.items', rls: true, policies: 1 },
      { table: 'otro.fuera', rls: false, policies: 0 },
    ]);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
