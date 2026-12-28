import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { findPoolViolations } from './pool-guard.mjs';

function fixture(t, files) {
  const root = mkdtempSync(join(tmpdir(), 'pool-guard-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const [name, content] of Object.entries(files)) {
    const file = join(root, name);
    mkdirSync(join(file, '..'), { recursive: true });
    writeFileSync(file, content);
  }
  return root;
}

test('pool-guard: veta .pool() en módulos de negocio fuera de db.rs', (t) => {
  const root = fixture(t, {
    'packages/demo/src/db.rs': 'impl Db { fn pool(&self) -> &Pool { &self.pool } }\n',
    'packages/demo/src/negocio.rs': [
      'async fn listar(&self) {',
      '    let filas = sqlx::query("SELECT 1").fetch_all(self.db.pool()).await;',
      '}',
      '',
    ].join('\n'),
  });

  assert.deepEqual(findPoolViolations(root), [
    { file: 'packages/demo/src/negocio.rs', line: 2 },
  ]);
});

test('pool-guard: permite .pool() en db.rs, tests inline y comentarios', (t) => {
  const root = fixture(t, {
    'packages/demo/src/db.rs': 'async fn tx() { let _ = self.pool(); }\n',
    'packages/demo/src/negocio.rs': [
      '// self.db.pool() en comentario no cuenta',
      'async fn listar(&self) {',
      '    let _mensaje = "self.db.pool() tampoco en string";',
      '    self.transaccion().await',
      '}',
      '#[cfg(test)]',
      'mod tests {',
      '    #[tokio::test]',
      '    async fn usa_pool() {',
      '        let _ = db.pool();',
      '    }',
      '}',
      '',
    ].join('\n'),
    'packages/demo/tests/integracion.rs': 'fn test() { let _ = db.pool(); }\n',
  });

  assert.deepEqual(findPoolViolations(root), []);
});
