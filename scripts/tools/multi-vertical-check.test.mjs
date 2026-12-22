import assert from 'node:assert/strict';
import test from 'node:test';
import { validarCierre } from './multi-vertical-check.mjs';

const base = {
  empresas: [
    { id: 'e-1', pack_codigo: 'pack_retail', pack_version: 1, region_tributaria: 'NI' },
  ],
  migraciones: [{ empresa_id: 'e-1', estado: 'aplicado' }],
  packs: [{ codigo: 'pack_retail', version: 1, activo: true }],
  capacidades: [{ codigo: 'catalogo_items' }],
  packCapacidades: [
    { pack_codigo: 'pack_retail', pack_version: 1, capacidad_codigo: 'catalogo_items' },
  ],
  empresaCapacidades: [{ empresa_id: 'e-1', capacidad_codigo: 'catalogo_items' }],
  packRegiones: [
    {
      pack_codigo: 'pack_retail',
      pack_version: 1,
      region_codigo: 'NI',
      predeterminada: true,
      activo: true,
    },
  ],
  jurisdicciones: [{ codigo_pais: 'NI', activa: true }],
};

test('debe aprobar el cierre cuando no hay inconsistencias de packs ni regiones', () => {
  assert.deepEqual(validarCierre(base), {
    ok: true,
    problemas: [],
    resumen: {
      empresas: 1,
      packs_activos: 1,
      migraciones_pendientes: 0,
      regiones_activas: 1,
    },
  });
});

test('debe detectar tenants sin pack y migraciones pendientes', () => {
  const resultado = validarCierre({
    ...base,
    empresas: [
      { id: 'e-1', pack_codigo: null, pack_version: null, region_tributaria: 'NI' },
    ],
    migraciones: [{ empresa_id: 'e-1', estado: 'requiere_revision' }],
  });
  assert.equal(resultado.ok, false);
  assert.deepEqual(resultado.problemas, [
    'empresa e-1: sin pack asignado',
    'empresa e-1: migracion requiere_revision',
  ]);
});

test('debe detectar capacidades de pack que no existen en el catalogo', () => {
  const resultado = validarCierre({
    ...base,
    packCapacidades: [
      { pack_codigo: 'pack_retail', pack_version: 1, capacidad_codigo: 'desconocida' },
    ],
  });
  assert.equal(resultado.ok, false);
  assert.deepEqual(resultado.problemas, [
    'pack pack_retail@1: capacidad desconocida desconocida',
  ]);
});

test('debe detectar empresas sin region o con una region inexistente', () => {
  const sinRegion = validarCierre({
    ...base,
    empresas: [
      { id: 'e-1', pack_codigo: 'pack_retail', pack_version: 1, region_tributaria: null },
    ],
  });
  assert.deepEqual(sinRegion.problemas, ['empresa e-1: sin region tributaria']);

  const inexistente = validarCierre({
    ...base,
    empresas: [
      { id: 'e-1', pack_codigo: 'pack_retail', pack_version: 1, region_tributaria: 'XX' },
    ],
  });
  assert.deepEqual(inexistente.problemas, [
    'empresa e-1: region tributaria inexistente XX',
  ]);
});

test('debe detectar una empresa cuya region no esta declarada por su pack', () => {
  const resultado = validarCierre({
    ...base,
    packRegiones: [
      {
        pack_codigo: 'pack_retail',
        pack_version: 1,
        region_codigo: 'CR',
        predeterminada: true,
        activo: true,
      },
    ],
    jurisdicciones: [
      { codigo_pais: 'NI', activa: true },
      { codigo_pais: 'CR', activa: true },
    ],
  });
  assert.deepEqual(resultado.problemas, [
    'empresa e-1: region NI no declarada por su pack',
  ]);
});

test('una region desactivada puede seguir asignada pero no sirve para packs nuevos', () => {
  const soloInactiva = validarCierre({
    ...base,
    jurisdicciones: [{ codigo_pais: 'NI', activa: false }],
  });
  // La empresa existente conserva NI; el pack se queda sin región activa.
  assert.deepEqual(soloInactiva.problemas, [
    'pack pack_retail@1: sin region tributaria activa',
  ]);
});

