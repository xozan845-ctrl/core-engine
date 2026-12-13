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
