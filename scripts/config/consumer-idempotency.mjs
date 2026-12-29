/**
 * Detector estático de idempotencia transaccional de consumidores (R-DI-4).
 *
 * Regla: el `event_id` se reclama al inicio de la misma transacción del efecto
 * con `INSERT INTO <schema>.eventos_procesados ... ON CONFLICT (event_id)
 * DO NOTHING RETURNING event_id`. Si no inserta, la entrega es duplicada y se
 * confirma sin efecto; si inserta, el efecto y el claim se confirman juntos.
 * Se prohíbe el SELECT previo, marcar en otra transacción y usar
 * `transaccion()` (contexto de usuario) en lugar de `transaccion_servicio()`.
 */

function quitarComentariosRust(texto) {
  const chars = [...texto];
  let i = 0;
  while (i < texto.length) {
    if (texto.startsWith('//', i)) {
      const fin = texto.indexOf('\n', i);
      const hasta = fin === -1 ? texto.length : fin;
      for (let j = i; j < hasta; j += 1) chars[j] = ' ';
      i = hasta;
      continue;
    }
    if (texto.startsWith('/*', i)) {
      let nivel = 1;
      let j = i + 2;
      while (j < texto.length && nivel > 0) {
        if (texto.startsWith('/*', j)) {
          nivel += 1;
          j += 2;
        } else if (texto.startsWith('*/', j)) {
          nivel -= 1;
          j += 2;
        } else {
          if (texto[j] !== '\n') chars[j] = ' ';
          j += 1;
        }
      }
      for (let k = i; k < j; k += 1) if (chars[k] !== '\n') chars[k] = ' ';
      i = j;
      continue;
    }
    const raw = /^(?:b?r)(#*)"/.exec(texto.slice(i));
    if (raw && (i === 0 || !/[A-Za-z0-9_]/.test(texto[i - 1]))) {
      const cierre = `"${raw[1]}`;
      const fin = texto.indexOf(cierre, i + raw[0].length);
      i = fin === -1 ? texto.length : fin + cierre.length;
      continue;
    }
    if (texto[i] === '"') {
      i += 1;
      while (i < texto.length) {
        if (texto[i] === '\\') {
          i += 2;
          continue;
        }
        if (texto[i] === '"') {
          i += 1;
          break;
        }
        i += 1;
      }
      continue;
    }
    i += 1;
  }
  return chars.join('');
}

function produccion(texto) {
  return quitarComentariosRust(texto).split('#[cfg(test)]')[0];
}

function lineaDe(texto, indice) {
  let linea = 1;
  for (let i = 0; i < indice && i < texto.length; i += 1) {
    if (texto[i] === '\n') linea += 1;
  }
  return linea;
}

/**
 * Verifica que todo INSERT en `<schema>.eventos_procesados` sea un claim
 * atómico con `ON CONFLICT (event_id) DO NOTHING RETURNING event_id`.
 */
export function auditarInsertsEventosProcesados(fuente, archivo = '<memoria>') {
  const limpio = produccion(fuente);
  const regex = /INSERT\s+INTO\s+([a-z_][a-z0-9_]*)\.eventos_procesados\b/gi;
  const problemas = [];
  let match;
  while ((match = regex.exec(limpio)) !== null) {
    const ventana = limpio.slice(match.index, match.index + 600);
    const tieneConflicto = /ON\s+CONFLICT\s*\(\s*event_id\s*\)\s+DO\s+NOTHING/i.test(ventana);
    const tieneReturning = /RETURNING\s+event_id/i.test(ventana);
    if (!tieneConflicto || !tieneReturning) {
      problemas.push({
        archivo,
        linea: lineaDe(limpio, match.index),
        detalle: `INSERT en ${match[1]}.eventos_procesados sin ON CONFLICT (event_id) DO NOTHING RETURNING event_id`,
      });
    }
  }
  return problemas;
}

/**
 * Audita un archivo de consumidor y sus helpers de claim permitidos.
 */
export function auditarConsumidor({
  fuente,
  archivo = '<memoria>',
  schema,
  fuentesClaim = [],
}) {
  const prod = produccion(fuente);
  const problemas = [];
  if (!/\.transaccion_servicio\s*\(\s*\)/.test(prod)) {
    problemas.push(
      `${archivo}: no abre la transacción con contexto de servicio explícito (transaccion_servicio())`,
    );
  }
  if (/\.transaccion\s*\(/.test(prod)) {
    problemas.push(`${archivo}: usa transaccion() de usuario; un consumidor debe usar transaccion_servicio()`);
  }
  if (new RegExp(`SELECT\\s+1\\s+FROM\\s+${schema}\\.eventos_procesados`, 'i').test(prod)) {
    problemas.push(`${archivo}: precheck SELECT 1 en ${schema}.eventos_procesados fuera del claim atómico`);
  }
  if (/\b(?:ya_procesado|marcar_procesado)\b/.test(prod)) {
    problemas.push(`${archivo}: conserva helpers no atómicos ya_procesado/marcar_procesado`);
  }
  const claimRegex = new RegExp(
    `INSERT\\s+INTO\\s+${schema}\\.eventos_procesados\\b[\\s\\S]{0,500}?ON\\s+CONFLICT\\s*\\(\\s*event_id\\s*\\)\\s+DO\\s+NOTHING[\\s\\S]{0,160}?RETURNING\\s+event_id`,
    'i',
  );
  const fuentes = [prod, ...fuentesClaim.map(produccion)];
  if (!fuentes.some((texto) => claimRegex.test(texto))) {
    problemas.push(
      `${archivo}: no reclama ${schema}.eventos_procesados con INSERT ... ON CONFLICT (event_id) DO NOTHING RETURNING event_id`,
    );
  }
  if (!/reclamar(?:_[a-z_]+)?\s*\(/i.test(prod)) {
    problemas.push(`${archivo}: no llama a un helper de reclamo de event_id en la transacción del efecto`);
  }
  return problemas;
}
