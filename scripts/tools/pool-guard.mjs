#!/usr/bin/env node
/**
 * pool-guard.mjs — prohíbe `.pool()` en el código de negocio (R-DB-2/P0-2).
 *
 * Todo acceso a PostgreSQL debe abrir una transacción explícita:
 * - `Db::transaccion()` con los claims del contexto (fail-closed);
 * - `Db::transaccion_servicio()` para jobs/consumidores/endpoints internos;
 * - `Db::transaccion_publica()` para superficies públicas;
 * - `Db::ping()` para `/ready`.
 *
 * `.pool()` solo vive en `packages/<servicio>/src/db.rs` (implementación) y en
 * pruebas (`#[cfg(test)]` o `tests/*.rs`). Un uso en módulos de negocio es un
 * bypass de RLS y falla el gate.
 */
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';
import { repoRoot as defaultRoot } from '../engine/lib/paths.mjs';

const PACKAGES_DIR = 'packages';

function listRustFiles(directory) {
  const result = [];
  if (!directory) return result;
  let entries;
  try {
    entries = readdirSync(directory);
  } catch {
    return result;
  }
  for (const entry of entries) {
    const full = join(directory, entry);
    const info = statSync(full);
    if (info.isDirectory()) {
      result.push(...listRustFiles(full));
    } else if (entry.endsWith('.rs')) {
      result.push(full);
    }
  }
  return result.sort();
}

/**
 * Sustituye comentarios y literales de cadena por espacios conservando saltos
 * de línea y longitudes, para no confundir `".pool()"` en un mensaje con una
 * llamada real.
 * @param {string} source
 * @returns {string}
 */
function stripCommentsAndStrings(source) {
  let out = '';
  let i = 0;
  const n = source.length;
  const blank = (text) => {
    let result = '';
    for (let k = 0; k < text.length; k += 1) {
      result += text[k] === '\n' ? '\n' : ' ';
    }
    return result;
  };
  while (i < n) {
    const c = source[i];
    const next = source[i + 1];
    if (c === '/' && next === '/') {
      let end = i;
      while (end < n && source[end] !== '\n') end += 1;
      out += blank(source.slice(i, end));
      i = end;
      continue;
    }
    if (c === '/' && next === '*') {
      let end = i + 2;
      let depth = 1;
      while (end < n && depth > 0) {
        if (source[end] === '/' && source[end + 1] === '*') {
          depth += 1;
          end += 2;
        } else if (source[end] === '*' && source[end + 1] === '/') {
          depth -= 1;
          end += 2;
        } else {
          end += 1;
        }
      }
      out += blank(source.slice(i, end));
      i = end;
      continue;
    }
    if (c === 'r' && (next === '"' || next === '#')) {
      const rawMatch = /^r(#*)"/.exec(source.slice(i, i + 32));
      if (rawMatch) {
        const hashes = rawMatch[1];
        const opener = rawMatch[0].length;
        const closer = `"${hashes}`;
        let end = i + opener;
        while (end < n && !source.startsWith(closer, end)) end += 1;
        if (end < n) end += closer.length;
        out += blank(source.slice(i, end));
        i = end;
        continue;
      }
    }
    if (c === '"') {
      let end = i + 1;
      while (end < n) {
        if (source[end] === '\\') {
          end += 2;
          continue;
        }
        if (source[end] === '"') {
          end += 1;
          break;
        }
        end += 1;
      }
      out += blank(source.slice(i, end));
      i = end;
      continue;
    }
    if (c === "'") {
      // Char literal (`'\''`) o lifetime (`'a`); solo ocultar char literales.
      if (next === '\\' && source[i + 3] === "'") {
        out += '    ';
        i += 4;
        continue;
      }
      if (next !== undefined && source[i + 2] === "'") {
        out += '   ';
        i += 3;
        continue;
      }
    }
    out += c;
    i += 1;
  }
  return out;
}

/**
 * Reemplaza los bloques `#[cfg(test)]` por espacios, conservando saltos de
 * línea para reportar la línea exacta de las infracciones restantes.
 * @param {string} source
 * @returns {string}
 */
function blankCfgTestBlocks(source) {
  const chars = source.split('');
  const re = /#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]/g;
  let match;
  while ((match = re.exec(source)) !== null) {
    const start = match.index;
    let i = re.lastIndex;
    let firstBrace = -1;
    while (i < source.length) {
      if (source[i] === '{') {
        firstBrace = i;
        break;
      }
      if (source[i] === ';') break;
      i += 1;
    }
    if (firstBrace === -1) continue;
    let depth = 0;
    let j = firstBrace;
    while (j < source.length) {
      if (source[j] === '{') depth += 1;
      else if (source[j] === '}') {
        depth -= 1;
        if (depth === 0) {
          j += 1;
          break;
        }
      }
      j += 1;
    }
    for (let k = start; k < j; k += 1) {
      if (chars[k] !== '\n') chars[k] = ' ';
    }
    re.lastIndex = j;
  }
  return chars.join('');
}

function lineNumberAt(source, index) {
  let line = 1;
  for (let i = 0; i < index; i += 1) {
    if (source[i] === '\n') line += 1;
  }
  return line;
}

/**
 * Encuentra usos de `.pool()` fuera de `src/db.rs` y de pruebas.
 *
 * @param {string} root
 * @returns {{ file: string, line: number }[]}
 */
export function findPoolViolations(root) {
  const violations = [];
  const packages = join(root, PACKAGES_DIR);
  let dirs;
  try {
    dirs = readdirSync(packages, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => join(packages, entry.name, 'src'));
  } catch {
    return violations;
  }

  for (const srcDir of dirs) {
    for (const file of listRustFiles(srcDir)) {
      const relativeFile = relative(root, file).split(sep).join('/');
      if (relativeFile.endsWith('/src/db.rs')) continue;
      const raw = readFileSync(file, 'utf8');
      const sinPruebas = blankCfgTestBlocks(stripCommentsAndStrings(raw));
      const re = /\.\s*pool\s*\(\s*\)/g;
      let match;
      while ((match = re.exec(sinPruebas)) !== null) {
        violations.push({
          file: relativeFile,
          line: lineNumberAt(raw, match.index),
        });
      }
    }
  }
  return violations;
}

export function main(argv = process.argv.slice(2)) {
  let root = defaultRoot;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--root') root = argv[++i];
    else if (argv[i].startsWith('--root=')) root = argv[i].slice('--root='.length);
  }
  const violations = findPoolViolations(root);
  if (violations.length > 0) {
    console.error(
      `❌ Uso de .pool() fuera de db.rs/tests (R-DB-2/P0-2):\n- ${violations
        .map((v) => `${v.file}:${v.line}`)
        .join('\n- ')}\nUsa transaccion(), transaccion_servicio(), transaccion_publica() o ping().`,
    );
    return 1;
  }
  console.log('✅ Sin usos de .pool() en módulos de negocio (solo db.rs/tests).');
  return 0;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  process.exitCode = main();
}
