#!/usr/bin/env node
/**
 * prod-drift.mjs — comprueba que producción ejecuta la última release (R-CD-12).
 *
 * El gateway expone `GET /version` con el tag inyectado en el build
 * (`APP_VERSION`). Este chequeo compara ese valor con el último tag `vX.Y.Z`
 * del repo y falla si producción quedó atrás. Es la señal que faltaba cuando
 * `promote.yml` mueve `:prod` pero el host no se redespliega.
 *
 * Uso:
 *   npm run prod:drift
 *   npm run prod:drift -- --expected v1.16.2
 *   npm run prod:drift -- --url http://localhost:8080 --expected v1.16.2
 *
 * Variables:
 *   PROD_URL   URL base de producción (default: https://api.kbcoleccion.com)
 */

import { execFileSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

const URL_POR_DEFECTO = process.env.PROD_URL ?? 'https://api.kbcoleccion.com';
const TIMEOUT_MS = 10_000;

function parseArgs(argv) {
  const opciones = { url: URL_POR_DEFECTO, expected: undefined };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--url') opciones.url = argv[++i];
    else if (arg === '--expected') opciones.expected = argv[++i];
    else if (arg === '--help' || arg === '-h') {
      console.log(`Uso: node scripts/tools/prod-drift.mjs [--url URL] [--expected vX.Y.Z]

Sin --expected usa el último tag v* del repo.
`);
      process.exit(0);
    } else {
      throw new Error(`Argumento no reconocido: ${arg}`);
    }
  }
  if (!opciones.expected) opciones.expected = ultimaEtiqueta();
  return opciones;
}

function ultimaEtiqueta() {
  return execFileSync('git', ['describe', '--tags', '--abbrev=0', '--match', 'v*'], {
    encoding: 'utf8',
  }).trim();
}

export function normalizar(version) {
  return String(version).trim().replace(/^v/, '');
}

async function obtenerVersion(url) {
  const endpoint = new URL('/version', url);
  const response = await fetch(endpoint, {
    headers: { accept: 'application/json' },
    signal: globalThis.AbortSignal.timeout(TIMEOUT_MS),
  });
  if (response.status === 404) {
    throw new Error(
      'GET /version devolvió 404: la imagen desplegada no expone la versión (release anterior a este cambio) o no se redesplegó',
    );
  }
  if (!response.ok) {
    throw new Error(`GET /version devolvió ${response.status}`);
  }
  const datos = await response.json();
  if (typeof datos.version !== 'string' || datos.version.trim() === '') {
    throw new Error('GET /version no devolvió un campo version válido');
  }
  return datos.version.trim();
}

async function main() {
  const { url, expected } = parseArgs(process.argv.slice(2));
  const desplegada = await obtenerVersion(url);
  const alDia = normalizar(desplegada) === normalizar(expected);
  console.log(`Producción (${url}): ${desplegada}`);
  console.log(`Última release: ${expected}`);
  if (!alDia) {
    throw new Error(
      `DRIFT: producción ejecuta ${desplegada} y la última release es ${expected}. ` +
        'Promueve :prod y redespliega el environment produccion en Dockploy.',
    );
  }
  console.log('✅ Producción al día.');
}

const esEntrada =
  Boolean(process.argv[1]) && import.meta.url === pathToFileURL(process.argv[1]).href;
if (esEntrada) {
  main().catch((error) => {
    console.error(`❌ ${error.message}`);
    process.exitCode = 1;
  });
}
