# ADR-0066 — Transacciones de una sola conexión en `orders-service` y guard de anidamiento

- **Fecha:** 2026-12-29
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0054](./0054-rls-obligatorio.md),
  [ADR-0064](./0064-platform-admin-rls-fail-closed.md),
  `docs/rules/db/01-database.md` (R-DB-3, R-DB-8)

## Contexto

La auditoría P0-4 confirmó un deadlock de pool en el hot path de
`orders-service`. `Checkout::transicionar` abría una transacción
(`self.db.transaccion()`) para mantener el `pg_advisory_xact_lock` de la orden
y, dentro de esa misma transacción, llamaba a:

1. `OrderEventStore.historia_de(&self.db, order_id)`, que abría una segunda
   transacción/conexión del pool;
2. `TiposOrden::validar(...)`, que abría a su vez dos transacciones propias
   (`obtener` y la consulta de `transiciones_orden`).

Con el pool por defecto (`DATABASE_POOL_MAX=4`), 4 transiciones simultáneas
retenían las 4 conexiones y cada una esperaba una quinta para leer la historia
o validar la transición: el pool quedaba completamente bloqueado hasta el
`acquire_timeout` de sqlx (~30 s) y las peticiones devolvían 500. El patrón
afectaba a pagos, expiración TTL, consumidor de stock, logística, cotizaciones
y transiciones administrativas. Durante la auditoría se detectó además el
mismo anidamiento en `Suscripciones::listar_ejecuciones` (`self.buscar` dentro
de una transacción).

Se reprodujo con una prueba de integración real: 4 transiciones simultáneas
sobre 4 órdenes distintas con `DATABASE_POOL_MAX=4` no completaron y agotaron
el timeout de 3 s antes del fix; tras el fix completan en milisegundos.

## Decisión

1. **Lectura de historia en la transacción actual.** Se añade
   `OrderEventStore::historia_de_en_tx(&mut Transaction, order_id)`; la versión
   `historia_de(&Db, …)` queda como envoltorio que abre una única transacción y
   delega en la primera. `Checkout::transicionar` usa la variante `_en_tx`.
2. **Validación de matriz en la transacción actual.** Se añade
   `TiposOrden::validar_en_tx(&mut Transaction, tipo, desde, hasta)`; `validar`
   abre una única transacción y delega. `transicionar` ya no abre conexiones
   adicionales dentro de su transacción.
3. **Suscripciones sin anidamiento.** `listar_ejecuciones` comprueba la
   existencia de la suscripción con la misma transacción en lugar de llamar a
   `buscar()`.
4. **Guard de CI (R-DB-8).** Se añade la suite `database-transactions`
   (`scripts/rules/db/transacciones.test.mjs` + analizador
   `scripts/config/transaction-nesting.mjs`), registrada en el manifiesto y
   ejecutada por `rules:check` en CI. Detecta, para `orders-service`, cualquier
   llamada que adquiera otra conexión/transacción mientras una transacción está
   activa (incluidas llamadas indirectas a helpers que abren su propia
   transacción y adquisiciones multilínea). El analizador incluye pruebas
   positivas/negativas para evitar falsos verdes.
5. **Regresión de concurrencia.** `tests/pedidos_pg.rs` incorpora
   `debe_completar_cuatro_transiciones_concurrentes_con_pool_de_cuatro`, que
   fuerza `DATABASE_POOL_MAX=4`, crea 4 órdenes y ejecuta simultáneamente
   transiciones de pago, expiración TTL, stock fallido y logística; exige que
   las 4 terminen con el estado esperado dentro del timeout.

## Consecuencias

- Cada transición de orden ocupa exactamente una conexión del pool; los picos
  concurrentes ya no se bloquean entre sí ni compiten por una quinta conexión.
- Los helpers que necesiten leer o escribir datos relacionados con una orden
  dentro de una transacción deben aceptar `&mut Transaction` (`*_en_tx`) en
  lugar de `&Db`.
- El guard R-DB-8 falla en CI si reaparece el patrón en `orders-service`. Los
  servicios fuera de este alcance deben aplicar el mismo patrón `_en_tx` al
  intervenir sus transacciones y podrán incorporarse al guard sin cambiar la
  regla.
- No hay cambios de esquema ni de contrato HTTP; el comportamiento funcional y
  las respuestas se conservan.

## Criterios de aceptación

- `cargo test --locked --test pedidos_pg debe_completar_cuatro_transiciones…`
  pasa con `DATABASE_POOL_MAX=4` (y falla por timeout si se reintroduce una
  lectura `&self.db` dentro de la transacción).
- `node scripts/cli.mjs rules --only database-transactions --mode repo` pasa y
  falla si se añade una adquisición anidada en `orders-service`.
- `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`,
  suite completa de `orders-service`, `npm run lint` y `rules:check` en verde.
