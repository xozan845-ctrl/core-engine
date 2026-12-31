import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readJson, readText } from '../../engine/lib/fs.mjs';
import { SERVICES } from '../../config/project.mjs';

/**
 * Scopes de API keys y auditoría de eventos (ADR-0083, R-GW-10/R-DS-3).
 *
 * Verifica un catálogo único compartido, la migración con backfill y CHECK, el
 * claim/JWT, el enforcement en gateway y en el middleware de los servicios, la
 * rotación atómica, los eventos de auditoría sin secretos y la documentación.
 */
const CRATE = 'packages/api-scopes/src/lib.rs';
const MIGRACION = 'infra/db/supabase/migrations/20261231_01_api_key_scopes_auditoria.sql';

const read = (...partes) => readText(join(repoRoot, ...partes));
const json = (...partes) => readJson(join(repoRoot, ...partes));

function catalogoScopes() {
  const fuente = read('packages', 'api-scopes', 'src', 'lib.rs');
  const inicio = fuente.indexOf('pub const SCOPES');
  const fin = fuente.indexOf('];', inicio);
  const bloque = fuente.slice(inicio, fin);
  return [...new Set([...bloque.matchAll(/"([a-z_]+:[a-z]+)"/g)].map((m) => m[1]))].sort();
}

export default defineSuite({
  id: 'security-api-key-scopes',
  area: 'security',
  rules: ['R-GW-10', 'R-DS-3'],
  mode: 'repo',
  run: ({ test, assert }) => {
    test('R-GW-10: catálogo único, migración con backfill/allowlist y contrato OpenAPI', () => {
      const problemas = [];
      const scopes = catalogoScopes();
      assert.ok(scopes.length >= 20, `catálogo de scopes demasiado corto: ${scopes.length}`);
      assert.ok(
        !existsSync(join(repoRoot, 'packages/api-scopes/Cargo.lock')),
        'api-scopes no debe tener Cargo.lock propio',
      );
      const migracion = read('infra', 'db', 'supabase', 'migrations', '20261231_01_api_key_scopes_auditoria.sql');
      for (const marcador of [
        'ADD COLUMN IF NOT EXISTS scopes text[] NOT NULL',
        'api_keys_scopes_validos',
        'cardinality(scopes) = 0',
        'cardinality(scopes) >= 1',
      ]) {
        if (!migracion.includes(marcador)) problemas.push(`${MIGRACION}: falta ${marcador}`);
      }
      for (const scope of scopes) {
        if (!migracion.includes(`'${scope}'`)) {
          problemas.push(`${MIGRACION}: falta el scope ${scope}`);
        }
      }
      const spec = json('docs', 'openapi', 'identity-service', 'public.openapi.json');
      const schemas = spec.components?.schemas ?? {};
      for (const nombre of ['ApiKeyResponseDto', 'ApiKeyCreadaResponseDto', 'CrearApiKeyRequestDto']) {
        const enumScopes = schemas[nombre]?.properties?.scopes?.items?.enum ?? [];
        if (JSON.stringify([...enumScopes].sort()) !== JSON.stringify(scopes)) {
          problemas.push(`${nombre}.scopes no coincide con el catálogo de api-scopes`);
        }
      }
      if (!schemas.RotarApiKeyRequestDto) problemas.push('falta RotarApiKeyRequestDto');
      if (!spec.paths?.['/api/v2/api-keys/{id}/rotar']?.post) {
        problemas.push('OpenAPI de identity sin POST /api/v2/api-keys/{id}/rotar');
      }
      const agregado = json('docs', 'api', 'core-engine.openapi.json');
      if (!agregado.paths?.['/api/v2/api-keys/{id}/rotar']?.post) {
        problemas.push('OpenAPI agregado sin ruta de rotación');
      }
      if (!agregado.components?.schemas?.ApiKeyResponseDto?.properties?.scopes) {
        problemas.push('OpenAPI agregado sin scopes en ApiKeyResponseDto');
      }
      assert.deepEqual(problemas, [], problemas.join('\n'));
    });

    test('R-GW-10/R-DS-3: identity persiste scopes, los lleva al JWT, rota y audita', () => {
      const problemas = [];
      const dominio = read('packages', 'identity-service', 'src', 'dominio', 'api_keys.rs');
      for (const marcador of [
        'pub scopes: Vec<String>',
        'api_scopes::normalizar_scopes',
        'scopes: api_key.scopes.clone()',
        'pub async fn rotar',
        'api_key.creada',
        'api_key.rotada',
        'api_key.revocada',
        'api_key.uso',
      ]) {
        if (!dominio.includes(marcador)) problemas.push(`dominio/api_keys.rs: falta ${marcador}`);
      }
      if (dominio.includes('api_key_hash') && !dominio.includes('set_config')) {
        problemas.push('dominio/api_keys.rs perdió el contexto de hash para RLS');
      }
      const auth = read('packages', 'identity-service', 'src', 'auth.rs');
      for (const marcador of ['pub scopes: Vec<String>', 'scopes: usuario.scopes.clone()']) {
        if (!auth.includes(marcador)) problemas.push(`identity/auth.rs: falta ${marcador}`);
      }
      const http = read('packages', 'identity-service', 'src', 'http', 'mod.rs');
      if (!http.includes('"/api/v2/api-keys/{id}/rotar"')) {
        problemas.push('identity http/mod.rs sin ruta de rotación');
      }
      const http_keys = read('packages', 'identity-service', 'src', 'http', 'api_keys.rs');
      if (!http_keys.includes('scopes_solicitados') || !http_keys.includes('pub async fn rotar')) {
        problemas.push('http/api_keys.rs sin parsing de scopes o handler de rotación');
      }
      const auditoria = read('packages', 'identity-service', 'src', 'dominio', 'auditoria.rs');
      if (!auditoria.includes('a.negocio_id IS NULL OR')) {
        problemas.push('auditoria.rs debe mostrar eventos de empresa con negocio_id NULL');
      }
      assert.deepEqual(problemas, [], problemas.join('\n'));
    });

    test('R-GW-10/R-GW-1: gateway exige rol + scope y propaga x-user-scopes firmado', () => {
      const problemas = [];
      const auth = read('packages', 'api-gateway', 'src', 'auth.rs');
      for (const marcador of [
        'pub scopes: Vec<String>',
        'scope_requerido(metodo, ruta)',
        'SCOPE_INSUFICIENTE',
        'SCOPES_HEADER',
        'debe_exigir_scopes_en_api_keys_y_propagar_la_cabecera',
      ]) {
        if (!auth.includes(marcador)) problemas.push(`api-gateway/auth.rs: falta ${marcador}`);
      }
      if (!auth.includes('x-user-') || !read('packages', 'api-gateway', 'src', 'proxy.rs').includes('for (clave, valor) in auth')) {
        problemas.push('el gateway debe propagar las cabeceras de identidad autenticadas');
      }
      if (!existsSync(join(repoRoot, 'packages/api-gateway/tests/matriz_scopes.rs'))) {
        problemas.push('falta la prueba de cobertura OpenAPI de scopes en api-gateway');
      }
      const crate = readText(join(repoRoot, CRATE));
      for (const marcador of ['pub fn scope_requerido', 'pub async fn exigir_scopes', 'SCOPE_INSUFICIENTE']) {
        if (!crate.includes(marcador)) problemas.push(`${CRATE}: falta ${marcador}`);
      }
      assert.deepEqual(problemas, [], problemas.join('\n'));
    });

    test('R-GW-10/R-DS-3: todos los servicios montan el middleware compartido', () => {
      const problemas = [];
      const template = read('packages', 'Dockerfile.template');
      if (!template.includes('COPY packages/api-scopes ./packages/api-scopes')) {
        problemas.push('Dockerfile.template no copia la crate api-scopes');
      }
      for (const servicio of SERVICES.filter((s) => s !== 'api-gateway')) {
        const cargo = read('packages', servicio, 'Cargo.toml');
        if (!/api-scopes\s*=\s*\{[^}]*\bpath\s*=\s*"\.\.\/api-scopes"[^}]*\}/.test(cargo)) {
          problemas.push(`${servicio}: Cargo.toml no depende de ../api-scopes`);
        }
        const http = read('packages', servicio, 'src', 'http', 'mod.rs');
        if (!http.includes('api_scopes::exigir_scopes')) {
          problemas.push(`${servicio}: el router no monta api_scopes::exigir_scopes`);
        }
        const dockerfile = read('packages', servicio, 'Dockerfile');
        if (!dockerfile.includes('COPY packages/api-scopes ./packages/api-scopes')) {
          problemas.push(`${servicio}: Dockerfile no copia la crate api-scopes`);
        }
      }
      assert.deepEqual(problemas, [], problemas.join('\n'));
    });

    test('R-GW-10: ADR, regla, runbook, READMEs y backlog documentan scopes y auditoría', () => {
      const problemas = [];
      const adr = 'docs/adr/0083-api-key-scopes-auditoria.md';
      if (!existsSync(join(repoRoot, adr))) {
        problemas.push(`falta ${adr}`);
      } else {
        const texto = read('docs', 'adr', '0083-api-key-scopes-auditoria.md');
        for (const marcador of ['api_key.creada', 'api_key.rotada', 'api_key.revocada', 'api_key.uso', 'api-scopes', 'SCOPE_INSUFICIENTE']) {
          if (!texto.includes(marcador)) problemas.push(`${adr}: falta ${marcador}`);
        }
      }
      if (!read('docs', 'adr', 'README.md').includes('0083-api-key-scopes-auditoria.md')) {
        problemas.push('índice ADR sin ADR-0083');
      }
      const regla = read('docs', 'rules', 'gateway', '01-auth.md');
      if (!regla.includes('| R-GW-10 |')) problemas.push('falta R-GW-10 en docs/rules/gateway/01-auth.md');
      if (!read('docs', 'rules', '_meta', 'CHECKLIST.md').includes('R-GW-10')) {
        problemas.push('CHECKLIST sin R-GW-10');
      }
      const runbook = read('docs', 'runbook-gateway-auth.md');
      for (const marcador of ['scopes', '/rotar', 'api_key.uso', 'SCOPE_INSUFICIENTE']) {
        if (!runbook.includes(marcador)) problemas.push(`runbook-gateway-auth.md: falta ${marcador}`);
      }
      const backlog = read('docs', 'backlog-plataforma.md');
      if (!backlog.includes('ADR-0083')) problemas.push('backlog sin ADR-0083');
      if (!read('packages', 'identity-service', 'README.md').includes('api_scopes::exigir_scopes')) {
        problemas.push('README identity sin middleware de scopes');
      }
      if (!read('packages', 'api-gateway', 'README.md').includes('SCOPE_INSUFICIENTE')) {
        problemas.push('README gateway sin SCOPE_INSUFICIENTE');
      }
      if (!existsSync(join(repoRoot, 'docs/audits/2026-12-31-api-key-scopes.md'))) {
        problemas.push('falta la auditoría docs/audits/2026-12-31-api-key-scopes.md');
      }
      assert.deepEqual(problemas, [], problemas.join('\n'));
    });
  },
});
