import test from 'node:test';
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { repoRoot } from '../engine/lib/paths.mjs';

/**
 * Contrato de seguridad de la superficie pública (Tabla 21): solo estas rutas
 * pueden quedar sin `bearer`. Cualquier otra operación protegida por el gateway
 * debe declarar seguridad en OpenAPI.
 */
const RUTAS_PUBLICAS = new Set([
  'GET /api/v2/configuracion/sitio',
  'GET /api/v2/incorporaciones/{token}',
  'GET /api/v2/incorporaciones/tienda/{token}',
  'POST /api/v2/incorporaciones/{token}/aceptar',
  'POST /api/v2/incorporaciones/tienda/{token}/aceptar',
  'GET /api/v2/tiendas/{id}',
  'GET /api/v2/tienda/items/{item_id}/resenas',
  'GET /api/v2/storage/public/objetos/{id}',
  'HEAD /api/v2/storage/public/objetos/{id}',
  'POST /api/v2/auth/login',
  'POST /api/v2/auth/token',
  'POST /api/v2/auth/refresh',
  'POST /api/v2/auth/registro',
  'POST /api/v2/auth/restablecer-contrasena',
  'POST /api/v2/auth/restablecer-contrasena/confirmar',
  'POST /api/v2/auth/reenviar-verificacion',
  'POST /api/v2/auth/verificar-correo',
]);

function leerDocumento(nombre) {
  return JSON.parse(readFileSync(resolve(repoRoot, 'docs/api', nombre), 'utf8'));
}

test('debe dejar sin seguridad solo las rutas públicas cuando revisa el contrato público', () => {
  const documento = leerDocumento('core-engine.openapi.json');
  const sinSeguridad = [];

  for (const [ruta, operaciones] of Object.entries(documento.paths)) {
    for (const [metodo, operacion] of Object.entries(operaciones)) {
      if (!operacion.security?.length) {
        sinSeguridad.push(`${metodo.toUpperCase()} ${ruta}`);
      }
    }
  }

  assert.deepEqual(
    sinSeguridad.sort(),
    [...RUTAS_PUBLICAS].sort(),
    'una operación protegida quedó sin declarar seguridad (o una pública declaró bearer)',
  );
});

test('debe exigir x-internal-key en toda operación interna cuando revisa el contrato interno', () => {
  const documento = leerDocumento('core-engine.internal.openapi.json');
  const sinClaveInterna = [];

  for (const [ruta, operaciones] of Object.entries(documento.paths)) {
    for (const [metodo, operacion] of Object.entries(operaciones)) {
      const seguridad = operacion.security ?? documento.security ?? [];
      const exigeClave = seguridad.some((requisito) => 'internalKey' in requisito);
      if (!exigeClave) sinClaveInterna.push(`${metodo.toUpperCase()} ${ruta}`);
    }
  }

  assert.deepEqual(sinClaveInterna, [], 'toda ruta /internal debe exigir x-internal-key');
});

test('debe declarar internalKey en cada operación /internal de los specs por servicio', () => {
  const directorio = resolve(repoRoot, 'docs/openapi');
  const faltantes = [];

  for (const servicio of readdirSync(directorio, { withFileTypes: true })
    .filter((e) => e.isDirectory())
    .map((e) => e.name)
    .sort()) {
    const fichero = resolve(directorio, servicio, 'internal.openapi.json');
    const documento = JSON.parse(readFileSync(fichero, 'utf8'));
    for (const [ruta, operaciones] of Object.entries(documento.paths ?? {})) {
      for (const [metodo, operacion] of Object.entries(operaciones)) {
        const seguridad = operacion.security ?? documento.security ?? [];
        if (!seguridad.some((requisito) => 'internalKey' in requisito)) {
          faltantes.push(`${servicio}/internal.openapi.json: ${metodo.toUpperCase()} ${ruta}`);
        }
      }
    }
  }

  assert.deepEqual(faltantes, [], 'los specs por servicio deben declarar x-internal-key');
});
