/**
 * Coherencia entre los compose y las plantillas de entorno (R-CD-7).
 *
 * Verifica que toda variable `${VAR}` usada por los compose exista en las tres
 * plantillas (`.env.example`, `.env.stage.example`, `.env.production.example`) y
 * que ningún secreto quede hardcodeado en un compose. `ENV_FILE` es la variable
 * que inyecta Dockploy para apuntar al `.env` del entorno y se excluye.
 */
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import {
  APP_ENV_ALLOWLIST,
  APP_SERVICES,
  DATABASE_URL_VARS,
  IDENTITY_SIGNING_KEYS,
  INFRA_ENV_ALLOWLIST,
  INTERNAL_KEY_VARS_BY_SERVICE,
  SECRETS_ONLY_IN,
} from '../../config/env-allowlist.mjs';

export const ENV_TEMPLATES = [
  '.env.example',
  '.env.stage.example',
  '.env.production.example',
];

export const COMPOSE_FILES = [
  'docker-compose.yml',
  'docker-compose.dev.yml',
  'docker-compose.stage.yml',
  'docker-compose.observability.yml',
];

const EXTERNAL_VARS = new Set(['ENV_FILE']);
const SECRET_KEY = /(PASSWORD|SECRET|TOKEN|API_KEY|PRIVATE_KEY|DATABASE_URL|POSTGRES_URL)/i;

function envKeys(file) {
  const keys = new Set();
  for (const line of readFileSync(file, 'utf8').split('\n')) {
    const match = /^\s*([A-Z][A-Z0-9_]*)\s*=/.exec(line);
    if (match && !line.trimStart().startsWith('#')) keys.add(match[1]);
  }
  return keys;
}

