import { join, relative } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readText, walkFiles } from '../../engine/lib/fs.mjs';
import { buscarTransaccionesAnidadas } from '../../config/transaction-nesting.mjs';

/**
 * R-DB-8: una transacción usa una sola conexión del pool. En el hot path de
 * orders-service está prohibido abrir otra conexión (directamente o llamando a
 * helpers que abren su propia transacción) mientras se mantiene una
 * `sqlx::Transaction`; con `DATABASE_POOL_MAX=4` ese patrón bloquea el pool.
 */
const SERVICIO = 'orders-service';

export default defineSuite({
  id: 'database-transactions',
  area: 'db',
  rules: ['R-DB-8'],
  mode: 'repo',
  run: ({ test, assert }) => {
    test('R-DB-8: orders-service no abre conexiones anidadas dentro de transacciones', () => {
      const src = join(repoRoot, 'packages', SERVICIO, 'src');
      const archivos = walkFiles(src, (nombre) => nombre.endsWith('.rs'));
      const problemas = [];
      for (const archivo of archivos) {
        const fuente = readText(archivo);
        for (const problema of buscarTransaccionesAnidadas(fuente, relative(repoRoot, archivo))) {
          problemas.push(
            `${problema.archivo}:${problema.linea} (${problema.funcion}, tx=${problema.variable}) ` +
              `${problema.llamada}: ${problema.detalle}`,
          );
        }
      }
      assert.deepEqual(problemas, [], `Transacciones anidadas (R-DB-8):\n${problemas.join('\n')}`);
    });

    test('R-DB-8: el detector falla ante una lectura que abre otra transacción', () => {
      const fuente = `
        impl Checkout {
            async fn transicionar(&self, order_id: &str) -> Result<(), ApiError> {
                let mut tx = self.db.transaccion().await?;
                let historia = OrderEventStore.historia_de(&self.db, order_id).await?;
                self.tipos.validar(&estado.tipo_orden, &estado.estado, estado_nuevo).await?;
                tx.commit().await?;
                Ok(())
            }
            async fn validar(&self) -> Result<(), ApiError> {
                let mut tx = self.db.transaccion().await?;
                tx.commit().await?;
                Ok(())
            }
            async fn historia_de(&self) -> Result<(), ApiError> {
                let mut tx = self.db.transaccion().await?;
                tx.commit().await?;
                Ok(())
            }
        }
      `;
      const problemas = buscarTransaccionesAnidadas(fuente, 'prueba.rs');
      assert.ok(problemas.length >= 2, `se esperaban >=2 hallazgos, hubo ${problemas.length}`);
      assert.ok(problemas.some((p) => p.llamada === 'historia_de'));
      assert.ok(problemas.some((p) => p.llamada === 'validar'));
    });

    test('R-DB-8: el detector permite usar la misma transacción y transacciones secuenciales', () => {
      const fuente = `
        impl Checkout {
            async fn transicionar(&self, order_id: &str) -> Result<(), ApiError> {
                let mut tx = self.db.transaccion().await?;
                let historia = OrderEventStore.historia_de_en_tx(&mut tx, order_id).await?;
                self.tipos.validar_en_tx(&mut tx, "compra", "creada", "pagada").await?;
                tx.commit().await?;
                let _vista = self.vistas.encontrar(&self.db, order_id).await?;
                Ok(())
            }
            async fn historia_de_en_tx(
                &self,
                tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
            ) -> Result<(), ApiError> {
                sqlx::query("SELECT 1").execute(&mut **tx).await?;
                Ok(())
            }
        }
      `;
      assert.deepEqual(buscarTransaccionesAnidadas(fuente, 'prueba.rs'), []);
    });

    test('R-DB-8: el detector reconoce una adquisición multilínea y una función auxiliar', () => {
      const fuente = `
        impl Servicio {
            async fn operacion(&self) -> Result<(), ApiError> {
                let mut tx = self
                    .db
                    .transaccion()
                    .await?;
                let valor = auxiliar(&self.db).await?;
                tx.commit().await?;
                Ok(())
            }
            async fn auxiliar(&self) -> Result<i32, ApiError> {
                let mut tx = self.db.transaccion().await?;
                tx.commit().await?;
                Ok(1)
            }
        }
        async fn auxiliar(db: &Db) -> Result<i32, ApiError> {
            let mut tx = db.transaccion().await?;
            tx.commit().await?;
            Ok(1)
        }
      `;
      const problemas = buscarTransaccionesAnidadas(fuente, 'prueba.rs');
      assert.ok(problemas.some((p) => p.llamada === 'auxiliar'));
    });
  },
});
