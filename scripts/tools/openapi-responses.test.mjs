import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { repoRoot } from '../engine/lib/paths.mjs';

/**
 * Ratchet de respuestas OpenAPI: los servicios migrados deben documentar el
 * schema de éxito (200/201) de todas sus operaciones. Al migrar un servicio se
 * añade aquí; solo se quita si el servicio se retira con su contrato (ADR-0060).
 */
const SERVICIOS_MIGRADOS = [
  'item-service',
  'finance-service',
  'field-service',
  'identity-service',
  'logistics-service',
  'market-intelligence-service',
  'orders-service',
  'commissions-service',
  'stores-service',
  'storage-service',
  'notifications-service',
  'analytics-service',
];

test('debe documentar schema de éxito en los servicios migrados cuando se exporta OpenAPI', () => {
  for (const servicio of SERVICIOS_MIGRADOS) {
    const faltantes = [];
    for (const archivo of ['public.openapi.json', 'internal.openapi.json']) {
      const documento = JSON.parse(
        readFileSync(resolve(repoRoot, 'docs/openapi', servicio, archivo), 'utf8'),
      );
      for (const [ruta, operaciones] of Object.entries(documento.paths ?? {})) {
        for (const [metodo, operacion] of Object.entries(operaciones)) {
          const exito = operacion.responses?.['200'] ?? operacion.responses?.['201'];
          const sinContenido = operacion.responses?.['204'] !== undefined;
          const deleteSinCuerpo = metodo === 'delete' && exito !== undefined && !exito.content;
          if (!exito?.content && !sinContenido && !deleteSinCuerpo) {
            faltantes.push(`${archivo}: ${metodo.toUpperCase()} ${ruta}`);
          }
        }
      }
    }

    assert.deepEqual(
      faltantes,
      [],
      `${servicio}: operaciones sin schema de éxito (R-DO-6):\n${faltantes.join('\n')}`,
    );
  }
});

test('el contrato de item no documenta stock como editable', () => {
  const documento = JSON.parse(
    readFileSync(resolve(repoRoot, 'docs/openapi/item-service/public.openapi.json'), 'utf8'),
  );
  const esquema = documento.components.schemas.ActualizarItemCatalogoRequestDto;
  assert.equal(esquema.properties.stock, undefined);
  assert.match(esquema.description ?? '', /STOCK_GESTIONADO_POR_INVENTARIO/);
});