function composeVars(content) {
  return new Set([...content.matchAll(/\$\{([A-Z][A-Z0-9_]*)/g)].map((match) => match[1]));
}

function hardcodedSecrets(content) {
  const problems = [];
  const lines = content.split('\n');

  for (let i = 0; i < lines.length; i += 1) {
    const match = /^\s+([A-Z][A-Z0-9_]*)\s*:\s*(.+)$/.exec(lines[i]);
    if (!match || !SECRET_KEY.test(match[1])) continue;

    const value = match[2].trim().replace(/^["']|["']$/g, '');
    if (value && !value.includes('${') && !value.startsWith('$')) {
      problems.push(
        `${match[1]}: valor hardcodeado en la línea ${i + 1}; usa una variable de entorno (R-CD-7)`,
      );
    }
  }

  return problems;
}

/**
 * Parseo acotado del subconjunto de YAML que usan los compose: `services:`,
 * `environment:` en formato mapa y `<<: *anchor` para mapas `x-env-*`.
 * No pretende ser un parser YAML general.
 */
function parseComposeEnv(content) {
  const lines = content.split('\n');
  const anchors = new Map();
  const services = new Map();

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const anchor = /^x-([a-z0-9-]+):\s*&([a-z0-9-]+)\s*$/.exec(line);
    if (!anchor) continue;
    const keys = new Set();
    for (let j = i + 1; j < lines.length; j += 1) {
      const next = lines[j];
      if (/^\S/.test(next)) break;
      const key = /^ {2}([A-Z][A-Z0-9_]*):/.exec(next);
      if (key) keys.add(key[1]);
    }
    anchors.set(anchor[2], keys);
  }

  let inServices = false;
  let current = null;
  let inEnvironment = false;
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    if (/^services:\s*$/.test(line)) {
      inServices = true;
      continue;
    }
    if (inServices && /^[a-z][a-z0-9-]*:\s*$/.test(line)) {
      inServices = false;
      current = null;
      inEnvironment = false;
      continue;
    }
    if (!inServices) continue;

    const service = /^ {2}([a-z0-9-]+):\s*$/.exec(line);
    if (service) {
      current = { name: service[1], env: new Set(), envFile: false };
      services.set(current.name, current);
      inEnvironment = false;
      continue;
    }
    if (!current) continue;

    if (/^ {4}env_file:/.test(line)) {
      current.envFile = true;
      continue;
    }
    if (/^ {4}environment:\s*$/.test(line)) {
      inEnvironment = true;
      continue;
    }
    if (!inEnvironment) continue;
    if (!line.trim() || line.trim().startsWith('#')) continue;
    const indent = line.length - line.trimStart().length;
    if (indent <= 4) {
      inEnvironment = false;
      i -= 1; // reprocesa la línea fuera del bloque environment
      continue;
    }
    const merge = /^\s+<<:\s*\*([a-z0-9-]+)\s*$/.exec(line);
    if (merge) {
      for (const key of anchors.get(merge[1]) ?? []) current.env.add(key);
      continue;
    }
    const key = /^\s+([A-Z][A-Z0-9_]*):/.exec(line);
    if (key) current.env.add(key[1]);
  }

  return services;
}

function checkComposeEnvIsolation(name, content, problems) {
  const services = parseComposeEnv(content);

  for (const [service, info] of services) {
    if (info.envFile) {
      problems.push(
        `${name}: ${service} usa env_file; debe declarar variables explícitas por servicio`,
      );
    }

    const allowlist = APP_ENV_ALLOWLIST[service] ?? INFRA_ENV_ALLOWLIST[service];
    if (allowlist) {
      const permitted = new Set(allowlist);
      for (const key of [...info.env].sort()) {
        if (!permitted.has(key)) {
          problems.push(
            `${name}: ${service} recibe ${key}, que no está declarada en su allowlist`,
          );
        }
      }
    }

    for (const [secret, allowedServices] of Object.entries(SECRETS_ONLY_IN)) {
      if (info.env.has(secret) && !allowedServices.includes(service)) {
        problems.push(
          `${name}: ${service} no debe recibir ${secret} (solo ${allowedServices.join(', ')})`,
        );
      }
    }

    if (APP_ENV_ALLOWLIST[service]) {
      const required =
        service === 'gateway'
          ? IDENTITY_SIGNING_KEYS
          : [
              'IDENTITY_SIGNING_KEY',
              'DATABASE_URL',
              ...(INTERNAL_KEY_VARS_BY_SERVICE[service] ?? []),
            ];
      for (const key of required) {
        if (!info.env.has(key)) {
          problems.push(
            `${name}: ${service} debe declarar ${key} para firmar/verificar identidad, conectar a su rol y autenticar llamadas internas`,
          );
        }
      }
    }
  }

  if (APP_SERVICES.some((service) => services.has(service))) {
    for (const service of APP_SERVICES) {
      if (!services.has(service)) {
        problems.push(`${name}: falta el servicio ${service}`);
      }
    }
    const migrator = services.get('db-migrate');
    if (migrator) {
      for (const key of DATABASE_URL_VARS) {
        if (!migrator.env.has(key)) {
          problems.push(
            `${name}: db-migrate debe declarar ${key} para configurar la contraseña de cada rol`,
          );
        }
      }
    }
  }
}

/**
 * @param {string} root
 * @returns {string[]}
 */
export function checkEnv(root) {
  const problems = [];
  const templates = new Map();

  for (const name of ENV_TEMPLATES) {
    const file = join(root, name);
    if (!existsSync(file)) {
      problems.push(`${name}: falta la plantilla de entorno`);
      continue;
    }
    templates.set(name, envKeys(file));
  }

  const used = new Set();
  for (const name of COMPOSE_FILES) {
    const file = join(root, name);
    if (!existsSync(file)) continue;

    const content = readFileSync(file, 'utf8');
    for (const variable of composeVars(content)) used.add(variable);
    for (const problem of hardcodedSecrets(content)) {
      problems.push(`${name}: ${problem}`);
    }
    if (name !== 'docker-compose.observability.yml') {
      checkComposeEnvIsolation(name, content, problems);
    }
  }

  for (const variable of [...used].sort()) {
    if (EXTERNAL_VARS.has(variable)) continue;
    for (const [name, keys] of templates) {
      if (!keys.has(variable)) {
        problems.push(`${name}: falta ${variable}, usada por los compose`);
      }
    }
  }

  return problems;
}
