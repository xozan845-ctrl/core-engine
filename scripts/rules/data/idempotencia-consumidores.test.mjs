import { existsSync } from 'node:fs';
import { join, relative } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readText, walkFiles } from '../../engine/lib/fs.mjs';
import {
  auditarConsumidor,
  auditarInsertsEventosProcesados,
} from '../../config/consumer-idempotency.mjs';

/**
 * R-DI-4: los consumidores Rabbit reclaman el event_id al inicio de la misma
 * transacción del efecto (ON CONFLICT DO NOTHING RETURNING event_id), con
 * transaccion_servicio() explícito; sin SELECT previo ni marcas en otra
 * transacción.
 */
const CONSUMIDORES = [
  {
    archivo: 'packages/orders-service/src/consumer.rs',
    schema: 'orders',
  },
  {
    archivo: 'packages/stores-service/src/consumidor.rs',
    schema: 'stores',
  },
  {
    archivo: 'packages/notifications-service/src/consumidor.rs',
    schema: 'notifications',
  },
  {
    archivo: 'packages/market-intelligence-service/src/consumidor.rs',
    schema: 'intelligence',
  },
  {
    archivo: 'packages/logistics-service/src/consumidor.rs',
    schema: 'logistics',
  },
  {
    archivo: 'packages/inventory-service/src/consumidor.rs',
    schema: 'inventory',
    fuentesClaim: ['packages/inventory-service/src/reservas/procesados.rs'],
  },
  {
    archivo: 'packages/finance-service/src/consumidor.rs',
    schema: 'finance',
  },
  {
    archivo: 'packages/commissions-service/src/pedidos.rs',
    schema: 'commissions',
  },
  {
    archivo: 'packages/analytics-service/src/consumidor.rs',
    schema: 'analytics',
  },
];

export default defineSuite({
  id: 'data-idempotencia-consumidores',
  area: 'data',
  rules: ['R-DI-4'],
  mode: 'repo',
  run: ({ test, assert }) => {
    test('R-DI-4: todos los consumidores reclaman event_id en la transacción del efecto', () => {
      const problemas = [];
      for (const consumidor of CONSUMIDORES) {
        const ruta = join(repoRoot, consumidor.archivo);
        if (!existsSync(ruta)) {
          problemas.push(`${consumidor.archivo}: archivo de consumidor no encontrado`);
          continue;
        }
        const fuentesClaim = (consumidor.fuentesClaim ?? []).map((rel) =>
          readText(join(repoRoot, rel)),
        );
        problemas.push(
          ...auditarConsumidor({
            fuente: readText(ruta),
            archivo: consumidor.archivo,
            schema: consumidor.schema,
            fuentesClaim,
          }),
        );
      }
      assert.deepEqual(problemas, [], `Idempotencia de consumidores (R-DI-4):\n${problemas.join('\n')}`);
    });

    test('R-DI-4: todo INSERT en eventos_procesados del repo es un claim atómico', () => {
      const problemas = [];
      for (const servicio of walkFiles(join(repoRoot, 'packages'), (nombre) =>
        nombre.endsWith('-service'),
      )) {
        const src = join(servicio, 'src');
        if (!existsSync(src)) continue;
        for (const archivo of walkFiles(src, (nombre) => nombre.endsWith('.rs'))) {
          const fuente = readText(archivo);
          if (!fuente.includes('eventos_procesados')) continue;
          problemas.push(
            ...auditarInsertsEventosProcesados(fuente, relative(repoRoot, archivo)),
          );
        }
      }
      assert.deepEqual(problemas, [], `Claims de idempotencia (R-DI-4):\n${problemas.join('\n')}`);
    });

    test('R-DI-4: el detector falla ante precheck/INSERT no atómico o transacción de usuario', () => {
      const malo = `
        impl Consumidor {
            async fn manejar(&self) {
                let mut tx = self.db.transaccion().await?;
                let fila = sqlx::query("SELECT 1 FROM orders.eventos_procesados WHERE event_id = $1");
                let mut tx2 = self.db.transaccion_servicio().await?;
                sqlx::query("INSERT INTO orders.eventos_procesados (event_id, tipo) VALUES ($1, $2) ON CONFLICT (event_id) DO NOTHING");
                self.ya_procesado();
            }
        }
      `;
      const problemas = auditarConsumidor({ fuente: malo, archivo: 'malo.rs', schema: 'orders' });
      assert.ok(problemas.length >= 4, `se esperaban >=4 hallazgos, hubo ${problemas.length}`);
      assert.ok(problemas.some((p) => p.includes('transaccion() de usuario')));
      assert.ok(problemas.some((p) => p.includes('SELECT 1')));
      assert.ok(problemas.some((p) => p.includes('ya_procesado')));
      assert.ok(problemas.some((p) => p.includes('INSERT ... ON CONFLICT')));
      const inserts = auditarInsertsEventosProcesados(malo, 'malo.rs');
      assert.ok(inserts.length >= 1);
    });

    test('R-DI-4: el detector permite el claim atómico en la transacción del efecto', () => {
      const bueno = `
        impl Consumidor {
            async fn manejar(&self, evento: Value) {
                let mut tx = self.db.transaccion_servicio().await?;
                if !reclamar_evento_en_tx(&mut tx, "evento", "tipo").await? {
                    tx.commit().await?;
                    return Ok(());
                }
                // efecto...
                tx.commit().await?;
                Ok(())
            }
        }
        async fn reclamar_evento_en_tx(tx: &mut Transaction, id: &str, tipo: &str) -> Result<bool, Error> {
            let insertado = sqlx::query_scalar(
                "INSERT INTO orders.eventos_procesados (event_id, tipo)
                 VALUES ($1, $2) ON CONFLICT (event_id) DO NOTHING RETURNING event_id",
            ).fetch_optional(&mut **tx).await?;
            Ok(insertado.is_some())
        }
      `;
      assert.deepEqual(
        auditarConsumidor({ fuente: bueno, archivo: 'bueno.rs', schema: 'orders' }),
        [],
      );
      assert.deepEqual(auditarInsertsEventosProcesados(bueno, 'bueno.rs'), []);
    });
  },
});
