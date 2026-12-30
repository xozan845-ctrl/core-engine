/**
 * Core Engine · Core Engine
 * Demo del flujo real (entregable cap. 7.1): alta de empresa y vendedor
 * (ADR-25), producto, oferta, compra, descuento de stock, orden, comisión y
 * liquidación.
 *
 * Requiere el ecosistema levantado: docker compose -f docker-compose.dev.yml up -d --build
 * Uso: npm run demo  (o `node scripts/cli.mjs smoke`)
 */

import { randomUUID } from 'node:crypto';
import { corteLiquidacionesValido } from './smoke-contract.mjs';

const BASE = process.env.BASE_URL ?? 'http://localhost:8080';
const ADMIN_EMAIL = process.env.ADMIN_EMAIL ?? 'admin@core-engine.test';
const ADMIN_PASSWORD = process.env.ADMIN_PASSWORD ?? 'Fuego-Laguna-2026!';
const FIELD_TENANT_ID = process.env.PLATFORM_LOGISTICS_TENANT_ID ?? '00000000-0000-4000-8000-000000000001';
const REQUEST_TIMEOUT_MS = Number(process.env.SMOKE_REQUEST_TIMEOUT_MS ?? 10_000);
const WAIT_TIMEOUT_MS = Number(process.env.SMOKE_WAIT_TIMEOUT_MS ?? 30_000);
const MAILPIT_URL = (process.env.MAILPIT_URL ?? '').replace(/\/+$/, '');

for (const [nombre, valor] of [
  ['SMOKE_REQUEST_TIMEOUT_MS', REQUEST_TIMEOUT_MS],
  ['SMOKE_WAIT_TIMEOUT_MS', WAIT_TIMEOUT_MS],
]) {
  if (!Number.isInteger(valor) || valor < 1) {
    throw new Error(`${nombre} debe ser un entero positivo`);
  }
}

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

/** Desenvuelve `{data,meta}` (R-C-1) sin alterar respuestas de servicios aún no migrados. */
function desenvolver(json) {
  if (
    json &&
    typeof json === 'object' &&
    !Array.isArray(json) &&
    Object.prototype.hasOwnProperty.call(json, 'data') &&
    json.meta &&
    typeof json.meta === 'object'
  ) {
    return json.data;
  }
  return json;
}

async function api(metodo, ruta, cuerpo, token, opciones = {}) {
  const intentos = metodo === 'GET' ? 2 : 1;
  for (let intento = 0; intento < intentos; intento += 1) {
    try {
      const res = await fetch(`${BASE}${ruta}`, {
        method: metodo,
        headers: {
          'content-type': 'application/json',
          ...(token ? { authorization: `Bearer ${token}` } : {}),
          ...(metodo === 'POST'
            ? { 'idempotency-key': opciones.idempotencyKey ?? randomUUID() }
            : {}),
        },
        body: cuerpo ? JSON.stringify(cuerpo) : undefined,
        redirect: opciones.redirect ?? 'follow',
        signal: globalThis.AbortSignal.timeout(REQUEST_TIMEOUT_MS),
      });
      const texto = await res.text();
      let json;
      try {
        json = texto ? JSON.parse(texto) : null;
      } catch {
        json = texto;
      }
      return {
        status: res.status,
        json: desenvolver(json),
        location: res.headers.get('location') ?? undefined,
      };
    } catch (error) {
      if (intento === intentos - 1) {
        throw new Error(`${metodo} ${ruta}: sin respuesta tras ${intentos} intento(s) de ${REQUEST_TIMEOUT_MS} ms`, { cause: error });
      }
    }
  }
}

/**
 * Publica una oferta en la tienda del vendedor. Si el producto ya tiene una
 * oferta automática (R-I-1), recupera la existente del catálogo público para
 * que el smoke cubra ambas rutas sin fallar con 409.
 */
async function publicarOferta(itemId, margen, token, tiendaId) {
  const publicacion = await api(
    'POST',
    '/api/v2/vendedores/productos',
    { item_id: itemId, margen },
    token,
  );
  if ([200, 201].includes(publicacion.status)) return publicacion;
  if (publicacion.status !== 409) return publicacion;
  const publica = await api('GET', `/api/v2/tiendas/${tiendaId}`);
  const existente = (publica.json?.ofertas ?? []).find((oferta) => oferta.item_id === itemId);
  return existente ? { status: 200, json: existente } : publicacion;
}

async function esperar(fn, descripcion, intentos = 20, intervaloMs = 800) {
  let ultimo = null;
  const deadline = Date.now() + WAIT_TIMEOUT_MS;
  for (let i = 0; i < intentos; i += 1) {
    if (Date.now() >= deadline) break;
    ultimo = await fn();
    if (ultimo) return ultimo;
    const restante = deadline - Date.now();
    if (restante > 0) {
      await new Promise((r) => setTimeout(r, Math.min(intervaloMs, restante)));
    }
  }
  throw new Error(`Expiró la espera de ${WAIT_TIMEOUT_MS} ms: ${descripcion} (último: ${JSON.stringify(ultimo)})`);
}

