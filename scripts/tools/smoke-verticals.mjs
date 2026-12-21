/**
 * E2E multi-vertical (G-6): retail y flota contra el stack real (ADR-0059).
 *
 * Requiere el ecosistema levantado. Uso:
 *   BASE_URL=http://localhost:8080 npm run demo:verticals
 */

const BASE = process.env.BASE_URL ?? 'http://localhost:8080';
const ADMIN_EMAIL = process.env.ADMIN_EMAIL ?? 'admin@core-engine.test';
const ADMIN_PASSWORD = process.env.ADMIN_PASSWORD ?? 'Fuego-Laguna-2026!';
const REQUEST_TIMEOUT_MS = Number(process.env.SMOKE_REQUEST_TIMEOUT_MS ?? 10_000);

let pasos = 0;
let fallidas = 0;

function paso(nombre) {
  pasos += 1;
  process.stdout.write(`\n[${String(pasos).padStart(2, '0')}] ${nombre} ... `);
}

function ok(detalle = '') {
  console.log(`OK ${detalle}`);
}

function fail(detalle = '') {
  fallidas += 1;
  console.log(`FAIL ${detalle}`);
}

function desenvolver(json) {
  if (json && typeof json === 'object' && 'data' in json && 'meta' in json) return json.data;
  return json;
}

