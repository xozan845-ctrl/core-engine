import { existsSync } from 'node:fs';
import { join, relative } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readJson, readText, walkFiles } from '../../engine/lib/fs.mjs';

/**
 * R-DI-4 (HTTP): `Idempotency-Key` obligatoria en POST críticos de dinero,
 * stock y liquidaciones, y opcional en el resto de mutaciones públicas.
 *
 * La política vive en un único contrato (`packages/idempotencia-http/contrato.json`)
 * que consume el middleware compartido y que esta suite cruza contra OpenAPI,
 * dependencias, Dockerfiles y migraciones para evitar deriva entre servicios.
 */
const CONTRATO = 'packages/idempotencia-http/contrato.json';
const MIGRACION = 'infra/db/init/99_idempotencia_http_multiservicio.sql';
const SERVICIOS = [
  'orders-service',
  'finance-service',
  'commissions-service',
  'inventory-service',
  'identity-service',
];
const METODOS_MUTACION = ['post', 'put', 'patch', 'delete'];

function operacionClave(metodo, ruta) {
  return `${metodo.toUpperCase()} ${ruta}`;
}

function coincidePatron(patron, metodo, ruta) {
  const [metodoPatron, rutaPatron] = patron.split(' ');
  if (metodoPatron !== metodo.toUpperCase()) return false;
  const esperados = rutaPatron.split('/').filter(Boolean);
  const actuales = ruta.split('/').filter(Boolean);
  if (esperados.length !== actuales.length) return false;
  return esperados.every(
    (segmento, indice) =>
      segmento.startsWith('{') && segmento.endsWith('}')
        ? actuales[indice].length > 0
        : segmento === actuales[indice],
  );
}

function parametroIdempotencia(operacion) {
  return (operacion.parameters ?? []).find(
    (parametro) => parametro.name === 'Idempotency-Key' && parametro.in === 'header',
  );
}