/** Consulta la API de Mailpit (capturador SMTP del stack dev). */
async function mailpit(ruta) {
  const res = await fetch(`${MAILPIT_URL}${ruta}`, {
    signal: globalThis.AbortSignal.timeout(REQUEST_TIMEOUT_MS),
  });
  if (!res.ok) throw new Error(`Mailpit ${ruta} → ${res.status}`);
  return res.json();
}

/** Devuelve el token del correo de reset del destinatario, o null si no llegó. */
async function tokenDeReset(destinatario) {
  const lista = await mailpit('/api/v1/messages?limit=100');
  const correo = (lista.messages ?? []).find((m) => {
    const destinatarios = m.To ?? m.to ?? [];
    const asunto = m.Subject ?? m.subject ?? '';
    return (
      destinatarios.some((t) => (t.Address ?? t.address ?? '').toLowerCase() === destinatario.toLowerCase()) &&
      asunto.includes('Restablece tu contraseña')
    );
  });
  if (!correo) return null;
  const detalle = await mailpit(`/api/v1/message/${encodeURIComponent(correo.ID ?? correo.id)}`);
  const cuerpo = `${detalle.Text ?? detalle.text ?? ''}\n${detalle.HTML ?? detalle.html ?? ''}`;
  return /token=([A-Za-z0-9_-]+)/.exec(cuerpo)?.[1] ?? null;
}

