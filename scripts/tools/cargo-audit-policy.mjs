#!/usr/bin/env node
/**
 * cargo-audit-policy.mjs — valida la política de excepciones de advisories Rust.
 *
 * Formato de `scripts/config/cargo-audit-ignores.txt`:
 *   <ID> | expires=YYYY-MM-DD | owner=<equipo> | reason=<justificación>
 *
 * Reglas:
 *  - ID RustSec/GHSA válido y sin duplicados.
 *  - `expires` obligatoria, fecha real y no vencida.
 *  - Caducidad máxima 120 días (revisión trimestral, R-CD-15).
 *  - `owner` y `reason` no vacíos.
 *  - El bloque `[advisories] ignore` de `deny.toml` debe tener exactamente los
 *    mismos IDs activos.
 *
 * Uso:
 *   node scripts/tools/cargo-audit-policy.mjs check [--date YYYY-MM-DD]
 *   node scripts/tools/cargo-audit-policy.mjs --print-ignores [--date YYYY-MM-DD]
 */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';
import { repoRoot } from '../engine/lib/paths.mjs';

export const POLICY_FILE = 'scripts/config/cargo-audit-ignores.txt';
export const DENY_FILE = 'deny.toml';
const MAX_DIAS_CADUCIDAD = 120;
const RE_ID = /^(?:RUSTSEC-\d{4}-\d{4}|GHSA-[a-z0-9]{4}-[a-z0-9]{4}-[a-z0-9]{4})$/;
const RE_FECHA = /^\d{4}-\d{2}-\d{2}$/;

function fechaUtcHoy() {
  return new Date().toISOString().slice(0, 10);
}

function parsearFecha(texto) {
  if (!RE_FECHA.test(texto)) return null;
  const fecha = new Date(`${texto}T00:00:00Z`);
  if (Number.isNaN(fecha.getTime())) return null;
  if (fecha.toISOString().slice(0, 10) !== texto) return null;
  return fecha;
}

function diasEntre(desdeTexto, hastaTexto) {
  const desde = parsearFecha(desdeTexto);
  const hasta = parsearFecha(hastaTexto);
  if (!desde || !hasta) return Number.NaN;
  return Math.round((hasta.getTime() - desde.getTime()) / 86_400_000);
}

/**
 * Parsea y valida la política. Exportada para pruebas sin depender del repo.
 * @param {string} texto
 * @param {{ today?: string, maxDays?: number }} [opciones]
 */
export function parsePolicy(texto, { today = fechaUtcHoy(), maxDays = MAX_DIAS_CADUCIDAD } = {}) {
  const entries = [];
  const problems = [];
  const vistos = new Set();
  const hoy = parsearFecha(today);
  if (!hoy) {
    problems.push(`fecha de referencia inválida: ${today}`);
    return { entries, problems };
  }

  const lineas = texto.split(/\r?\n/);
  for (let i = 0; i < lineas.length; i += 1) {
    const numero = i + 1;
    const linea = lineas[i].trim();
    if (!linea || linea.startsWith('#')) continue;

    const partes = linea.split('|').map((parte) => parte.trim());
    if (partes.length !== 4) {
      problems.push(`línea ${numero}: se esperaban 4 campos separados por '|'`);
      continue;
    }
    const [id, expiresRaw, ownerRaw, reasonRaw] = partes;
    if (!RE_ID.test(id)) {
      problems.push(`línea ${numero}: ID inválido '${id}'`);
    }
    if (vistos.has(id)) {
      problems.push(`línea ${numero}: ID duplicado '${id}'`);
    }
    vistos.add(id);

    if (!expiresRaw.startsWith('expires=')) {
      problems.push(`línea ${numero}: falta expires=YYYY-MM-DD`);
    }
    const expires = expiresRaw.slice('expires='.length);
    const fechaExpira = parsearFecha(expires);
    if (!fechaExpira) {
      problems.push(`línea ${numero}: fecha de caducidad inválida '${expires}'`);
    } else {
      const restantes = diasEntre(today, expires);
      if (restantes < 0) {
        problems.push(`línea ${numero}: excepción ${id} vencida el ${expires} (hoy ${today})`);
      } else if (restantes > maxDays) {
        problems.push(
          `línea ${numero}: ${id} caduca en ${restantes} días; máximo permitido ${maxDays}`,
        );
      }
    }

    const owner = ownerRaw.startsWith('owner=') ? ownerRaw.slice('owner='.length).trim() : '';
    if (!owner) problems.push(`línea ${numero}: falta owner=<equipo>`);
    const reason = reasonRaw.startsWith('reason=') ? reasonRaw.slice('reason='.length).trim() : '';
    if (!reason) problems.push(`línea ${numero}: falta reason=<justificación>`);

    if (RE_ID.test(id) && fechaExpira && owner && reason) {
      entries.push({ id, expires, owner, reason });
    }
  }

  if (entries.length === 0 && problems.length === 0) {
    // Una política vacía es válida (0 excepciones); no es un error.
  }
  return { entries, problems };
}