function sufijo() {
  return `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

async function api(metodo, ruta, cuerpo, token) {
  const res = await fetch(`${BASE}${ruta}`, {
    method: metodo,
    headers: {
      'content-type': 'application/json',
      ...(token ? { authorization: `Bearer ${token}` } : {}),
    },
    body: cuerpo ? JSON.stringify(cuerpo) : undefined,
    signal: globalThis.AbortSignal.timeout(REQUEST_TIMEOUT_MS),
  });
  const texto = await res.text();
  let json;
  try {
    json = texto ? JSON.parse(texto) : null;
  } catch {
    json = texto;
  }
  return { status: res.status, json: desenvolver(json) };
}

async function crearEmpresario(suf, nombre, correo, contrasena) {
  const creado = await api('POST', '/api/v2/auth/registro', {
    nombre,
    correo,
    contrasena,
    rol: 'empresario',
  });
  if (creado.status !== 201 || !creado.json?.access_token) {
    throw new Error(`registro ${correo} → ${creado.status} ${JSON.stringify(creado.json)}`);
  }
  return creado.json.access_token;
}

async function crearEmpresa(nombre, vertical, pack, slug, token) {
  const creada = await api('POST', '/api/v2/empresas', {
    nombre,
    slug,
    vertical_id: vertical,
    pack_codigo: pack,
  }, token);
  if (creada.status !== 201) {
    throw new Error(`crear empresa ${vertical} → ${creada.status} ${JSON.stringify(creada.json)}`);
  }
  return creada.json;
}

async function main() {
  paso('Readiness del ecosistema');
  const ready = await api('GET', '/ready');
  if (ready.status !== 200 || ready.json?.status !== 'ok') {
    fail(`readiness=${ready.status}`);
    process.exit(1);
  }
  ok();

  const suf = sufijo();
  const contrasena = 'Fuego-Laguna-2026!';

  // ── Retail ────────────────────────────────────────────────────────────
  paso('Retail: alta de empresario y tenant desde pack_retail_ecommerce');
  const correoRetail = `retail.${suf}@core-engine.test`;
  let tokenRetail = await crearEmpresario(suf, 'Empresario Retail', correoRetail, contrasena);
  const empresaRetail = await crearEmpresa(
    `Tienda E2E ${suf}`,
    'retail',
    'pack_retail_ecommerce',
    `retail-e2e-${suf}`,
    tokenRetail,
  );
  tokenRetail = (await api('POST', '/api/v2/auth/login', {
    correo: correoRetail,
    contrasena,
  })).json.access_token;
  ok(`empresa=${empresaRetail.id} v=${empresaRetail.pack_version}`);

  paso('Retail: manifiesto con catálogo e inventario activos');
  const manifiesto = await api(
    'GET',
    `/api/v2/empresas/${empresaRetail.id}/features`,
    null,
    tokenRetail,
  );
  if (manifiesto.status !== 200) {
    throw new Error(`manifiesto → ${manifiesto.status} ${JSON.stringify(manifiesto.json)}`);
  }
  const features = manifiesto.json?.features ?? [];
  if (!features.includes('catalogo.items') || !features.includes('inventario.stock')) {
    throw new Error(`manifiesto retail incompleto: ${JSON.stringify(features)}`);
  }
  ok(`pack=${manifiesto.json?.pack?.codigo ?? 'pack_retail_ecommerce'}`);

  // ── Alcance soportado (ADR-0059) ──────────────────────────────────────
  paso('Alcance: GET /packs/verticales solo devuelve retail y flota');
  const verticales = await api('GET', '/api/v2/packs/verticales', null, tokenRetail);
  if (verticales.status !== 200) {
    throw new Error(`verticales → ${verticales.status} ${JSON.stringify(verticales.json)}`);
  }
  const codigos = (Array.isArray(verticales.json) ? verticales.json : [])
    .map((vertical) => vertical.codigo)
    .sort();
  if (codigos.join(',') !== 'flota,retail') {
    throw new Error(`verticales inesperadas: ${JSON.stringify(codigos)}`);
  }
  ok(codigos.join(','));

  paso('Alcance: alta de empresa con farmacia/pack_farmacia se rechaza');
  const rechazoEmpresa = await api(
    'POST',
    '/api/v2/empresas',
    {
      nombre: `No soportada ${suf}`,
      slug: `no-soportada-${suf}`,
      vertical_id: 'farmacia',
      pack_codigo: 'pack_farmacia',
    },
    tokenRetail,
  );
  if (
    rechazoEmpresa.status !== 400 ||
    rechazoEmpresa.json?.codigo !== 'VERTICAL_NO_SOPORTADA'
  ) {
    throw new Error(
      `empresa no soportada → ${rechazoEmpresa.status} ${JSON.stringify(rechazoEmpresa.json)}`,
    );
  }
  ok();

  paso('Alcance: POST /packs/verticales no crea verticales');
  const loginAdmin = await api('POST', '/api/v2/auth/login', {
    correo: ADMIN_EMAIL,
    contrasena: ADMIN_PASSWORD,
  });
  if (loginAdmin.status !== 200 || !loginAdmin.json?.access_token) {
    throw new Error(`login admin → ${loginAdmin.status} ${JSON.stringify(loginAdmin.json)}`);
  }
  const rechazoVertical = await api(
    'POST',
    '/api/v2/packs/verticales',
    {
      codigo: `vert_${suf}`,
      nombre: 'Vertical E2E',
      modelo_operacion: 'comercio',
    },
    loginAdmin.json.access_token,
  );
  if (rechazoVertical.status < 400 || rechazoVertical.status >= 500) {
    throw new Error(
      `POST /packs/verticales debe fallar → ${rechazoVertical.status} ${JSON.stringify(rechazoVertical.json)}`,
    );
  }
  ok();

  // ── Flota ──────────────────────────────────────────────────────────────
  paso('Flota: alta de empresario y tenant desde pack_flota');
  const correoFlota = `flota.${suf}@core-engine.test`;
  let tokenFlota = await crearEmpresario(suf, 'Empresario Flota', correoFlota, contrasena);
  const empresaFlota = await crearEmpresa(
    `Flota E2E ${suf}`,
    'flota',
    'pack_flota',
    `flota-e2e-${suf}`,
    tokenFlota,
  );
  tokenFlota = (await api('POST', '/api/v2/auth/login', {
    correo: correoFlota,
    contrasena,
  })).json.access_token;
  ok(`empresa=${empresaFlota.id} v=${empresaFlota.pack_version}`);

  paso('Flota: vehículo, ruta y parada');
  const vehiculo = await api('POST', '/api/v2/field/vehiculos', {
    placa: `E2E-${suf.slice(-6).toUpperCase()}`,
    tipo: 'camioneta',
    marca: 'Toyota',
    modelo: 'Hilux',
    anio: 2026,
  }, tokenFlota);
  if (vehiculo.status !== 201) throw new Error(`vehiculo → ${vehiculo.status} ${JSON.stringify(vehiculo.json)}`);

  const ruta = await api('POST', '/api/v2/field/rutas', {
    nombre: `Ruta E2E ${suf}`,
    descripcion: 'Reparto E2E',
    vehiculoAsignadoId: vehiculo.json.id,
  }, tokenFlota);
  if (ruta.status !== 201) throw new Error(`ruta → ${ruta.status} ${JSON.stringify(ruta.json)}`);

  const parada = await api('POST', `/api/v2/field/rutas/${ruta.json.id}/paradas`, {
    nombre: `Parada E2E ${suf}`,
    direccion: 'Managua',
    lat: 12.1364,
    lng: -86.2514,
    orden: 1,
  }, tokenFlota);
  if (parada.status !== 201) throw new Error(`parada → ${parada.status} ${JSON.stringify(parada.json)}`);
  ok(`ruta=${ruta.json.id}`);

  console.log(`\n${pasos - fallidas}/${pasos} pasos OK`);
  if (fallidas > 0) process.exit(1);
}

main().catch((error) => {
  console.error(`\nFAIL ${error.message}`);
  process.exit(1);
});