function sufijo() {
  return `${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
}

async function main() {
  paso('Readiness del ecosistema (R-CD-12: todos los servicios en pie)');
  const ready = await api('GET', '/ready');
  if (ready.status === 200 && ready.json?.status === 'ok') {
    ok(`servicios ok: ${Object.keys(ready.json.servicios ?? {}).join(', ')}`);
  } else {
    fail(`readiness=${ready.status} ${JSON.stringify(ready.json?.servicios ?? ready.json)}`);
    process.exit(1);
  }

  // ── 1. Identidad ──────────────────────────────────────────────────────
  const suf = sufijo();
  const correoEmpresario = `empresario.${suf}@core-engine.test`;
  const correoVendedor = `vendedor.${suf}@core-engine.test`;
  const correoComprador = `comprador.${suf}@core-engine.test`;
  const contrasena = 'Fuego-Laguna-2026!';

  paso('Administrador: login (RF-01, seed del arranque)');
  const loginAdmin = await api('POST', '/api/v2/auth/login', {
    correo: ADMIN_EMAIL,
    contrasena: ADMIN_PASSWORD,
  });
  if (loginAdmin.status === 200 && loginAdmin.json?.access_token) {
    ok();
  } else {
    fail(`login admin → ${loginAdmin.status} ${JSON.stringify(loginAdmin.json)}`);
    process.exit(1);
  }
  const tokenAdmin = loginAdmin.json.access_token;

  paso('R-E-1: el token autentica el perfil real en /auth/me');
  const perfilAdmin = await api('GET', '/api/v2/auth/me', null, tokenAdmin);
  if (perfilAdmin.status === 200 && perfilAdmin.json?.email === ADMIN_EMAIL) {
    ok(`usuario=${perfilAdmin.json.user_id ?? perfilAdmin.json.id ?? 'admin'}`);
  } else {
    fail(`perfil admin → ${perfilAdmin.status} ${JSON.stringify(perfilAdmin.json)}`);
  }

  paso('R-E-2: credenciales inválidas → 401 sin token');
  const loginInvalido = await api('POST', '/api/v2/auth/login', {
    correo: ADMIN_EMAIL,
    contrasena: `${ADMIN_PASSWORD}-invalida`,
  });
  if (loginInvalido.status === 401 && !loginInvalido.json?.access_token) ok();
  else fail(`login inválido → ${loginInvalido.status} ${JSON.stringify(loginInvalido.json)}`);

  paso('R-E-4: filtro de asistencia respeta el día local y sus límites');
  const fechaDia = '2026-11-03';
  const fechaVecina = '2026-11-04';
  const correoLogistica = `logistica.${suf}@core-engine.test`;
  const crearLogistica = await api(
    'POST',
    '/api/v2/auth/crear-usuario',
    {
      nombre: 'Operadora E2E',
      correo: correoLogistica,
      contrasena,
      rol: 'logistica',
      tenant_id: FIELD_TENANT_ID,
    },
    tokenAdmin,
  );
  if (![200, 201].includes(crearLogistica.status)) {
    fail(`crear usuario de logística → ${crearLogistica.status} ${JSON.stringify(crearLogistica.json)}`);
  } else {
    const loginLogistica = await api('POST', '/api/v2/auth/login', {
      correo: correoLogistica,
      contrasena,
    });
    const tokenLogistica = loginLogistica.json?.access_token;
    const personal = tokenLogistica
      ? await api(
          'POST',
          '/api/v2/field/personal',
          { nombre: 'Personal Boundary E2E', cargo: 'conductor' },
          tokenLogistica,
        )
      : { status: 0, json: { error: 'login sin token' } };
    const personalId = personal.json?.id;
    const entradaDia = personalId
      ? await api(
          'POST',
          '/api/v2/field/asistencia',
          {
            personalId,
            tipo: 'entrada',
            timestamp: `${fechaDia}T23:30:00-06:00`,
            estadoPuntualidad: 'puntual',
          },
          tokenLogistica,
        )
      : { status: 0, json: { error: 'personal sin id' } };
    const entradaVecina = personalId
      ? await api(
          'POST',
          '/api/v2/field/asistencia',
          {
            personalId,
            tipo: 'entrada',
            timestamp: `${fechaVecina}T00:30:00-06:00`,
            estadoPuntualidad: 'puntual',
          },
          tokenLogistica,
        )
      : { status: 0, json: { error: 'personal sin id' } };
    const filtradoDia = personalId
      ? await api('GET', `/api/v2/field/asistencia?personalId=${encodeURIComponent(personalId)}&fecha=${fechaDia}`, null, tokenLogistica)
      : { status: 0, json: [] };
    const filtradoVecino = personalId
      ? await api('GET', `/api/v2/field/asistencia?personalId=${encodeURIComponent(personalId)}&fecha=${fechaVecina}`, null, tokenLogistica)
      : { status: 0, json: [] };
    const esFechaLocal = (valor, fecha) => {
      const partes = new Intl.DateTimeFormat('en-CA', {
        timeZone: 'America/Managua',
        year: 'numeric',
        month: '2-digit',
        day: '2-digit',
      }).formatToParts(new Date(valor));
      const salida = Object.fromEntries(partes.map(({ type, value }) => [type, value]));
      return `${salida.year}-${salida.month}-${salida.day}` === fecha;
    };
    const registrosDia = Array.isArray(filtradoDia.json) ? filtradoDia.json : [];
    const registrosVecino = Array.isArray(filtradoVecino.json) ? filtradoVecino.json : [];
    if (
      loginLogistica.status === 200 &&
      personal.status === 201 &&
      entradaDia.status === 201 &&
      entradaVecina.status === 201 &&
      filtradoDia.status === 200 &&
      filtradoVecino.status === 200 &&
      registrosDia.length === 1 &&
      registrosVecino.length === 1 &&
      registrosDia[0].id === entradaDia.json?.id &&
      registrosVecino[0].id === entradaVecina.json?.id &&
      registrosDia.every((registro) => esFechaLocal(registro.registrado_en, fechaDia)) &&
      registrosVecino.every((registro) => esFechaLocal(registro.registrado_en, fechaVecina))
    ) {
      ok(`día=${fechaDia}, vecino=${fechaVecina}`);
    } else {
      fail(`boundary de fechas → ${JSON.stringify({ login: loginLogistica.status, personal: personal.status, entradaDia: entradaDia.status, entradaVecina: entradaVecina.status, filtradoDia: filtradoDia.status, filtradoVecino: filtradoVecino.status, dia: registrosDia, vecino: registrosVecino })}`);
    }
  }

  paso('Registro de empresario y comprador (RF-01)');
  const [regE, regC] = await Promise.all([
    api('POST', '/api/v2/auth/registro', {
      nombre: 'Empresaria Piloto',
      correo: correoEmpresario,
      contrasena,
      rol: 'empresario',
    }),
    api('POST', '/api/v2/auth/registro', {
      nombre: 'Comprador Piloto',
      correo: correoComprador,
      contrasena,
      rol: 'comprador',
    }),
  ]);
  if (![200, 201].includes(regE.status) || !regE.json?.access_token) {
    fail(`registro empresario → ${regE.status} ${JSON.stringify(regE.json)}`);
    process.exit(1);
  }
  if (![200, 201].includes(regC.status) || !regC.json?.access_token) {
    fail(`registro comprador → ${regC.status} ${JSON.stringify(regC.json)}`);
    process.exit(1);
  }
  ok('empresario y comprador registrados');
  let tokenEmpresario = regE.json.access_token;
  const tokenComprador = regC.json.access_token;

  // ── 1b. Empresa y vendedor (ADR-25) ──────────────────────────────────
  paso('El empresario crea su empresa (ADR-25)');
  const empresa = await api(
    'POST',
    '/api/v2/empresas',
    {
      nombre: `Distribuidora Piloto ${suf}`,
      vertical_id: 'retail',
      pack_codigo: 'pack_retail',
    },
    tokenEmpresario,
  );
  if (![200, 201].includes(empresa.status) || !empresa.json?.id) {
    fail(`crear empresa → ${empresa.status} ${JSON.stringify(empresa.json)}`);
    process.exit(1);
  }
  ok(`empresa=${empresa.json.id.slice(0, 8)}`);

  // La creación asigna tenant_id al usuario. Renovamos el access token para
  // que las operaciones posteriores viajen con el claim requerido por RLS.
  const loginEmpresarioActivo = await api('POST', '/api/v2/auth/login', {
    correo: correoEmpresario,
    contrasena,
  });
  if (loginEmpresarioActivo.status !== 200 || !loginEmpresarioActivo.json?.access_token) {
    fail(`login empresario con tenant → ${loginEmpresarioActivo.status} ${JSON.stringify(loginEmpresarioActivo.json)}`);
    process.exit(1);
  }
  tokenEmpresario = loginEmpresarioActivo.json.access_token;

  paso('El empresario crea al vendedor (ADR-25)');
  const vendedor = await api(
    'POST',
    `/api/v2/empresas/${empresa.json.id}/vendedores`,
    {
      nombre: 'Vendedora Piloto',
      correo: correoVendedor,
      contrasena,
    },
    tokenEmpresario,
  );
  if (![200, 201].includes(vendedor.status) || !vendedor.json?.id) {
    fail(`crear vendedor → ${vendedor.status} ${JSON.stringify(vendedor.json)}`);
    process.exit(1);
  }
  ok(`vendedor=${vendedor.json.id.slice(0, 8)}`);

  paso('Vendedor: login con la cuenta creada por su empresa');
  const loginVendedor = await api('POST', '/api/v2/auth/login', {
    correo: correoVendedor,
    contrasena,
  });
  if (loginVendedor.status === 200 && loginVendedor.json?.access_token) {
    ok();
  } else {
    fail(`login vendedor → ${loginVendedor.status} ${JSON.stringify(loginVendedor.json)}`);
    process.exit(1);
  }
  const tokenVendedor = loginVendedor.json.access_token;

  // ── 1c. Slugs de empresa (ADR-26) ────────────────────────────────────
  paso('La empresa se resuelve por UUID y por slug (ADR-26)');
  const empresaPorId = await api('GET', `/api/v2/empresas/${empresa.json.id}`, null, tokenEmpresario);
  const empresaPorSlug = await api('GET', `/api/v2/empresas/${empresa.json.slug}`, null, tokenEmpresario);
  if (
    empresa.json.slug &&
    empresaPorId.status === 200 &&
    empresaPorSlug.status === 200 &&
    empresaPorSlug.json?.id === empresa.json.id
  ) {
    ok(`slug=${empresa.json.slug}`);
  } else {
    fail(`resolución por UUID/slug → ${empresaPorId.status}/${empresaPorSlug.status}`);
  }

  paso('El slug de empresa no es público: exige sesión y rol autorizado (ADR-26)');
  const empresaSinSesion = await api('GET', `/api/v2/empresas/${empresa.json.slug}`);
  const empresaConComprador = await api(
    'GET',
    `/api/v2/empresas/${empresa.json.slug}`,
    null,
    tokenComprador,
  );
  if (empresaSinSesion.status === 401 && empresaConComprador.status === 403) {
    ok('401 sin token, 403 para comprador');
  } else {
    fail(`esperaba 401/403, obtuve ${empresaSinSesion.status}/${empresaConComprador.status}`);
  }

  paso('El slug anterior de la empresa redirige 301 al actual (ADR-26)');
  const slugEmpresaNuevo = `${empresa.json.slug}-nueva`;
  const cambioSlugEmpresa = await api(
    'PATCH',
    `/api/v2/empresas/${empresa.json.id}/slug`,
    { slug: slugEmpresaNuevo },
    tokenEmpresario,
  );
  const empresaSlugAnterior = await api(
    'GET',
    `/api/v2/empresas/${empresa.json.slug}`,
    null,
    tokenEmpresario,
    { redirect: 'manual' },
  );
  const empresaSlugNuevo = await api(
    'GET',
    `/api/v2/empresas/${slugEmpresaNuevo}`,
    null,
    tokenEmpresario,
  );
  if (
    cambioSlugEmpresa.status === 200 &&
    cambioSlugEmpresa.json?.slug === slugEmpresaNuevo &&
    empresaSlugAnterior.status === 301 &&
    empresaSlugAnterior.location === `/api/v2/empresas/${slugEmpresaNuevo}` &&
    empresaSlugNuevo.status === 200 &&
    empresaSlugNuevo.json?.id === empresa.json.id
  ) {
    ok(`301 ${empresa.json.slug} → ${slugEmpresaNuevo}`);
  } else {
    fail(
      `cambio=${cambioSlugEmpresa.status} anterior=${empresaSlugAnterior.status} ` +
        `location=${empresaSlugAnterior.location} nuevo=${empresaSlugNuevo.status}`,
    );
  }

  // ── 2. Catálogo (TC-01) ───────────────────────────────────────────────
  paso('Admin da de alta el producto (TC-01: stock 10, precio base C$ 1 000)');
  const crear = await api(
    'POST',
    '/api/v2/catalog/items',
    { tipo: 'producto', codigo: `ACE-${suf.toUpperCase()}`, empresa_id: empresa.json.id, nombre: 'Aceite de cocina 1L', descripcion: 'Aceite vegetal', categoria: 'abarrotes', precio: '1000.00', stock: 10 },
    tokenAdmin,
  );
  if (crear.status === 201 || crear.status === 200) ok(`sku=${crear.json.sku}`);
  else {
    fail(`crear producto → ${crear.status} ${JSON.stringify(crear.json)}`);
    process.exit(1);
  }
  const producto = crear.json;

  paso('R-E-3: editar producto antes de publicarlo en el catálogo');
  const edicionProducto = await api(
    'PATCH',
    `/api/v2/catalog/items/${producto.item_id ?? producto.id}`,
    { descripcion: 'Aceite vegetal actualizado por E2E' },
    tokenAdmin,
  );
  if (edicionProducto.status === 200 && edicionProducto.json?.descripcion === 'Aceite vegetal actualizado por E2E') {
    ok();
  } else {
    fail(`editar producto → ${edicionProducto.status} ${JSON.stringify(edicionProducto.json)}`);
  }

  paso('Tc-07a: /admin/reportes sin token → 401');
  const sinToken = await api('GET', '/api/v2/admin/reportes');
  if (sinToken.status === 401) ok();
  else fail(`esperaba 401, obtuve ${sinToken.status}`);

  // ── 3. Tienda y oferta (TC-02) ────────────────────────────────────────
  paso('Vendedor crea su tienda virtual (H-01)');
  const tienda = await api('POST', '/api/v2/vendedores/tienda', { nombre: 'Tienda de la Vendedora Piloto' }, tokenVendedor);
  if (tienda.status === 201 || tienda.status === 200) ok();
  else {
    fail(`tienda → ${tienda.status} ${JSON.stringify(tienda.json)}`);
    process.exit(1);
  }

  paso('La tienda se resuelve por slug en abierto (ADR-26)');
  const tiendaPorSlug = await api('GET', `/api/v2/tiendas/${tienda.json.slug}`);
  if (
    tienda.json.slug &&
    tiendaPorSlug.status === 200 &&
    tiendaPorSlug.json?.tienda?.id === tienda.json.id
  ) {
    ok(`slug=${tienda.json.slug}`);
  } else {
    fail(`tienda por slug → ${tiendaPorSlug.status} ${JSON.stringify(tiendaPorSlug.json)}`);
  }

  paso('El slug anterior de la tienda redirige 301 al actual (ADR-26)');
  const slugTiendaNuevo = `${tienda.json.slug}-nueva`;
  const cambioSlugTienda = await api(
    'PATCH',
    `/api/v2/tiendas/${tienda.json.id}/slug`,
    { slug: slugTiendaNuevo },
    tokenVendedor,
  );
  const tiendaSlugAnterior = await api(
    'GET',
    `/api/v2/tiendas/${tienda.json.slug}`,
    null,
    null,
    { redirect: 'manual' },
  );
  const tiendaSlugNuevo = await api('GET', `/api/v2/tiendas/${slugTiendaNuevo}`);
  if (
    cambioSlugTienda.status === 200 &&
    cambioSlugTienda.json?.slug === slugTiendaNuevo &&
    tiendaSlugAnterior.status === 301 &&
    tiendaSlugAnterior.location === `/api/v2/tiendas/${slugTiendaNuevo}` &&
    tiendaSlugNuevo.status === 200 &&
    tiendaSlugNuevo.json?.tienda?.id === tienda.json.id
  ) {
    ok(`301 ${tienda.json.slug} → ${slugTiendaNuevo}`);
  } else {
    fail(
      `cambio=${cambioSlugTienda.status} anterior=${tiendaSlugAnterior.status} ` +
        `location=${tiendaSlugAnterior.location} nuevo=${tiendaSlugNuevo.status}`,
    );
  }

  paso('Publica oferta con margen 15 % (TC-02: precio final = C$ 1 150,00)');
  const oferta = await publicarOferta(
    producto.item_id ?? producto.id,
    15,
    tokenVendedor,
    tienda.json.id,
  );
  if (oferta.status === 201 || oferta.status === 200) {
    const esperado = '1150.00';
    if (oferta.json.precio_venta === esperado) ok(`precio_venta=${oferta.json.precio_venta}`);
    else fail(`precio_venta=${oferta.json.precio_venta}, esperaba ${esperado}`);
  } else {
    fail(`oferta → ${oferta.status} ${JSON.stringify(oferta.json)}`);
    process.exit(1);
  }

  paso('Tienda pública visible para el comprador (H-02 checkout < 2 min)');
  const tiendaPublica = await api('GET', `/api/v2/tiendas/${tienda.json.id}`);
  if (tiendaPublica.status === 200 && tiendaPublica.json.ofertas.length === 1) ok();
  else fail(`tienda pública → ${tiendaPublica.status}`);

  paso('R-E-5: paginación conserva empresa y búsqueda');
  const paginaCatalogo = await api(
    'GET',
    `/api/v2/catalog/items?empresa_id=${encodeURIComponent(empresa.json.id)}&q=${encodeURIComponent((producto.codigo ?? producto.sku))}&pagina=1&limite=1`,
    null,
    tokenAdmin,
  );
  if (
    paginaCatalogo.status === 200 &&
    paginaCatalogo.json?.pagina === 1 &&
    paginaCatalogo.json?.limite === 1 &&
    paginaCatalogo.json?.total >= 1 &&
    paginaCatalogo.json?.items?.some((item) => (item.item_id ?? item.id) === (producto.item_id ?? producto.id))
  ) {
    ok(`total=${paginaCatalogo.json.total}`);
  } else {
    fail(`paginación → ${paginaCatalogo.status} ${JSON.stringify(paginaCatalogo.json)}`);
  }

  // ── 4. Orden y saga de stock (TC-03, RN-03) ───────────────────────────
  paso('Comprador crea la orden (TC-03: checkout)');
  const orden = await api(
    'POST',
    '/api/v2/orders',
    { tipo_orden: 'compra', items: [{ oferta_id: oferta.json.id, cantidad: 1 }] },
    tokenComprador,
  );
  if (orden.status === 201 || orden.status === 200) ok(`order_id=${orden.json.id?.slice(0, 8)}`);
  else {
    fail(`orden → ${orden.status} ${JSON.stringify(orden.json)}`);
    process.exit(1);
  }
  const orderId = orden.json.id;

  paso('Saga asíncrona: stock reservado → orden Pagada + pago simulado');
  const estadoPagada = await esperar(
    async () => {
      const r = await api('GET', `/api/v2/orders/${orderId}`, null, tokenComprador);
      return r.json?.estado === 'pagada' ? r.json : null;
    },
    'orden pagada',
  );
  ok(`estado=${estadoPagada.estado} total=${estadoPagada.total}`);

  paso('TC-03: el stock del catálogo decreció');
  const catalogo = await api(
    'GET',
    `/api/v2/admin/ubicaciones/items/${producto.item_id ?? producto.id}/stock?empresa_id=${encodeURIComponent(empresa.json.id)}`,
    null,
    tokenAdmin,
  );
  if (catalogo.json?.stock_total === 9) ok(`stock=9`);
  else fail(`stock=${catalogo.json?.stock_total}`);

  // ── 5. Logística: avance del ciclo de vida (Tabla 13) ─────────────────
  for (const [estado, descripcion] of [
    ['en_preparacion', 'la bodega alista el pedido'],
    ['enviada', 'guía de despacho generada'],
    ['entregada', 'el comprador confirma la recepción'],
  ]) {
    paso(`Admin avanza la orden → ${estado} (${descripcion})`);
    const avance = await api('PATCH', `/api/v2/orders/${orderId}/estado`, { estado }, tokenAdmin);
    if (avance.status === 200 && avance.json?.estado === estado) ok();
    else fail(`avance → ${avance.status} ${JSON.stringify(avance.json)}`);
  }

  // ── 6. Comisiones (TC-08, RN-04) ──────────────────────────────────────
  paso('TC-08: comisión 12 % del margen y participación empresarial separada');
  const estadoCuenta = await esperar(
    async () => {
      const r = await api('GET', '/api/v2/vendedores/me/ventas', null, tokenVendedor);
      const data = r.json?.data ?? r.json;
      return data?.ventas?.length >= 1 ? data : null;
    },
    'comisión acreditada',
  );
  const comision = estadoCuenta.ventas[0];
  if (comision.comision === '18.00' && comision.monto_vendedor === '121.50') {
    ok(`comision=${comision.comision} liquida=${comision.monto_vendedor}`);
  } else {
    fail(`comision=${comision.comision} liquida=${comision.monto_vendedor}`);
  }

  paso('Participación empresarial: 7 % del margen neto, fuera de la comisión');
  const cuentaEmpresa = await esperar(
    async () => {
      const r = await api('GET', '/api/v2/empresarios/me/ventas', null, tokenEmpresario);
      const data = r.json?.data ?? r.json;
      return data?.ventas?.find((venta) => venta.order_id === orderId) ?? null;
    },
    'participación empresarial acreditada',
  );
  if (cuentaEmpresa.participacion_empresa === '10.50' && cuentaEmpresa.monto_empresario === '1000.00') {
    ok(`participacion=${cuentaEmpresa.participacion_empresa} · comision=${comision.comision}`);
  } else {
    fail(
      `participacion=${cuentaEmpresa.participacion_empresa} empresario=${cuentaEmpresa.monto_empresario}`,
    );
  }

  // ── 6b. Asientos contables de la saga (finance) ───────────────────────
  paso('Finance: asiento del pago y de la comisión para la orden');
  const asientosOrden = await esperar(
    async () => {
      const r = await api('GET', '/api/v2/finanzas/asientos?limite=200', null, tokenAdmin);
      const data = r.json?.data ?? r.json;
      const lista = Array.isArray(data) ? data : data?.items ?? [];
      const delPedido = lista.filter((a) => a.referencia_id === orderId);
      return delPedido.length >= 2 ? delPedido : null;
    },
    'asientos de pago y comisión',
  );
  const tiposAsiento = asientosOrden.map((a) => a.tipo).sort().join(',');
  const debeAsientos = asientosOrden.reduce((total, a) => total + a.debe_cents, 0);
  const haberAsientos = asientosOrden.reduce((total, a) => total + a.haber_cents, 0);
  if (tiposAsiento === 'AJUSTE,INGRESO' && debeAsientos === 230000 && haberAsientos === 230000) {
    ok(`asientos=${tiposAsiento} · C$${(debeAsientos / 100).toFixed(2)}`);
  } else {
    fail(`asientos=${tiposAsiento} debe=${debeAsientos} haber=${haberAsientos}`);
  }

  // ── 7. TC-04: stock insuficiente → 409 (compra de 2 con stock total 1) ─
  paso('TC-04: producto con stock 1; compra de 2 unidades → 409');
  const prodUno = await api(
    'POST',
    '/api/v2/catalog/items',
    { tipo: 'producto', codigo: `LEC-${suf.toUpperCase()}`, empresa_id: empresa.json.id, nombre: 'Leche 1L', precio: '50.00', stock: 1 },
    tokenAdmin,
  );
  if (![200, 201].includes(prodUno.status) || !(prodUno.json?.item_id ?? prodUno.json?.id)) {
    fail(`producto con stock 1 → ${prodUno.status} ${JSON.stringify(prodUno.json)}`);
    process.exit(1);
  }
  const ofertaUno = await publicarOferta(
    prodUno.json.item_id ?? prodUno.json.id,
    10,
    tokenVendedor,
    tienda.json.id,
  );
  if (![200, 201].includes(ofertaUno.status) || !ofertaUno.json?.id) {
    fail(`oferta con stock 1 → ${ofertaUno.status} ${JSON.stringify(ofertaUno.json)}`);
    process.exit(1);
  }
  const rechazo = await api(
    'POST',
    '/api/v2/orders',
    { tipo_orden: 'compra', items: [{ oferta_id: ofertaUno.json.id, cantidad: 2 }] },
    tokenComprador,
  );
  if (rechazo.status === 409) ok();
  else fail(`esperaba 409, obtuve ${rechazo.status} ${JSON.stringify(rechazo.json)}`);

  // ── 8. Devolución (RN-06) ─────────────────────────────────────────────
  paso('Admin registra la devolución de la orden entregada (RN-06)');
  const devolucion = await api('PATCH', `/api/v2/orders/${orderId}/estado`, { estado: 'devuelta', motivo: 'cliente cambió de opinión' }, tokenAdmin);
  if (devolucion.status === 200) ok();
  else fail(`devolución → ${devolucion.status} ${JSON.stringify(devolucion.json)}`);

  paso('Stock reintegrado tras la devolución (RN-06)');
  const stockReintegrado = await esperar(
    async () => {
      const r = await api(
        'GET',
        `/api/v2/admin/ubicaciones/items/${producto.item_id ?? producto.id}/stock?empresa_id=${encodeURIComponent(empresa.json.id)}`,
        null,
        tokenAdmin,
      );
      return r.json?.stock_total === 10 ? r.json : null;
    },
    'stock 10',
  );
  ok(`stock=${stockReintegrado.stock_total}`);

  paso('Compensación de comisión en la próxima liquidación (RN-06)');
  const compensada = await esperar(
    async () => {
      const r = await api('GET', '/api/v2/vendedores/me/ventas', null, tokenVendedor);
      const data = r.json?.data ?? r.json;
      return data?.ventas?.[0]?.estado === 'compensada' ? data : null;
    },
    'comisión compensada',
  );
  ok(`estado=${compensada.ventas[0].estado}`);

  // ── 9. Liquidación quincenal (RN-07) + segunda venta exitosa ──────────
  paso('Nueva venta que sí se entrega (para liquidación)');
  const orden2 = await api(
    'POST',
    '/api/v2/orders',
    { tipo_orden: 'compra', items: [{ oferta_id: oferta.json.id, cantidad: 2 }] },
    tokenComprador,
  );
  if (![200, 201].includes(orden2.status) || !orden2.json?.id) {
    fail(`segunda orden → ${orden2.status} ${JSON.stringify(orden2.json)}`);
    process.exit(1);
  }
  const orderId2 = orden2.json.id;
  await esperar(
    async () => {
      const r = await api('GET', `/api/v2/orders/${orderId2}`, null, tokenComprador);
      return r.json?.estado === 'pagada' ? r.json : null;
    },
    'orden2 pagada',
  );
  for (const estado of ['en_preparacion', 'enviada', 'entregada']) {
    const avance = await api('PATCH', `/api/v2/orders/${orderId2}/estado`, { estado }, tokenAdmin);
    if (avance.status !== 200 || avance.json?.estado !== estado) {
      fail(`segunda orden, avance ${estado} → ${avance.status} ${JSON.stringify(avance.json)}`);
      process.exit(1);
    }
  }
  await esperar(
    async () => {
      const r = await api('GET', '/api/v2/vendedores/me/ventas', null, tokenVendedor);
      const data = r.json?.data ?? r.json;
      return data?.comisiones_pendientes === '243.00' ? data : null;
    },
    'neto pendiente 2x1150 - comisión 12% del margen - participación 7% del margen = 243.00',
  );
  ok('neto pendiente de 243.00');

  paso('Corte de liquidación quincenal (RN-07, días 1 y 15)');
  const corte = await api('POST', '/api/v2/admin/liquidaciones/corte', null, tokenAdmin);
  if (corteLiquidacionesValido(corte)) {
    const liquidaciones = corte.json?.data ?? corte.json;
    const conFondos = liquidaciones.find((l) => l.monto_cents > 0);
    if (conFondos) ok(`liquidación aprobada por C$${(conFondos.monto_cents / 100).toFixed(2)}`);
    else ok(`sin cortes con fondos (${liquidaciones.length} registros)`);
  } else {
    fail(`corte → ${corte.status} ${JSON.stringify(corte.json)}`);
  }

  // ── 10. Reportes admin (H-06) ─────────────────────────────────────────
  paso('Reportes del administrador (H-06: GMV, pedidos, inventario)');
  const reportes = await api('GET', '/api/v2/admin/reportes', null, tokenAdmin);
  const reportesData = reportes.json?.data ?? reportes.json;
  if (reportes.status === 200 && reportesData?.gmv_mes) {
    ok(`gmv_mes=${reportesData.gmv_mes} pedidos=${reportesData.pedidos_mes} stock_total=${reportesData.stock_total}`);
  } else {
    fail(`reportes → ${reportes.status} ${JSON.stringify(reportes.json)}`);
  }

  paso('Inventario del administrador');
  const inventario = await api('GET', '/api/v2/admin/inventario', null, tokenAdmin);
  if (inventario.status === 200 && inventario.json.length >= 2) ok(`líneas=${inventario.json.length}`);
  else fail(`inventario → ${inventario.status}`);

  paso('R-E-3: despublicar producto lo oculta del catálogo activo');
  const despublicar = await api(
    'PATCH',
    `/api/v2/catalog/items/${producto.item_id ?? producto.id}`,
    { estado: 'inactivo', motivo: 'verificación E2E' },
    tokenAdmin,
  );
  const productoOculto = await api(
    'GET',
    `/api/v2/catalog/items?empresa_id=${encodeURIComponent(empresa.json.id)}&q=${encodeURIComponent((producto.codigo ?? producto.sku))}&estado=activo`,
    null,
    tokenAdmin,
  );
  if (despublicar.status === 200 && productoOculto.status === 200 && productoOculto.json?.total === 0) {
    ok();
  } else {
    fail(`despublicar=${despublicar.status} catálogo=${productoOculto.status} ${JSON.stringify(productoOculto.json)}`);
  }

  paso('R-E-7: refresh funciona y logout revoca el refresh token');
  const renovada = await api('POST', '/api/v2/auth/refresh', { refresh_token: loginAdmin.json.refresh_token });
  const logout = await api(
    'POST',
    '/api/v2/auth/logout',
    { refresh_token: loginAdmin.json.refresh_token },
    tokenAdmin,
  );
  const refreshRevocado = await api('POST', '/api/v2/auth/refresh', {
    refresh_token: loginAdmin.json.refresh_token,
  });
  if (
    renovada.status === 201 &&
    renovada.json?.access_token &&
    logout.status === 201 &&
    refreshRevocado.status === 401
  ) {
    ok();
  } else {
    fail(
      `refresh=${renovada.status} logout=${logout.status} ` +
        `refresh_revocado=${refreshRevocado.status}`,
    );
  }

  // ── 11. Reset de contraseña con correo real (Mailpit) ─────────────────
  if (MAILPIT_URL) {
    paso('R-E-9: reset de contraseña con correo real (solicitud, enlace, un solo uso)');
    const nuevaContrasena = 'NuevaClave456!';
    const solicitud = await api('POST', '/api/v2/auth/restablecer-contrasena', {
      correo: correoComprador,
    });
    let token;
    try {
      token = await esperar(() => tokenDeReset(correoComprador), 'correo de restablecimiento en Mailpit');
    } catch {
      token = null;
    }
    const confirmar = token
      ? await api('POST', '/api/v2/auth/restablecer-contrasena/confirmar', {
          token,
          contrasena: nuevaContrasena,
        })
      : { status: 0, json: null };
    const loginVieja = await api('POST', '/api/v2/auth/login', {
      correo: correoComprador,
      contrasena,
    });
    const loginNueva = await api('POST', '/api/v2/auth/login', {
      correo: correoComprador,
      contrasena: nuevaContrasena,
    });
    const reuso = token
      ? await api('POST', '/api/v2/auth/restablecer-contrasena/confirmar', {
          token,
          contrasena: nuevaContrasena,
        })
      : { status: 0 };
    const refreshRevocado = await api('POST', '/api/v2/auth/refresh', {
      refresh_token: regC.json.refresh_token,
    });
    if (
      [200, 201].includes(solicitud.status) &&
      confirmar.status === 200 &&
      confirmar.json?.ok === true &&
      loginVieja.status === 401 &&
      loginNueva.status === 200 &&
      reuso.status === 410 &&
      refreshRevocado.status === 401
    ) {
      ok('enlace consumido, contraseña nueva válida y sesiones revocadas');
    } else {
      fail(
        `solicitud=${solicitud.status} confirmar=${confirmar.status} vieja=${loginVieja.status} ` +
          `nueva=${loginNueva.status} reuso=${reuso.status} refresh=${refreshRevocado.status}`,
      );
    }
  }

  console.log('\n');
  console.log('═══════════════════════════════════════════════════');
  console.log(`Resultado de la demo: ${pasos} pasos, ${fallidas} fallos`);
  console.log('═══════════════════════════════════════════════════');
  if (fallidas > 0) process.exit(1);
}

main().catch((err) => {
  console.error('\nLa demo falló antes de completarse:', err.message);
  process.exit(1);
});