/** Extrae los IDs del bloque [advisories] ignore de deny.toml. */
export function parseDenyToml(texto) {
  const bloque = texto.match(/\[advisories\][\s\S]*?(?=\n\[|\s*$)/);
  if (!bloque) return [];
  const ignore = bloque[0].match(/ignore\s*=\s*\[([\s\S]*?)\]/);
  if (!ignore) return [];
  return [...ignore[1].matchAll(/"(?:RUSTSEC|GHSA)-[A-Za-z0-9-]+"/g)].map((match) =>
    match[0].slice(1, -1),
  );
}

/** Valida política + sincronía con deny.toml para un repositorio. */
export function checkPolicy({ root = repoRoot, today = fechaUtcHoy(), maxDays = MAX_DIAS_CADUCIDAD } = {}) {
  let policyText;
  let denyText;
  try {
    policyText = readFileSync(join(root, POLICY_FILE), 'utf8');
  } catch (error) {
    return { entries: [], problems: [`no se pudo leer ${POLICY_FILE}: ${error.message}`] };
  }
  try {
    denyText = readFileSync(join(root, DENY_FILE), 'utf8');
  } catch (error) {
    return { entries: [], problems: [`no se pudo leer ${DENY_FILE}: ${error.message}`] };
  }
  const { entries, problems } = parsePolicy(policyText, { today, maxDays });
  const idsPolicy = new Set(entries.map((entry) => entry.id));
  const idsDeny = new Set(parseDenyToml(denyText));
  for (const id of idsPolicy) {
    if (!idsDeny.has(id)) problems.push(`${DENY_FILE}: falta el ignore '${id}' presente en ${POLICY_FILE}`);
  }
  for (const id of idsDeny) {
    if (!idsPolicy.has(id)) problems.push(`${DENY_FILE}: ignore '${id}' sin entrada vigente en ${POLICY_FILE}`);
  }
  if (idsDeny.size !== parseDenyToml(denyText).length) {
    problems.push(`${DENY_FILE}: hay IDs duplicados en [advisories].ignore`);
  }
  return { entries, problems };
}

function main(argv = process.argv.slice(2)) {
  const indiceFecha = argv.indexOf('--date');
  const today = indiceFecha >= 0 ? argv[indiceFecha + 1] : fechaUtcHoy();
  if (indiceFecha >= 0 && !today) {
    console.error('Falta la fecha tras --date (YYYY-MM-DD)');
    return 1;
  }
  const { entries, problems } = checkPolicy({ today });
  if (argv.includes('--print-ignores')) {
    if (problems.length > 0) {
      console.error(`Política de advisories inválida:\n- ${problems.join('\n- ')}`);
      return 1;
    }
    process.stdout.write(entries.map((entry) => `--ignore ${entry.id}`).join(' '));
    return 0;
  }
  if (problems.length > 0) {
    console.error(`Política de advisories inválida (R-DS-7/R-CD-15):\n- ${problems.join('\n- ')}`);
    return 1;
  }
  console.log(
    `✅ Política de advisories válida: ${entries.length} excepción(es) con caducidad vigente y sincronizada con ${DENY_FILE}.`,
  );
  return 0;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = main();
}
