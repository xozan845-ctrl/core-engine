import { join } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readText, walkFiles } from '../../engine/lib/fs.mjs';

/**
 * Agnosticismo de rubro (ADR-0001, R-AR-5).
 *
 * El rubro es configuración (vertical + pack versionado + capacidades), no
 * código. Fuera de identity-service ningún módulo puede ramificar por vertical
 * o pack: solo puede exigir capacidades. Y los rubros nuevos se crean por API
 * (pack builder), no con un despliegue.
 */

const VERTICALES = ['retail', 'farmacia', 'belleza', 'dental', 'flota'];

/** Carpetas que sí conocen el modelo de verticales/packs. */
const EXCLUIDOS = ['packages/identity-service/'];

/**
 * Servicios siempre activos: no representan una capacidad de negocio
 * opcional. identity configura, gateway autentica/enruta, storage guarda
 * objetos y notifications entrega mensajes.
 */
const SERVICIOS_SIEMPRE_ACTIVOS = [
  'packages/identity-service/',
  'packages/api-gateway/',
  'packages/storage-service/',
  'packages/notifications-service/',
];

/**
 * Controladores transversales que no exponen una capacidad de negocio:
 * superficie interna (ClaveInternaGuard), carrito del comprador, tienda
 * publica y perfil fiscal del vendedor.
 */
const CONTROLADORES_TRANSVERSALES = [
  'packages/orders-service/src/pedidos/carrito/carrito.controller.ts',
  'packages/orders-service/src/pedidos/interno.controller.ts',
  'packages/stores-service/src/internal/internal.controller.ts',
  'packages/stores-service/src/tiendas/tiendas.controller.ts',
];

const RE_BRANCH = /(?:vertical_id|verticalId|vertical|pack_codigo|packCodigo)\s*(?:===|!==|==|!=)\s*['"`]/;
const RE_SWITCH = /switch\s*\([^)]*(?:vertical|pack)[^)]*\)/i;
const RE_CASE = new RegExp(`case\\s+['"\`](?:pack_)?(?:${VERTICALES.join('|')})['"\`]`);
const RE_LITERAL = new RegExp(`['"\`](?:pack_)?(?:${VERTICALES.join('|')})['"\`]`);

function esComentario(linea) {
  return /^\s*(\/\/|\*|\/\*)/.test(linea);
}

function archivosDePaquetes() {
  return walkFiles(
    join(repoRoot, 'packages'),
    (nombre) =>
      nombre.endsWith('.ts') &&
      !nombre.endsWith('.spec.ts') &&
      !nombre.endsWith('.test.ts'),
  ).filter((archivo) => {
    const rel = archivo.replace(`${repoRoot}/`, '');
    return !EXCLUIDOS.some((excluido) => rel.startsWith(excluido));
  });
}

