const VERTICALES_SOPORTADAS = new Set(['retail', 'flota']);
const CAPACIDADES_RETIRADAS = new Set(['historia_clinica', 'recetas', 'agenda_recursos']);

export function validarCierre({
  empresas,
  migraciones,
  packs,
  capacidades,
  packCapacidades,
  empresaCapacidades,
  negocioCapacidades = [],
  negocioAddons = [],
  packRegiones = [],
  jurisdicciones = [],
  verticales = [],
  negocios = [],
}) {
  const problemas = [];
  const packsActivos = new Set(packs.filter((pack) => pack.activo).map((pack) => `${pack.codigo}@${pack.version}`));
  const verticalPorPack = new Map(
    packs.map((pack) => [`${pack.codigo}@${pack.version}`, pack.vertical_codigo]),
  );
  const capacidadesConocidas = new Set(capacidades.map((capacidad) => capacidad.codigo));
  const regionesExistentes = new Set(jurisdicciones.map((region) => region.codigo_pais));
  const regionesActivas = new Set(
    jurisdicciones.filter((region) => region.activa).map((region) => region.codigo_pais),
  );

  if (verticales.length > 0) {
    for (const vertical of verticales) {
      if (vertical.activo && !VERTICALES_SOPORTADAS.has(vertical.codigo)) {
        problemas.push(`vertical ${vertical.codigo}: no soportada`);
      }
    }
    for (const soportada of VERTICALES_SOPORTADAS) {
      if (!verticales.some((vertical) => vertical.codigo === soportada && vertical.activo)) {
        problemas.push(`vertical ${soportada}: no activa`);
      }
    }
  }

  for (const pack of packs.filter((item) => item.activo)) {
    if (pack.vertical_codigo && !VERTICALES_SOPORTADAS.has(pack.vertical_codigo)) {
      problemas.push(`pack ${pack.codigo}@${pack.version}: vertical no soportada ${pack.vertical_codigo}`);
    }
  }

  for (const empresa of empresas) {
    if (empresa.vertical_id && !VERTICALES_SOPORTADAS.has(empresa.vertical_id)) {
      problemas.push(`empresa ${empresa.id}: vertical no soportada ${empresa.vertical_id}`);
    }
    if (!empresa.pack_codigo || !empresa.pack_version) {
      problemas.push(`empresa ${empresa.id}: sin pack asignado`);
    } else {
      const clavePack = `${empresa.pack_codigo}@${empresa.pack_version}`;
      if (!packsActivos.has(clavePack)) {
        problemas.push(`empresa ${empresa.id}: pack inexistente o inactivo ${empresa.pack_codigo}@${empresa.pack_version}`);
      } else if (
        empresa.vertical_id &&
        verticalPorPack.get(clavePack) &&
        verticalPorPack.get(clavePack) !== empresa.vertical_id
      ) {
        problemas.push(
          `empresa ${empresa.id}: pack ${empresa.pack_codigo}@${empresa.pack_version} no corresponde a vertical ${empresa.vertical_id}`,
        );
      }
      if (!empresa.region_tributaria) {
        problemas.push(`empresa ${empresa.id}: sin region tributaria`);
      } else if (
        jurisdicciones.length > 0 &&
        !regionesExistentes.has(empresa.region_tributaria)
      ) {
        problemas.push(`empresa ${empresa.id}: region tributaria inexistente ${empresa.region_tributaria}`);
      } else {
        const delPack = packRegiones
          .filter(
            (region) =>
              region.pack_codigo === empresa.pack_codigo &&
              region.pack_version === empresa.pack_version &&
              region.activo,
          )
          .map((region) => region.region_codigo);
        if (delPack.length > 0 && !delPack.includes(empresa.region_tributaria)) {
          problemas.push(
            `empresa ${empresa.id}: region ${empresa.region_tributaria} no declarada por su pack`,
          );
        }
      }
    }
  }

  for (const clave of packsActivos) {
    const regiones = packRegiones.filter(
      (region) => `${region.pack_codigo}@${region.pack_version}` === clave && region.activo,
    );
    const activas = regiones.filter((region) => regionesActivas.has(region.region_codigo));
    if (activas.length === 0) {
      problemas.push(`pack ${clave}: sin region tributaria activa`);
      continue;
    }
    const predeterminadas = activas.filter((region) => region.predeterminada);
    if (predeterminadas.length !== 1) {
      problemas.push(`pack ${clave}: debe tener exactamente una region predeterminada`);
    }
    for (const region of regiones) {
      if (jurisdicciones.length > 0 && !regionesExistentes.has(region.region_codigo)) {
        problemas.push(`pack ${clave}: region inexistente ${region.region_codigo}`);
      }
    }
  }

  for (const negocio of negocios) {
    if (negocio.vertical_id && !VERTICALES_SOPORTADAS.has(negocio.vertical_id)) {
      problemas.push(`negocio ${negocio.id}: vertical no soportada ${negocio.vertical_id}`);
    }
    if (!negocio.pack_codigo || !negocio.pack_version) {
      problemas.push(`negocio ${negocio.id}: sin pack asignado`);
    } else {
      const clavePack = `${negocio.pack_codigo}@${negocio.pack_version}`;
      if (!packsActivos.has(clavePack)) {
        problemas.push(`negocio ${negocio.id}: pack inexistente o inactivo ${negocio.pack_codigo}@${negocio.pack_version}`);
      } else if (
        negocio.vertical_id &&
        verticalPorPack.get(clavePack) &&
        verticalPorPack.get(clavePack) !== negocio.vertical_id
      ) {
        problemas.push(
          `negocio ${negocio.id}: pack ${negocio.pack_codigo}@${negocio.pack_version} no corresponde a vertical ${negocio.vertical_id}`,
        );
      }
    }
  }

  for (const migracion of migraciones) {
    if (migracion.estado !== 'aplicado') {
      problemas.push(`empresa ${migracion.empresa_id}: migracion ${migracion.estado}`);
    }
  }

  for (const capacidad of packCapacidades) {
    if (!capacidadesConocidas.has(capacidad.capacidad_codigo)) {
      problemas.push(`pack ${capacidad.pack_codigo}@${capacidad.pack_version}: capacidad desconocida ${capacidad.capacidad_codigo}`);
    }
  }

  const empresasConPack = new Set(empresas.map((empresa) => empresa.id));
  for (const capacidad of empresaCapacidades) {
    if (!empresasConPack.has(capacidad.empresa_id)) {
      problemas.push(`capacidad ${capacidad.capacidad_codigo}: empresa inexistente ${capacidad.empresa_id}`);
    }
  }

  for (const [origen, filas] of [
    ['empresa_capacidades', empresaCapacidades],
    ['negocio_capacidades', negocioCapacidades],
    ['negocio_addons', negocioAddons],
  ]) {
    for (const capacidad of filas) {
      if (CAPACIDADES_RETIRADAS.has(capacidad.capacidad_codigo) && capacidad.activo === true) {
        problemas.push(
          `${origen}: capacidad retirada activa ${capacidad.capacidad_codigo} (${capacidad.empresa_id ?? capacidad.negocio_id})`,
        );
      }
    }
  }

  return {
    ok: problemas.length === 0,
    problemas,
    resumen: {
      empresas: empresas.length,
      packs_activos: packsActivos.size,
      migraciones_pendientes: migraciones.filter((migracion) => migracion.estado !== 'aplicado').length,
      regiones_activas: regionesActivas.size,
    },
  };
}

