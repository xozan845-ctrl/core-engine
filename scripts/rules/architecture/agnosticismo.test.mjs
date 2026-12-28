import { join } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readJson, readText, walkFiles } from '../../engine/lib/fs.mjs';

/**
 * Agnosticismo de rubro (ADR-0001, R-AR-5).
 *
 * El rubro es configuración (vertical + pack versionado + capacidades), no
 * código. Fuera de identity-service ningún módulo puede ramificar por vertical
 * o pack: solo puede exigir capacidades. Las verticales soportadas son una
 * allowlist explícita (ADR-0059: retail y flota) y no existe alta dinámica.
 */

const VERTICALES = ['retail', 'flota'];
const VERTICALES_RETIRADAS = ['farmacia', 'belleza', 'dental', 'tecnologia_reparacion'];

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
    (nombre) => nombre.endsWith('.rs'),
  ).filter((archivo) => {
    const rel = archivo.replace(`${repoRoot}/`, '');
    return (
      rel.includes('/src/') &&
      !rel.includes('/target/') &&
      !EXCLUIDOS.some((excluido) => rel.startsWith(excluido))
    );
  });
}

/** Quita módulos `#[cfg(test)]` inline para revisar solo código activo Rust. */
function codigoActivoRust(texto) {
  const lineas = texto.split('\n');
  const salida = [];
  for (const linea of lineas) {
    if (/^\s*#\[cfg\(test\)\]/.test(linea)) break;
    salida.push(linea);
  }
  return salida;
}

/** Quita comentarios Rust para que un ejemplo comentado no cuente como gating. */
function sinComentariosRust(codigo) {
  return codigo
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .split('\n')
    .filter((linea) => !/^\s*\/\//.test(linea))
    .join('\n');
}

function manifiestosDeServicios() {
  return walkFiles(
    join(repoRoot, 'packages'),
    (nombre) => nombre === 'service.json',
  )
    .map((archivo) => {
      const rel = archivo.replace(`${repoRoot}/`, '');
      const prefijo = `${rel.split('/').slice(0, 2).join('/')}/`;
      return { rel, prefijo, manifiesto: readJson(archivo) };
    })
    .sort((a, b) => a.rel.localeCompare(b.rel));
}

function serviciosDeFeature() {
  return manifiestosDeServicios().filter(
    ({ prefijo }) => !SERVICIOS_SIEMPRE_ACTIVOS.some((excluido) => prefijo === excluido),
  );
}

function codigoActivoDeServicio(prefijo) {
  return walkFiles(join(repoRoot, prefijo, 'src'), (nombre) => nombre.endsWith('.rs'))
    .map((archivo) => sinComentariosRust(codigoActivoRust(readText(archivo)).join('\n')))
    .join('\n');
}

const LLAMA_EXIGIR_CAPACIDAD = /\bexigir_capacidad(?:es)?\s*\(/;
const LLAMA_AUTORIZAR = /\bautorizar\s*\(/;
const REFERENCIA_CAPACIDAD = /\b(?:CAPACIDAD[A-Z0-9_]*|CAP_[A-Z0-9_]+)\b/;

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
      const faltantes = [];
      for (const { rel, prefijo, manifiesto } of serviciosDeFeature()) {
        const capacidades = manifiesto?.spec?.capabilities;
        if (
          !Array.isArray(capacidades) ||
          capacidades.length === 0 ||
          capacidades.some((codigo) => typeof codigo !== 'string' || codigo.trim() === '')
        ) {
          faltantes.push(`${rel}: spec.capabilities vacío o inválido`);
          continue;
        }
        const codigo = codigoActivoDeServicio(prefijo);
        const exigeCapacidad =
          LLAMA_EXIGIR_CAPACIDAD.test(codigo) ||
          (LLAMA_AUTORIZAR.test(codigo) && REFERENCIA_CAPACIDAD.test(codigo));
        if (!exigeCapacidad) {
          faltantes.push(`${rel}: sin llamada de autorización por capacidad en Rust activo`);
          continue;
        }
        if (!capacidades.some((codigoCapacidad) => codigo.includes(`"${codigoCapacidad}"`))) {
          faltantes.push(
            `${rel}: ninguna capacidad declarada en service.json aparece en el código Rust activo`,
          );
        }
      }
      assert.deepEqual(
        faltantes,
        [],
        `Servicios de feature sin gating por capacidades (R-AR-5):\n${faltantes.join('\n')}`,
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
        'inventario_lotes',
        'registros',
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

    test('ADR-0059: no hay verticales retiradas en código Rust activo', () => {
      const retiradas = new RegExp(`['"\`](?:${VERTICALES_RETIRADAS.join('|')})['"\`]`);
      const violaciones = [];
      for (const archivo of walkFiles(join(repoRoot, 'packages'), (nombre) => nombre.endsWith('.rs'))) {
        const rel = archivo.replace(`${repoRoot}/`, '');
        if (!rel.includes('/src/') || rel.includes('/target/')) continue;
        codigoActivoRust(readText(archivo)).forEach((linea, indice) => {
          if (!esComentario(linea) && retiradas.test(linea)) {
            violaciones.push(`${rel}:${indice + 1}: ${linea.trim()}`);
          }
        });
      }
      assert.deepEqual(
        violaciones,
        [],
        `Las verticales retiradas no deben aparecer en código activo (ADR-0059):\n${violaciones.join('\n')}`,
      );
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
      assert.match(builder, /exigir_roles\(&\["super_admin", "platform_admin"\]/, 'el alta de packs debe ser administrativa');
    });
  },
});
