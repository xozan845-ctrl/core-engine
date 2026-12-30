import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import {
  checkPolicy,
  parseDenyToml,
  parsePolicy,
  DENY_FILE,
  POLICY_FILE,
} from './cargo-audit-policy.mjs';

const HOY = '2026-12-30';

function linea(id = 'RUSTSEC-2026-0543', expires = '2027-03-31') {
  return `${id} | expires=${expires} | owner=platform | reason=justificación de prueba`;
}

test('cargo-audit-policy: acepta una política vigente y sincronizada', () => {
  const policy = parsePolicy(`${linea()}\n`, { today: HOY });
  assert.deepEqual(policy.problems, []);
  assert.equal(policy.entries.length, 1);
  assert.deepEqual(parseDenyToml(`[advisories]\nignore = [{ id = "RUSTSEC-2026-0543", reason = "x" }]\n`), [
    'RUSTSEC-2026-0543',
  ]);
  const root = mkdtempSync(join(tmpdir(), 'audit-policy-'));
  mkdirSync(join(root, 'scripts', 'config'), { recursive: true });
  writeFileSync(join(root, POLICY_FILE), `${linea()}\n`);
  writeFileSync(
    join(root, DENY_FILE),
    `[advisories]\nignore = [\n  { id = "RUSTSEC-2026-0543", reason = "x" },\n]\n`,
  );
  const check = checkPolicy({ root, today: HOY });
  assert.deepEqual(check.problems, []);
});

test('cargo-audit-policy: rechaza excepciones sin fecha, vencidas o con caducidad excesiva', () => {
  assert.ok(
    parsePolicy('RUSTSEC-2026-0543 | owner=platform | reason=x | sobra\n', { today: HOY }).problems.length > 0,
  );
  assert.ok(
    parsePolicy('RUSTSEC-2026-0543 | expires=2026-12-29 | owner=platform | reason=x\n', {
      today: HOY,
    }).problems.some((problema) => problema.includes('vencida')),
  );
  assert.ok(
    parsePolicy('RUSTSEC-2026-0543 | expires=2027-12-31 | owner=platform | reason=x\n', {
      today: HOY,
    }).problems.some((problema) => problema.includes('máximo permitido')),
  );
  assert.ok(
    parsePolicy(`${linea()}\n${linea()}\n`, { today: HOY }).problems.some((problema) =>
      problema.includes('duplicado'),
    ),
  );
});

test('cargo-audit-policy: falla si deny.toml no coincide con la política', () => {
  const root = mkdtempSync(join(tmpdir(), 'audit-policy-'));
  mkdirSync(join(root, 'scripts', 'config'), { recursive: true });
  writeFileSync(join(root, POLICY_FILE), `${linea()}\n`);
  writeFileSync(
    join(root, DENY_FILE),
    `[advisories]\nignore = [\n  { id = "RUSTSEC-2023-0071", reason = "otro" },\n]\n`,
  );
  const problems = checkPolicy({ root, today: HOY }).problems;
  assert.ok(problems.some((problema) => problema.includes('falta el ignore')));
  assert.ok(problems.some((problema) => problema.includes('sin entrada vigente')));
});