test('debe exigir una region predeterminada por pack activo', () => {
  const sinDefault = validarCierre({
    ...base,
    packRegiones: [
      {
        pack_codigo: 'pack_retail',
        pack_version: 1,
        region_codigo: 'NI',
        predeterminada: false,
        activo: true,
      },
    ],
  });
  assert.deepEqual(sinDefault.problemas, [
    'pack pack_retail@1: debe tener exactamente una region predeterminada',
  ]);

  const sinRegiones = validarCierre({ ...base, packRegiones: [] });
  assert.deepEqual(sinRegiones.problemas, [
    'pack pack_retail@1: sin region tributaria activa',
  ]);
});

test('debe detectar verticales activas no soportadas y packs fuera de alcance (ADR-0059)', () => {
  const resultado = validarCierre({
    ...base,
    verticales: [
      { codigo: 'retail', activo: true },
      { codigo: 'flota', activo: true },
      { codigo: 'farmacia', activo: true },
    ],
    packs: [
      { codigo: 'pack_retail', version: 1, vertical_codigo: 'retail', activo: true },
      { codigo: 'pack_farmacia', version: 1, vertical_codigo: 'farmacia', activo: true },
    ],
  });
  assert.equal(resultado.ok, false);
  assert.ok(resultado.problemas.includes('vertical farmacia: no soportada'));
  assert.ok(
    resultado.problemas.includes('pack pack_farmacia@1: vertical no soportada farmacia'),
  );
});

test('debe detectar empresas y negocios con vertical no soportada o pack incompatible', () => {
  const resultado = validarCierre({
    ...base,
    empresas: [
      {
        id: 'e-1',
        vertical_id: 'retail',
        pack_codigo: 'pack_flota',
        pack_version: 1,
        region_tributaria: 'NI',
      },
    ],
    negocios: [
      {
        id: 'n-1',
        vertical_id: 'farmacia',
        pack_codigo: 'pack_farmacia',
        pack_version: 1,
      },
    ],
    packs: [
      { codigo: 'pack_retail', version: 1, vertical_codigo: 'retail', activo: true },
      { codigo: 'pack_flota', version: 1, vertical_codigo: 'flota', activo: true },
    ],
  });
  assert.equal(resultado.ok, false);
  assert.ok(
    resultado.problemas.includes('empresa e-1: pack pack_flota@1 no corresponde a vertical retail'),
  );
  assert.ok(resultado.problemas.includes('negocio n-1: vertical no soportada farmacia'));
  assert.ok(
    resultado.problemas.includes('negocio n-1: pack inexistente o inactivo pack_farmacia@1'),
  );
});

test('debe detectar capacidades retiradas activas en empresa, negocio y add-ons (ADR-0059)', () => {
  const resultado = validarCierre({
    ...base,
    empresaCapacidades: [
      { empresa_id: 'e-1', capacidad_codigo: 'agenda_recursos', activo: true },
    ],
    negocioCapacidades: [
      { negocio_id: 'n-1', capacidad_codigo: 'historia_clinica', activo: true },
    ],
    negocioAddons: [{ negocio_id: 'n-1', capacidad_codigo: 'recetas', activo: true }],
  });
  assert.equal(resultado.ok, false);
  assert.ok(
    resultado.problemas.includes(
      'empresa_capacidades: capacidad retirada activa agenda_recursos (e-1)',
    ),
  );
  assert.ok(
    resultado.problemas.includes(
      'negocio_capacidades: capacidad retirada activa historia_clinica (n-1)',
    ),
  );
  assert.ok(
    resultado.problemas.includes(
      'negocio_addons: capacidad retirada activa recetas (n-1)',
    ),
  );

  const inactivas = validarCierre({
    ...base,
    empresaCapacidades: [
      { empresa_id: 'e-1', capacidad_codigo: 'catalogo_items', activo: true },
      { empresa_id: 'e-1', capacidad_codigo: 'agenda_recursos', activo: false },
    ],
    negocioCapacidades: [
      { negocio_id: 'n-1', capacidad_codigo: 'historia_clinica', activo: false },
    ],
    negocioAddons: [{ negocio_id: 'n-1', capacidad_codigo: 'recetas', activo: false }],
  });
  assert.deepEqual(inactivas.problemas, []);
});

test('debe exigir retail y flota activas cuando se informan verticales', () => {
  const resultado = validarCierre({
    ...base,
    verticales: [{ codigo: 'retail', activo: true }],
  });
  assert.deepEqual(resultado.problemas, ['vertical flota: no activa']);
});