export default defineSuite({
  id: 'architecture-agnosticismo',
  area: 'microservices',
  rules: ['R-AR-5'],
  mode: 'repo',
  run: ({ test, assert }) => {
    test('ADR-0001: fuera de identity no se ramifica por vertical ni por pack', () => {
      const violaciones = [];
      for (const archivo of archivosDePaquetes()) {
        const rel = archivo.replace(`${repoRoot}/`, '');
        readText(archivo)
          .split('\n')
          .forEach((linea, indice) => {
            if (esComentario(linea)) return;
            if (RE_BRANCH.test(linea) || RE_SWITCH.test(linea) || RE_CASE.test(linea)) {
              violaciones.push(`${rel}:${indice + 1}: ${linea.trim()}`);
            }
          });
      }
      assert.deepEqual(
        violaciones,
        [],
        `El rubro debe resolverse por capacidades (ADR-0001), no por vertical/pack:\n${violaciones.join('\n')}`,
      );
    });

    test('ADR-0001: los códigos de rubro solo viven en identity y migraciones', () => {
      const violaciones = [];
      for (const archivo of archivosDePaquetes()) {
        const rel = archivo.replace(`${repoRoot}/`, '');
        readText(archivo)
          .split('\n')
          .forEach((linea, indice) => {
            if (esComentario(linea)) return;
            if (RE_LITERAL.test(linea)) {
              violaciones.push(`${rel}:${indice + 1}: ${linea.trim()}`);
            }
          });
      }
      assert.deepEqual(
        violaciones,
        [],
        `Los códigos de vertical/pack no deben codificarse fuera de identity:\n${violaciones.join('\n')}`,
      );
    });

    test('R-AR-5: los servicios de feature exigen capacidades, no rubro', () => {
      const faltantes = walkFiles(
        join(repoRoot, 'packages'),
        (nombre) => nombre.endsWith('.controller.ts') && !nombre.endsWith('.spec.ts'),
      )
        .map((archivo) => archivo.replace(`${repoRoot}/`, ''))
        .filter(
          (rel) =>
            !SERVICIOS_SIEMPRE_ACTIVOS.some((prefijo) => rel.startsWith(prefijo)) &&
            !CONTROLADORES_TRANSVERSALES.includes(rel),
        )
        .filter((rel) => !readText(join(repoRoot, rel)).includes('@RequiereCapacidades('));
      assert.deepEqual(
        faltantes,
        [],
        `Controladores sin @RequiereCapacidades (R-AR-5):\n${faltantes.join('\n')}`,
      );
    });

    test('R-AR-5: las capacidades base viven en las migraciones', () => {
      const migraciones = walkFiles(
        join(repoRoot, 'infra/db/init'),
        (nombre) => nombre.endsWith('.sql'),
      )
        .map((archivo) => readText(archivo))
        .join('\n');
      for (const codigo of [
        'catalogo_items',
        'registros',
        'historia_clinica',
        'recetas',
        'operacion_campo',
      ]) {
        assert.ok(
          migraciones.includes(`'${codigo}'`),
          `capacidad sin migración que la registre: ${codigo}`,
        );
      }
    });

    test('R-AR-5: el pack builder mantiene vertical y pack sincronizados', () => {
      const packs = walkFiles(
        join(repoRoot, 'packages/identity-service/src/dominio/packs'),
        (name) => name.endsWith('.rs'),
      )
        .map((file) => readText(file))
        .join('\n');
      assert.doesNotMatch(
        packs,
        /INSERT INTO identity\.vertical_capacidades/,
        'crear un pack no debe promover capacidades al catálogo de la vertical (ADR-0057)',
      );
      assert.match(
        packs,
        /FROM identity\.vertical_capacidades/,
        'el pack builder debe validar que la capacidad ya exista en la vertical',
      );
      assert.match(
        packs,
        /CAPACIDAD_NO_DISPONIBLE/,
        'una capacidad fuera de la vertical debe rechazarse con CAPACIDAD_NO_DISPONIBLE',
      );
      assert.match(
        packs,
        /FROM identity\.modelos_operacion/,
        'la vertical debe validar su modelo de operación contra el catálogo',
      );
    });

    test('R-AR-5: el alta de empresa exige vertical y pack explícitos', () => {
      const controller = readText(
        join(repoRoot, 'packages/identity-service/src/http/empresas.rs'),
      );
      const inicio = controller.indexOf('const CREAR');
      const fin = controller.indexOf('const PACK');
      const dto = inicio >= 0 && fin > inicio ? controller.slice(inicio, fin) : '';
      assert.ok(dto, 'no se encontró el esquema de creación de empresa');
      assert.match(dto, /campo\(\s*"vertical_id",\s*true/, 'vertical_id debe ser obligatorio');
      assert.match(dto, /campo\(\s*"pack_codigo",\s*true/, 'pack_codigo debe ser obligatorio');
    });

    test('ADR-0059: el alcance de verticales es una allowlist explícita y sin alta dinámica', () => {
      const verticales = readText(
        join(repoRoot, 'packages/identity-service/src/dominio/verticales.rs'),
      );
      assert.match(
        verticales,
        /VERTICALES_SOPORTADAS[^=]*=\s*&\["retail",\s*"flota"\]/,
        'la allowlist debe contener solo retail y flota (ADR-0059)',
      );
      const builder = readText(
        join(repoRoot, 'packages/identity-service/src/http/packs.rs'),
      );
      assert.doesNotMatch(
        builder,
        /pub async fn crear_vertical/,
        'POST /packs/verticales debe estar retirado (ADR-0059)',
      );
      assert.match(builder, /pub async fn crear_modelo/, 'falta POST /packs/modelos-operacion');
      assert.match(builder, /pub async fn crear\(/, 'falta POST /packs');
      assert.match(builder, /capacidades/, 'el pack no acepta capacidades arbitrarias');
      assert.match(builder, /exigir_roles\(&\["super_admin", "admin"\]/, 'el alta de packs debe ser administrativa');
    });
  },
});