async function ejecutar() {
  const { default: pg } = await import('pg');
  const connectionString = process.env.DATABASE_URL ?? process.env.TEST_DATABASE_URL;
  if (!connectionString) throw new Error('DATABASE_URL o TEST_DATABASE_URL requerida');
  const client = new pg.Client({ connectionString });
  await client.connect();
  try {
    const empresas = await client.query(
      'SELECT id, vertical_id, pack_codigo, pack_version, region_tributaria FROM identity.empresas',
    );
    const verticales = await client.query('SELECT codigo, activo FROM identity.verticales');
    const { rows: [{ existeNegocios }] } = await client.query(
      'SELECT to_regclass(\'identity.negocios\') IS NOT NULL AS "existeNegocios"',
    );
    const negocios = existeNegocios
      ? await client.query(
          'SELECT id, vertical_id, pack_codigo, pack_version FROM identity.negocios',
        )
      : { rows: [] };
    const migraciones = await client.query('SELECT empresa_id, estado FROM identity.pack_migraciones');
    const packs = await client.query('SELECT codigo, version, activo FROM identity.packs');
    const capacidades = await client.query('SELECT codigo FROM identity.capacidades');
    const packCapacidades = await client.query('SELECT pack_codigo, pack_version, capacidad_codigo FROM identity.pack_capacidades');
    const empresaCapacidades = await client.query(
      'SELECT empresa_id, capacidad_codigo, activo FROM identity.empresa_capacidades',
    );
    const { rows: [{ existeNegocioCapacidades }] } = await client.query(
      'SELECT to_regclass(\'identity.negocio_capacidades\') IS NOT NULL AS "existeNegocioCapacidades"',
    );
    const negocioCapacidades = existeNegocioCapacidades
      ? await client.query(
          'SELECT negocio_id, capacidad_codigo, activo FROM identity.negocio_capacidades',
        )
      : { rows: [] };
    const { rows: [{ existeNegocioAddons }] } = await client.query(
      'SELECT to_regclass(\'identity.negocio_addons\') IS NOT NULL AS "existeNegocioAddons"',
    );
    const negocioAddons = existeNegocioAddons
      ? await client.query(
          'SELECT negocio_id, capacidad_codigo, activo FROM identity.negocio_addons',
        )
      : { rows: [] };
    const packRegiones = await client.query(
      'SELECT pack_codigo, pack_version, region_codigo, predeterminada, activo FROM identity.pack_regiones',
    );
    const jurisdicciones = await client.query('SELECT codigo_pais, activa FROM finance.jurisdicciones');
    const resultado = validarCierre({
      empresas: empresas.rows,
      verticales: verticales.rows,
      negocios: negocios.rows,
      migraciones: migraciones.rows,
      packs: packs.rows,
      capacidades: capacidades.rows,
      packCapacidades: packCapacidades.rows,
      empresaCapacidades: empresaCapacidades.rows,
      negocioCapacidades: negocioCapacidades.rows,
      negocioAddons: negocioAddons.rows,
      packRegiones: packRegiones.rows,
      jurisdicciones: jurisdicciones.rows,
    });
    console.log(JSON.stringify(resultado));
    if (!resultado.ok) process.exitCode = 1;
  } finally {
    await client.end();
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  ejecutar().catch((error) => {
    console.error(JSON.stringify({ nivel: 'error', msg: error.message }));
    process.exitCode = 1;
  });
}
