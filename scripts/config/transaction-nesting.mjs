/**
 * Detector estático de adquisiciones anidadas de conexiones PostgreSQL.
 *
 * Un método que ya mantiene una `sqlx::Transaction` no puede pedir otra
 * conexión al pool (directamente con `transaccion*`/`pool()`, con un parámetro
 * de transacción, o llamando a un helper que abre su propia transacción):
 * con `DATABASE_POOL_MAX=4`, N transacciones que esperan una conexión extra
 * agotan el pool y quedan bloqueadas hasta el `acquire_timeout`.
 *
 * El análisis es deliberadamente conservador y trabaja sobre el código fuente
 * Rust sin `#[cfg(test)]`: empareja llaves, sigue variables de transacción
 * (`let tx = ...transaccion*()...;` hasta `commit`/`rollback`) y cruza llamadas
 * con métodos/funciones del mismo servicio que abren una transacción propia.
 */

const RE_ADQUISICION = /\.\s*(?:transaccion|transaccion_servicio|transaccion_publica)\s*\(|\.\s*pool\s*\(\s*\)/g;
const RE_ADQUISICION_SIMPLE =
  /\.\s*(?:transaccion|transaccion_servicio|transaccion_publica)\s*\(|\.\s*pool\s*\(\s*\)/;
const RE_PARAM_TX = /([A-Za-z_][A-Za-z0-9_]*)\s*:\s*&\s*mut\s+(?:sqlx::)?Transaction\b/g;
const RE_LET_TX =
  /let\s+(?:mut\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*=\s*[^;{}]*?\.\s*(?:transaccion|transaccion_servicio|transaccion_publica)\s*\(/g;

function posicionLinea(texto, indice) {
  let linea = 1;
  for (let i = 0; i < indice && i < texto.length; i += 1) {
    if (texto[i] === '\n') linea += 1;
  }
  return linea;
}

/**
 * Sustituye comentarios y literales por espacios conservando saltos de línea y
 * posiciones (para que las líneas reportadas coincidan con el fuente original).
 */
export function limpiarRust(texto) {
  const chars = [...texto];
  const reemplazar = (desde, hasta) => {
    for (let i = desde; i < hasta && i < chars.length; i += 1) {
      if (chars[i] !== '\n') chars[i] = ' ';
    }
  };
  let i = 0;
  while (i < texto.length) {
    if (texto.startsWith('//', i)) {
      const fin = texto.indexOf('\n', i);
      const hasta = fin === -1 ? texto.length : fin;
      reemplazar(i, hasta);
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
          j += 1;
        }
      }
      reemplazar(i, j);
      i = j;
      continue;
    }
    // Raw strings: r"..." / r#"..."# / br#"..."#
    const raw = /^(?:b?r)(#*)"/.exec(texto.slice(i));
    if (raw && (i === 0 || !/[A-Za-z0-9_]/.test(texto[i - 1]))) {
      const cierre = `"${raw[1]}`;
      const inicioContenido = i + raw[0].length;
      const fin = texto.indexOf(cierre, inicioContenido);
      const hasta = fin === -1 ? texto.length : fin + cierre.length;
      reemplazar(i, hasta);
      i = hasta;
      continue;
    }
    if (texto[i] === '"') {
      let j = i + 1;
      while (j < texto.length) {
        if (texto[j] === '\\') {
          j += 2;
          continue;
        }
        if (texto[j] === '"') {
          j += 1;
          break;
        }
        j += 1;
      }
      reemplazar(i, j);
      i = j;
      continue;
    }
    if (texto[i] === "'" && /^'([^'\\]|\\.)'/.test(texto.slice(i, i + 8))) {
      reemplazar(i, i + 3);
      i += 3;
      continue;
    }
    i += 1;
  }
  return chars.join('');
}

function cuerpoDeLlaves(texto, inicioLlave) {
  let profundidad = 0;
  for (let i = inicioLlave; i < texto.length; i += 1) {
    if (texto[i] === '{') profundidad += 1;
    else if (texto[i] === '}') {
      profundidad -= 1;
      if (profundidad === 0) return i + 1;
    }
  }
  return -1;
}

function funcionesRust(texto) {
  const limpio = limpiarRust(texto);
  const produccion = limpio.split('#[cfg(test)]')[0];
  const funciones = [];
  const regex = /\bfn\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?:<[^>{}]*>)?\s*\(/g;
  let match;
  while ((match = regex.exec(produccion)) !== null) {
    let i = match.index + match[0].length;
    let parentesis = 1;
    while (i < produccion.length && parentesis > 0) {
      if (produccion[i] === '(') parentesis += 1;
      else if (produccion[i] === ')') parentesis -= 1;
      i += 1;
    }
    let llave = produccion.indexOf('{', i);
    if (llave === -1) continue;
    const entre = produccion.slice(i, llave);
    if (entre.includes(';')) continue; // declaración de trait sin cuerpo
    const fin = cuerpoDeLlaves(produccion, llave);
    if (fin === -1) continue;
    funciones.push({
      nombre: match[1],
      cabecera: produccion.slice(match.index, llave),
      cuerpo: produccion.slice(llave, fin),
      inicioCuerpo: llave,
      lineaBase: posicionLinea(produccion, llave),
    });
    regex.lastIndex = fin;
  }
  return funciones;
}

function llamadasRiesgo(cuerpo, nombresRiesgo) {
  const encontradas = [];
  const metodos = /\.\s*([A-Za-z_][A-Za-z0-9_]*)\s*\(/g;
  let match;
  while ((match = metodos.exec(cuerpo)) !== null) {
    if (nombresRiesgo.has(match[1])) {
      encontradas.push({ nombre: match[1], indice: match.index });
    }
  }
  const libres = /(?<![.\w:])([A-Za-z_][A-Za-z0-9_]*)\s*\(/g;
  while ((match = libres.exec(cuerpo)) !== null) {
    if (nombresRiesgo.has(match[1])) {
      encontradas.push({ nombre: match[1], indice: match.index });
    }
  }
  return encontradas;
}

function tramosActivos(funcion) {
  const tramos = [];
  let match;
  RE_PARAM_TX.lastIndex = 0;
  while ((match = RE_PARAM_TX.exec(funcion.cabecera)) !== null) {
    tramos.push({ variable: match[1], desde: 0, hasta: funcion.cuerpo.length });
  }
  RE_LET_TX.lastIndex = 0;
  while ((match = RE_LET_TX.exec(funcion.cuerpo)) !== null) {
    const variable = match[1];
    const puntoYComa = funcion.cuerpo.indexOf(';', match.index + match[0].length);
    const desde = puntoYComa === -1 ? match.index + match[0].length : puntoYComa + 1;
    const cierre = new RegExp(
      `\\b${variable}\\s*\\.\\s*(?:commit|rollback)\\s*\\(`,
      'g',
    );
    cierre.lastIndex = desde;
    const cierreMatch = cierre.exec(funcion.cuerpo);
    tramos.push({
      variable,
      desde,
      hasta: cierreMatch ? cierreMatch.index : funcion.cuerpo.length,
    });
  }
  return tramos;
}

/**
 * Devuelve las adquisiciones anidadas encontradas en un fuente Rust.
 * @param {string} fuente
 * @param {string} archivo
 * @returns {{archivo:string, funcion:string, linea:number, variable:string, llamada:string, detalle:string}[]}
 */
export function buscarTransaccionesAnidadas(fuente, archivo = '<memoria>') {
  const funciones = funcionesRust(fuente);
  const nombresRiesgo = new Set(
    funciones
      .filter(
        (funcion) =>
          RE_ADQUISICION_SIMPLE.test(funcion.cuerpo) &&
          !/&\s*mut\s+(?:sqlx::)?Transaction\b/.test(funcion.cabecera),
      )
      .map((funcion) => funcion.nombre),
  );

  const problemas = [];
  for (const funcion of funciones) {
    for (const tramo of tramosActivos(funcion)) {
      const chunk = funcion.cuerpo.slice(tramo.desde, tramo.hasta);
      const lineaDe = (indice) =>
        funcion.lineaBase + posicionLinea(funcion.cuerpo, tramo.desde + indice) - 1;
      RE_ADQUISICION.lastIndex = 0;
      let adquisicion;
      while ((adquisicion = RE_ADQUISICION.exec(chunk)) !== null) {
        problemas.push({
          archivo,
          funcion: funcion.nombre,
          linea: lineaDe(adquisicion.index),
          variable: tramo.variable,
          llamada: 'transaccion/pool',
          detalle: 'abre otra conexión del pool dentro de una transacción activa',
        });
      }
      for (const llamada of llamadasRiesgo(chunk, nombresRiesgo)) {
        problemas.push({
          archivo,
          funcion: funcion.nombre,
          linea: lineaDe(llamada.indice),
          variable: tramo.variable,
          llamada: llamada.nombre,
          detalle: `llama a ${llamada.nombre}() que abre una transacción/conexión propia`,
        });
      }
    }
  }
  return problemas;
}