export default defineSuite({
  id: 'data-idempotencia-http',
  area: 'data',
  rules: ['R-DI-4'],
  mode: 'repo',
  run: ({ test, assert }) => {
    test('R-DI-4: el contrato HTTP declara servicios, tablas y rutas críticas', () => {
      const rutaContrato = join(repoRoot, CONTRATO);
      assert.ok(existsSync(rutaContrato), `falta el contrato compartido ${CONTRATO}`);
      const contrato = readJson(rutaContrato);
      const problemas = [];

      for (const servicio of SERVICIOS) {
        const entrada = contrato[servicio];
        if (!entrada) {
          problemas.push(`${servicio}: falta en ${CONTRATO}`);
          continue;
        }
        if (!/^[a-z_]+\.[a-z_]+$/.test(entrada.tabla ?? '')) {
          problemas.push(`${servicio}: tabla inválida (${entrada.tabla})`);
        }
        if (!Number.isInteger(entrada.retencion_dias) || entrada.retencion_dias < 1) {
          problemas.push(`${servicio}: retencion_dias debe ser un entero >= 1`);
        }
        if (!Number.isInteger(entrada.proceso_ttl_minutos) || entrada.proceso_ttl_minutos < 1) {
          problemas.push(`${servicio}: proceso_ttl_minutos debe ser un entero >= 1`);
        }
        for (const campo of ['requeridas', 'delegadas', 'excluidas']) {
          if (!Array.isArray(entrada[campo])) {
            problemas.push(`${servicio}: ${campo} debe ser un array`);
            continue;
          }
          for (const patron of entrada[campo]) {
            if (campo === 'excluidas') {
              if (!patron.startsWith('/api/v2/')) {
                problemas.push(`${servicio}: exclusión fuera de /api/v2/ (${patron})`);
              }
              continue;
            }
            if (!/^(POST|PUT|PATCH|DELETE) \/api\/v2\//.test(patron)) {
              problemas.push(`${servicio}: ruta crítica inválida (${patron})`);
            }
          }
        }
        for (const patron of [...(entrada.requeridas ?? []), ...(entrada.delegadas ?? [])]) {
          if (!patron.startsWith('POST ')) {
            problemas.push(`${servicio}: la obligatoriedad solo aplica a POST (${patron})`);
          }
        }
        if ((entrada.requeridas ?? []).some((p) => (entrada.delegadas ?? []).includes(p))) {
          problemas.push(`${servicio}: una ruta no puede ser requerida y delegada a la vez`);
        }
        const requeridas = entrada.requeridas ?? [];
        if (new Set(requeridas).size !== requeridas.length) {
          problemas.push(`${servicio}: requeridas contiene duplicados`);
        }
      }

      // Las rutas críticas de dinero/stock/liquidaciones deben estar cubiertas.
      const criticas = {
        'finance-service': ['POST /api/v2/comercio/caja/movimientos', 'POST /api/v2/finanzas/asientos'],
        'commissions-service': [
          'POST /api/v2/admin/liquidaciones/corte',
          'POST /api/v2/admin/liquidaciones/{id}/pagar',
        ],
        'inventory-service': [
          'POST /api/v2/admin/inventario/lotes/consumir',
          'POST /api/v2/admin/ubicaciones/transferencias',
          'POST /api/v2/catalog/inventario/movimientos',
        ],
        'orders-service': ['POST /api/v2/orders', 'POST /api/v2/orders/{id}/devoluciones'],
        'identity-service': ['POST /api/v2/onboarding'],
      };
      for (const [servicio, rutas] of Object.entries(criticas)) {
        const entrada = contrato[servicio] ?? {};
        const obligatorias = [...(entrada.requeridas ?? []), ...(entrada.delegadas ?? [])];
        for (const ruta of rutas) {
          if (!obligatorias.includes(ruta)) {
            problemas.push(`${servicio}: falta ruta crítica obligatoria ${ruta}`);
          }
        }
      }

      assert.deepEqual(problemas, [], `Contrato de idempotencia HTTP:\n${problemas.join('\n')}`);
    });

    test('R-DI-4: cada servicio crítico usa el middleware compartido y su tabla', () => {
      const rutaContrato = join(repoRoot, CONTRATO);
      if (!existsSync(rutaContrato)) {
        assert.fail(`falta el contrato compartido ${CONTRATO}`);
      }
      const contrato = readJson(rutaContrato);
      const problemas = [];

      for (const servicio of SERVICIOS) {
        const dir = join(repoRoot, 'packages', servicio);
        const entrada = contrato[servicio];
        if (!entrada) continue;

        const cargo = readText(join(dir, 'Cargo.toml'));
        if (
          !/idempotencia-http\s*=\s*\{[^}]*\bpath\s*=\s*"\.\.\/idempotencia-http"[^}]*\}/.test(cargo)
        ) {
          problemas.push(`${servicio}: Cargo.toml no depende de ../idempotencia-http`);
        }

        const http = readText(join(dir, 'src', 'http', 'mod.rs'));
        if (!http.includes('idempotencia_http::middleware')) {
          problemas.push(`${servicio}: el router no monta idempotencia_http::middleware`);
        }
        if (!http.includes('Idempotencia::')) {
          problemas.push(`${servicio}: el router no construye el estado de idempotencia`);
        }

        const dockerfile = readText(join(dir, 'Dockerfile'));
        if (!dockerfile.includes('COPY packages/idempotencia-http')) {
          problemas.push(`${servicio}: Dockerfile no copia la crate compartida`);
        }

        if (existsSync(join(dir, 'src', 'idempotencia.rs'))) {
          problemas.push(`${servicio}: conserva una implementación propia src/idempotencia.rs`);
        }
      }

      const migracion = join(repoRoot, MIGRACION);
      if (!existsSync(migracion)) {
        problemas.push(`falta migración ${MIGRACION}`);
      }
      const initDir = join(repoRoot, 'infra/db/init');
      const sql = walkFiles(initDir, (nombre) => nombre.endsWith('.sql'))
        .map((archivo) => readText(archivo))
        .join('\n');
      for (const servicio of SERVICIOS) {
        const tabla = contrato[servicio]?.tabla;
        if (!tabla) continue;
        const [esquema, nombre] = tabla.split('.');
        if (!new RegExp(`CREATE TABLE IF NOT EXISTS\\s+${esquema}\\.${nombre}\\b`, 'i').test(sql)) {
          problemas.push(`${servicio}: la migración no crea ${tabla}`);
        }
        if (
          !new RegExp(
            `GRANT SELECT, INSERT, UPDATE, DELETE ON\\s+${esquema}\\.${nombre}\\s+TO core_engine_app`,
            'i',
          ).test(sql)
        ) {
          problemas.push(`${servicio}: falta GRANT de ${tabla} a core_engine_app`);
        }
      }

      // La implementación SQL de idempotencia HTTP vive solo en la crate común.
      for (const servicio of SERVICIOS) {
        const src = join(repoRoot, 'packages', servicio, 'src');
        if (!existsSync(src)) continue;
        for (const archivo of walkFiles(src, (nombre) => nombre.endsWith('.rs'))) {
          const fuente = readText(archivo);
          const sinApiCompartida = fuente.replace(/idempotencia_http::/g, '');
          if (/idempotencia_http\b/.test(sinApiCompartida)) {
            problemas.push(
              `${relative(repoRoot, archivo)}: acceso directo a idempotencia_http fuera del middleware compartido`,
            );
          }
        }
      }

      assert.deepEqual(
        problemas,
        [],
        `Cobertura del middleware de idempotencia HTTP:\n${problemas.join('\n')}`,
      );
    });

    test('R-DI-4: OpenAPI marca Idempotency-Key obligatoria solo en POST críticos', () => {
      const rutaContrato = join(repoRoot, CONTRATO);
      if (!existsSync(rutaContrato)) {
        assert.fail(`falta el contrato compartido ${CONTRATO}`);
      }
      const contrato = readJson(rutaContrato);
      const problemas = [];

      for (const servicio of SERVICIOS) {
        const fichero = join(repoRoot, 'docs', 'openapi', servicio, 'public.openapi.json');
        if (!existsSync(fichero)) {
          problemas.push(`${servicio}: falta ${relative(repoRoot, fichero)}`);
          continue;
        }
        const spec = readJson(fichero);
        const entrada = contrato[servicio] ?? {};
        const obligatorias = [...(entrada.requeridas ?? []), ...(entrada.delegadas ?? [])];

        for (const [ruta, operaciones] of Object.entries(spec.paths ?? {})) {
          for (const metodo of METODOS_MUTACION) {
            const operacion = operaciones[metodo];
            if (!operacion) continue;
            const clave = operacionClave(metodo, ruta);
            const parametro = parametroIdempotencia(operacion);
            if (!parametro) {
              problemas.push(`${servicio}: ${clave} no documenta Idempotency-Key`);
              continue;
            }
            const debeSerObligatoria = obligatorias.some((patron) =>
              coincidePatron(patron, metodo, ruta),
            );
            if (parametro.required !== debeSerObligatoria) {
              problemas.push(
                `${servicio}: ${clave} required=${parametro.required} (esperado ${debeSerObligatoria})`,
              );
            }
            if (
              parametro.schema?.type !== 'string' ||
              parametro.schema?.minLength !== 8 ||
              parametro.schema?.maxLength !== 255
            ) {
              problemas.push(
                `${servicio}: ${clave} schema de Idempotency-Key debe ser string[8..255]`,
              );
            }
          }
        }
      }

      // El contrato agregado es la copia publicada; debe reflejar la política.
      const agregado = join(repoRoot, 'docs', 'api', 'core-engine.openapi.json');
      if (!existsSync(agregado)) {
        problemas.push('falta docs/api/core-engine.openapi.json');
      } else {
        const documento = readJson(agregado);
        for (const servicio of SERVICIOS) {
          const entrada = contrato[servicio] ?? {};
          const obligatorias = [...(entrada.requeridas ?? []), ...(entrada.delegadas ?? [])];
          const spec = readJson(join(repoRoot, 'docs', 'openapi', servicio, 'public.openapi.json'));
          for (const [ruta, operaciones] of Object.entries(spec.paths ?? {})) {
            for (const metodo of METODOS_MUTACION) {
              if (!operaciones[metodo]) continue;
              const operacionAgregada = documento.paths?.[ruta]?.[metodo];
              if (!operacionAgregada) continue;
              const parametro = parametroIdempotencia(operacionAgregada);
              const debeSerObligatoria = obligatorias.some((patron) =>
                coincidePatron(patron, metodo, ruta),
              );
              if (!parametro || parametro.required !== debeSerObligatoria) {
                problemas.push(
                  `core-engine.openapi.json: ${operacionClave(metodo, ruta)} desalineada (${servicio})`,
                );
              }
            }
          }
        }
      }

      assert.deepEqual(
        problemas,
        [],
        `OpenAPI de idempotencia HTTP (R-DI-4):\n${problemas.join('\n')}`,
      );
    });

    test('R-DI-4: la documentación fija la política única sin contradicciones', () => {
      const adr = readText(join(repoRoot, 'docs/adr/0033-idempotencia-http.md'));
      const principios = readText(
        join(repoRoot, 'docs/architecture/01-principios-y-estilo.md'),
      );
      const regla = readText(join(repoRoot, 'docs/rules/data/01-integridad.md'));
      const problemas = [];

      if (!/obligatoria/i.test(adr) || !/opcional/i.test(adr)) {
        problemas.push('ADR-0033 debe distinguir POST críticos obligatorios del resto opcionales');
      }
      if (!/packages\/idempotencia-http/.test(adr)) {
        problemas.push('ADR-0033 debe referenciar el middleware compartido packages/idempotencia-http');
      }
      if (/Es opcional y opaca/i.test(adr)) {
        problemas.push('ADR-0033 conserva la política contradictoria "Es opcional y opaca"');
      }
      if (!/dinero, stock y liquidaciones/i.test(principios)) {
        problemas.push('principios debe alinear la política de idempotencia HTTP');
      }
      if (!/opcional en el resto/i.test(principios)) {
        problemas.push('principios debe indicar que la cabecera es opcional en el resto');
      }
      if (!/packages\/idempotencia-http/.test(regla)) {
        problemas.push('R-DI-4 debe referencia el middleware compartido');
      }

      assert.deepEqual(
        problemas,
        [],
        `Documentación de idempotencia HTTP (R-DI-4):\n${problemas.join('\n')}`,
      );
    });
  },
});
