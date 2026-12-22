# Guía de correcciones backend — cierre del refactor `retail` / `flota`

- **Fecha**: 2026-12-22
- **Estado base**: rama `main`, HEAD `72b0c819` (`v1.28.0`), árbol limpio
- **Contexto**: el refactor de alcance `retail`/`flota` (ADR-0059, ADR-0060,
  ADR-0061) ya está implementado y las verificaciones base pasan, pero la
  revisión encontró **2 problemas P0**, **2 brechas de cobertura P1** y
  **limpieza P2** antes de considerarlo cerrado.
- **Documentos de referencia**:
  - `docs/adr/0059-alcance-verticales-retail-flota.md`
  - `docs/adr/0060-retiro-scheduling-service-y-reserva.md`
  - `docs/adr/0061-limpieza-dura-catalogo-y-scheduling.md`
  - `docs/plan-verticales-retail-flota.md`

---

## 1. Reglas de trabajo (leer antes de tocar código)

1. **No editar migraciones ya aplicadas/registradas** (`R-DB-6`). Todo cambio
   de BD va en una migración nueva en `infra/db/supabase/migrations/` y se
   registra con:
   ```bash
   npm run db:migrations -- --update
   ```
   Nunca tocar `20261221_02`…`20261221_07` ni los archivos de
   `infra/db/init/`: el manifiesto `scripts/config/db-migrations.json` falla
   ante cualquier cambio de hash.
2. **No ramificar por vertical/pack fuera de `identity-service`** (`R-AR-5`).
   El resto de servicios se gatea por capacidades.
3. **No usar `git add .` / `git add -A` / `git commit -a`** (`R-GA-1`): armar
   el stage explícitamente por archivo.
4. **Conventional Commits** con ámbito válido y en imperativo/presente (ver
   `docs/rules/git/02-commits.md`). Sugerencias:
   - `fix(integration): alinear fixture de packs retail y flota (R-AF-5)`
   - `fix(db): remediar capacidades por negocio de tenants retirados (R-DB-6, R-SB-2)`
   - `test(identity): aplicar migraciones incrementales en fixtures Rust (R-DB-6)`
   - `refactor(rules): adaptar regla de capacidades a servicios Rust (R-AR-5)`
   - `docs(docs): actualizar estado del plan y limpiar referencias (R-DO-8)`
5. **Cada PR debe pasar CI por sí solo**. No mezclar cambios de migración de
   datos con refactors de tests o documentación si se puede evitar.
6. No eliminar/renombrar `pack_retail` v1 sin revisar ADR-0057 y los fixtures
   que lo usan (`qa-harness`, `smoke.mjs`, `security/k6/order-flow.js`).
   `pack_retail` sigue `activo=true` como histórico/deprecado.

---

## 2. Resumen priorizado

| Prioridad | Problema | Archivos clave | Resultado esperado |
|---|---|---|---|
| **P0-A** | `npm run test:integration` falla sobre una BD inicializada con el esquema completo: `vertical-packs.test.mjs` espera 2 packs activos, pero el esquema real tiene 4 (`pack_retail_ecommerce` y `pack_retail_restaurante` también activos). La suite CI actual usa un fixture parcial que no carga `99z_retail_packs*.sql` y oculta el problema. | `scripts/integration/esquema.mjs`, `scripts/integration/vertical-packs.test.mjs` | Integración pasa tanto en BD limpia CI-style como en BD inicializada con `apply.sh` completa; los packs retail especializados quedan cubiertos por tests. |
| **P0-B** | La remediación de tenants retirados dejó `identity.negocio_capacidades` y `identity.negocio_addons` sin limpiar/reconstruir: capacidades retiradas (`agenda_recursos`, `historia_clinica`, `recetas`) pueden quedar `activo=true`; un tenant `farmacia→retail` queda con capacidades del pack viejo y sin entitlement de `inventario_lotes` en `negocio_addons`. | nueva migración `20261222_01_...sql`, test de integración | Estado consistente para cualquier tenant migrado; `multi-vertical-check`/tests detectan regresiones; `inventario_lotes` como add-on de `retail` queda registrado donde corresponda. |
| **P1-A** | Los tests Rust de identity (`http_auth.rs`, `auth_pg.rs`) solo aplican `infra/db/init/*.sql`; no aplican las migraciones incrementales 04–07. Pasan por la allowlist de la app pero la BD de test conserva 5 verticales activas, packs/capacidades retiradas y no tiene triggers/CHECK. | `packages/identity-service/tests/http_auth.rs`, `packages/identity-service/tests/auth_pg.rs` | Los fixtures Rust reflejan el esquema final (o documentan explícitamente la excepción); los tests de identidad corren contra el estado real. |
| **P1-B** | El check `R-AR-5: los servicios de feature exigen capacidades, no rubro` sigue recorriendo `*.controller.ts` y rutas `.ts` (heredado de Node) en un monorepo Rust: hoy es vacío. | `scripts/rules/architecture/agnosticismo.test.mjs` | Regla efectiva para Rust (o reemplazada por un check válido) sin falsos verdes. |
| **P2** | Limpieza menor de docs/comentarios/fixtures; actualización del plan/ADR; alineación opcional de consumidores a `pack_retail_ecommerce`. | ver sección 6 | Documentación y ejemplos coherentes; sin impacto funcional. |

---

## 3. P0-A — Corregir fixture de integración y test de packs

### 3.1 Reproducción

Sobre una BD inicializada con todas las migraciones reales:

```bash
# ejemplo con PostgreSQL efímero accesible en localhost:55432
sh infra/db/apply.sh                # aplicar todo el esquema (con PGHOST/PGUSER/etc.)
TEST_DATABASE_URL='postgres://core_engine_test:test_only@127.0.0.1:55432/core_engine_test' \
  npm run test:integration
```

Fallo actual:

```text
✖ los packs activos solo cubren verticales soportadas
AssertionError: actual incluye:
  pack_retail_ecommerce (retail)
  pack_retail_restaurante (retail)
expected: solo pack_flota, pack_retail
```

Causa:

- `scripts/integration/esquema.mjs` (`MIGRACIONES`) no incluye las
  migraciones de packs retail especializados (`99z_retail_packs.sql`,
  `99z_retail_packs_servicios.sql`).
- `scripts/integration/vertical-packs.test.mjs` crea un esquema mínimo con
  solo `01_esquemas`, `01e_adr25_empresas`, `24_multi_vertical`,
  `29_vertical_packs`, `30_pack_backfill`; por eso el estado real con 4
  packs activos no se refleja.

### 3.2 Cambios exactos recomendados

#### A) `scripts/integration/esquema.mjs`

Añadir al final de `MIGRACIONES` (respetando dependencias; ya existen
`32_pack_builder.sql`, `99_regiones_tributarias.sql` y
`99z_regiones_fiscal_completo.sql`):

```js
const MIGRACIONES = [
  // ... lista actual ...
  '97_fiscal_tenant.sql',
  '99_regiones_tributarias.sql',
  '99z_regiones_fiscal_completo.sql',
  '99z_retail_packs.sql',
  '99z_retail_packs_servicios.sql',
];
```

Nota: no añadir `99z_retail_packs_legacy.sql` en este fixture salvo que
también se incluyan sus dependencias (`identity.negocios`,
`identity.negocio_capacidades`, `identity.negocio_addons`, p. ej.
`77_negocios_empresa.sql`, `78_negocios_capacidades.sql`,
`99z_negocio_addons.sql` y lo que requieran). Para el objetivo de este fix
basta con las dos migraciones indicadas.

#### B) `scripts/integration/vertical-packs.test.mjs`

Opción recomendada (elimina la duplicación de fixtures y garantiza que todas
las suites compartan el mismo esquema final):

```js
import { asegurarEsquemaFinal } from './esquema.mjs';

before(async () => {
  client = new pg.Client({ connectionString });
  await client.connect();
  await client.query('SELECT pg_advisory_lock(38194201)');
  try {
    await asegurarEsquemaFinal(client);
  } finally {
    await client.query('SELECT pg_advisory_unlock(38194201)');
  }
});
```

Si se prefiere conservar la lista local de migraciones, actualizarla para
incluir los prerrequisitos de `99z_retail_packs.sql`
(`32_pack_builder.sql`, `97_fiscal_tenant.sql`, `99_regiones_tributarias.sql`,
`99z_regiones_fiscal_completo.sql`) y las dos migraciones de packs; lo más
simple y seguro es reutilizar `asegurarEsquemaFinal`.

Actualizar la expectativa del test de packs activos:

```js
assert.deepEqual(rows, [
  { codigo: 'pack_flota', version: 1, vertical_codigo: 'flota' },
  { codigo: 'pack_retail', version: 1, vertical_codigo: 'retail' },
  { codigo: 'pack_retail_ecommerce', version: 1, vertical_codigo: 'retail' },
  { codigo: 'pack_retail_restaurante', version: 1, vertical_codigo: 'retail' },
]);
```

Añadir/ajustar cobertura de packs especializados:

- `pack_retail_ecommerce` incluye activos `catalogo_items`,
  `inventario_stock`, `codigo_barras`, `fulfillment_delivery`,
  `fulfillment_pickup`, `facturacion`, `liquidaciones`,
  `facturacion_electronica`, `resenas_verificadas`, `analitica_negocios` y
  `fulfillment_digital`.
- `pack_retail_restaurante` incluye `mesas` activo y
  `fulfillment_digital` inactivo.
- Ningún pack activo incluye `historia_clinica`, `recetas` ni
  `agenda_recursos`.
- `inventario_lotes` sigue existiendo solo como add-on opcional de
  `retail` en `identity.vertical_capacidades` con `activo=false`.

#### C) Verificación esperada

```bash
# 1) BD limpia estilo CI (fixture parcial por orden de suites)
TEST_DATABASE_URL=... npm run test:integration
TEST_DATABASE_URL=... npm run multi-vertical:check

# 2) BD inicializada con apply.sh completo (caso que hoy falla)
PGHOST=... PGPORT=... PGUSER=... PGPASSWORD=... PGDATABASE=... \
MIGRATIONS_DIR="$PWD/infra/db" CORE_ENGINE_APP_PASSWORD=... \
  sh infra/db/apply.sh
TEST_DATABASE_URL=... npm run test:integration
TEST_DATABASE_URL=... npm run multi-vertical:check
```

Resultado esperado: ambas rutas en verde; `multi-vertical:check` reporta
`packs_activos: 4` (en BD completa) y `empresas: 0` en BD limpia.

---

## 4. P0-B — Migración correctiva de remediación de capacidades por negocio

### 4.1 Problema detectado

Reproducción con datos de prueba (se confirmó manualmente):

- `20261221_04_alcance_verticales_retail_flota.sql`:
  - desactiva `historia_clinica`, `recetas`, `agenda_recursos` en
    `identity.capacidades` y en `identity.empresa_capacidades`;
  - **no toca** `identity.negocio_capacidades` ni `identity.negocio_addons`.
- `20261221_06_limpieza_catalogo_retirado.sql`:
  - reubica `empresas`/`negocios` de `farmacia` y de `belleza`/`dental`
    (estas quedan `inactiva`/`inactivo`) a `retail` +
    `pack_retail_ecommerce`;
  - marca `pack_migraciones` como `aplicado`;
  - **no reconstruye capacidades por negocio ni empresa** hacia el pack
    destino;
  - **no registra `inventario_lotes` en `negocio_addons`**.

Resultado tras 04–07 en un tenant de prueba con negocio en `belleza`/`dental`
o `farmacia`:

```sql
SELECT negocio_id, capacidad_codigo, activo
  FROM identity.negocio_capacidades
 WHERE capacidad_codigo IN ('historia_clinica','recetas','agenda_recursos');
-- puede devolver filas con activo = true (ERROR de consistencia)
```

Y en un tenant migrado de farmacia:

- `negocio_capacidades` conserva capacidades del pack viejo en lugar de las
  de `pack_retail_ecommerce`;
- `negocio_addons` no tiene `inventario_lotes` aunque el negocio lo tuviera
  activo;
- `empresa_capacidades` queda desincronizada respecto de
  `negocio_capacidades` (la autoridad por negocio es
  `negocio_capacidades`, ver `packages/identity-service/src/dominio/capacidades.rs`).

### 4.2 Nueva migración

Crear, por ejemplo:
`infra/db/supabase/migrations/20261222_01_remediacion_capacidades_tenants.sql`
(usar el siguiente nombre disponible; no editar 04–07). Debe ser:

- transaccional (`BEGIN; ... COMMIT;`);
- idempotente;
- tolerante a esquemas parciales con `to_regclass(...) IS NOT NULL` (las
  fixtures de integración no crean todas las tablas);
- registrada después con `npm run db:migrations -- --update`.

#### Paso A — Desactivar capacidades retiradas en todos los niveles

```sql
BEGIN;

DO $$
BEGIN
  IF to_regclass('identity.empresa_capacidades') IS NOT NULL THEN
    UPDATE identity.empresa_capacidades
       SET activo = false, actualizado_en = NOW()
     WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')
       AND activo;
  END IF;

  IF to_regclass('identity.negocio_capacidades') IS NOT NULL THEN
    UPDATE identity.negocio_capacidades
       SET activo = false, actualizado_en = NOW()
     WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')
       AND activo;
  END IF;

  IF to_regclass('identity.negocio_addons') IS NOT NULL THEN
    UPDATE identity.negocio_addons
       SET activo = false, actualizado_en = NOW()
     WHERE capacidad_codigo IN ('historia_clinica', 'recetas', 'agenda_recursos')
       AND activo;
  END IF;
END $$;
```

#### Paso B — Reconstruir capacidades de negocios migrados desde farmacia

Objetivo: para los tenants identificables como migrados de farmacia
(`identity.pack_migraciones.vertical_origen = 'farmacia'` y
`empresas.vertical_id = 'retail'`,
`empresas.pack_codigo = 'pack_retail_ecommerce'`), dejar:

1. `negocio_capacidades` con las capacidades del pack destino
   `pack_retail_ecommerce@1` (mismo patrón que
   `infra/db/init/99z_retail_packs_legacy.sql`, que ya hace esto para el pack
   legacy);
2. los add-ons activos que el negocio ya tenía y sigan siendo capacidades
   disponibles en la vertical `retail` (comparar contra
   `identity.vertical_capacidades` de `retail`), registrados en
   `identity.negocio_addons` con `origen = 'legacy'` y una `referencia`
   trazable (p. ej. `'migracion_farmacia_retail'`);
3. específicamente `inventario_lotes`: si el negocio lo tenía activo antes
   de la migración, debe quedar activo en `negocio_capacidades` **y**
   existir el entitlement activo en `negocio_addons`;
4. `empresa_capacidades` como resumen/unión de los `negocio_capacidades` de
   la empresa (misma lógica de `bool_or`/`MIN(config::text)::jsonb` del
   archivo `99z_retail_packs_legacy.sql`);
5. registrar en `pack_migraciones.detalles` una marca de remediación (p. ej.
   `jsonb_set`/`|| '{"capacidades_remediadas": true}'`).

Esquema de implementación sugerido (adaptar y probar; usar tablas temporales
`ON COMMIT DROP`):

```sql
-- 1) Capturar negocios de empresas migradas desde farmacia
CREATE TEMP TABLE _farm_migrated_negocios ON COMMIT DROP AS
SELECT n.id AS negocio_id,
       n.empresa_id,
       n.pack_codigo,
       n.pack_version
  FROM identity.negocios n
  JOIN identity.empresas e ON e.id = n.empresa_id
  JOIN identity.pack_migraciones pm ON pm.empresa_id = e.id
 WHERE pm.vertical_origen = 'farmacia'
   AND e.vertical_id = 'retail'
   AND n.vertical_id = 'retail'
   AND e.pack_codigo = 'pack_retail_ecommerce'
   AND e.estado <> 'inactiva';

-- 2) Capturar qué negocios tenían inventario_lotes activo
CREATE TEMP TABLE _farm_lotes ON COMMIT DROP AS
SELECT DISTINCT nc.negocio_id
  FROM identity.negocio_capacidades nc
  JOIN _farm_migrated_negocios m ON m.negocio_id = nc.negocio_id
 WHERE nc.capacidad_codigo = 'inventario_lotes'
   AND nc.activo = true;

-- 3) Convertir en add-ons legacy las capacidades activas que no estén en el
--    pack destino pero sí disponibles en la vertical retail (excepto retiradas)
INSERT INTO identity.negocio_addons
  (negocio_id, capacidad_codigo, activo, origen, referencia,
   inicio_en, creado_en, actualizado_en)
SELECT nc.negocio_id, nc.capacidad_codigo, true, 'legacy',
       'migracion_farmacia_retail', NOW(), NOW(), NOW()
  FROM identity.negocio_capacidades nc
  JOIN _farm_migrated_negocios m ON m.negocio_id = nc.negocio_id
  JOIN identity.vertical_capacidades vc
    ON vc.vertical_codigo = 'retail'
   AND vc.capacidad_codigo = nc.capacidad_codigo
 WHERE nc.activo = true
   AND nc.capacidad_codigo NOT IN ('historia_clinica', 'recetas', 'agenda_recursos')
   AND NOT EXISTS (
     SELECT 1 FROM identity.pack_capacidades pc
      WHERE pc.pack_codigo = m.pack_codigo
        AND pc.pack_version = m.pack_version
        AND pc.capacidad_codigo = nc.capacidad_codigo
        AND pc.activo = true
   )
ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
  SET activo = true, actualizado_en = NOW();

-- 4) Sincronizar negocio_capacidades con el pack destino
DELETE FROM identity.negocio_capacidades nc
USING _farm_migrated_negocios m
WHERE nc.negocio_id = m.negocio_id
  AND NOT (
    nc.capacidad_codigo IN (
      SELECT pc.capacidad_codigo
        FROM identity.pack_capacidades pc
       WHERE pc.pack_codigo = m.pack_codigo
         AND pc.pack_version = m.pack_version
         AND pc.activo = true
    )
    OR EXISTS (
      SELECT 1 FROM identity.negocio_addons na
       WHERE na.negocio_id = nc.negocio_id
         AND na.capacidad_codigo = nc.capacidad_codigo
         AND na.activo = true
         AND (na.fin_en IS NULL OR na.fin_en > NOW())
    )
  );

INSERT INTO identity.negocio_capacidades
  (negocio_id, capacidad_codigo, config, activo, actualizado_en)
SELECT m.negocio_id, pc.capacidad_codigo, pc.config, pc.activo, NOW()
  FROM _farm_migrated_negocios m
  JOIN identity.pack_capacidades pc
    ON pc.pack_codigo = m.pack_codigo
   AND pc.pack_version = m.pack_version
ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
  SET config = EXCLUDED.config,
      activo = EXCLUDED.activo,
      actualizado_en = NOW();

-- 5) Garantizar inventario_lotes activo y con entitlement si lo tenía
INSERT INTO identity.negocio_addons
  (negocio_id, capacidad_codigo, activo, origen, referencia,
   inicio_en, creado_en, actualizado_en)
SELECT negocio_id, 'inventario_lotes', true, 'legacy',
       'migracion_farmacia_retail', NOW(), NOW(), NOW()
  FROM _farm_lotes
ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
  SET activo = true, actualizado_en = NOW();

INSERT INTO identity.negocio_capacidades
  (negocio_id, capacidad_codigo, config, activo, actualizado_en)
SELECT negocio_id, 'inventario_lotes', '{}'::jsonb, true, NOW()
  FROM _farm_lotes
ON CONFLICT (negocio_id, capacidad_codigo) DO UPDATE
  SET activo = true, actualizado_en = NOW();

-- 6) Recalcular resumen empresa_capacidades desde negocio_capacidades
--    (patrón 99z_retail_packs_legacy.sql; incluir solo empresas afectadas)
```

**Importante**: revisar el caso de negocios de empresas migradas que no
tengan filas en `negocio_capacidades` (fallback legacy) y envolver todos los
pasos en `DO $$ IF to_regclass(...) IS NOT NULL ... END $$` para que las
fixtures parciales no fallen. Para `belleza`/`dental` (empresas/negocios
marcados inactivos por ADR-0061), basta con el Paso A (no reactivar
capacidades ni reconstruir packs), ya que están archivados.

#### Paso C — Tests de regresión

- Añadir un test de integración que simule un tenant migrado y verifique:
  1. `negocio_capacidades` no tiene `agenda_recursos`, `historia_clinica`,
     `recetas` activas;
  2. `negocio_addons` no tiene esas capacidades activas;
  3. un negocio migrado de farmacia con `inventario_lotes` activo conserva
     `inventario_lotes` activo en `negocio_capacidades` y tiene fila activa
     en `negocio_addons`;
  4. `negocio_capacidades` contiene las capacidades activas de
     `pack_retail_ecommerce@1`;
  5. `empresa_capacidades` coincide con la unión de sus negocios.
- Opción de fixture: extender `scripts/integration/esquema.mjs` con las
  migraciones mínimas necesarias para `identity.negocios`,
  `identity.negocio_capacidades` y `identity.negocio_addons`
  (`77_negocios_empresa.sql`, `78_negocios_capacidades.sql`,
  `99z_negocio_addons.sql`, verificando dependencias), o crear una suite
  dedicada con su propio esquema mínimo.
- Extender también `scripts/tools/multi-vertical-check.mjs` (si se desea
  defensa permanente) para reportar capacidades retiradas activas en
  `negocio_capacidades` cuando la tabla exista; añadir unidad en
  `multi-vertical-check.test.mjs`.
- Verificación SQL manual tras aplicar la migración:

```sql
-- Debe devolver 0 filas
SELECT (SELECT COUNT(*) FROM identity.empresa_capacidades
         WHERE capacidad_codigo IN ('historia_clinica','recetas','agenda_recursos')
           AND activo)
     + (SELECT COUNT(*) FROM identity.negocio_capacidades
         WHERE capacidad_codigo IN ('historia_clinica','recetas','agenda_recursos')
           AND activo)
     + (SELECT COUNT(*) FROM identity.negocio_addons
         WHERE capacidad_codigo IN ('historia_clinica','recetas','agenda_recursos')
           AND activo) AS pendientes;
```

---

## 5. P1 — Cobertura de tests y reglas

### 5.1 P1-A · Fixtures Rust de `identity-service`

Archivos:
- `packages/identity-service/tests/http_auth.rs`
- `packages/identity-service/tests/auth_pg.rs`

Hoy `provisionar()` hace `DROP SCHEMA ...`, aplica todos los archivos de
`infra/db/init/*.sql` ordenados y **no aplica**
`infra/db/supabase/migrations/*.sql`.

**Cambio recomendado**: después del loop de `init`, aplicar en orden
lexicográfico todas las migraciones de `infra/db/supabase/migrations/*.sql`
como hace `apply.sh`, o al menos las incrementales relevantes
(`20261221_03`… última). Verificar que los tests existentes siguen pasando:

```bash
cd packages/identity-service
TEST_DATABASE_URL=... cargo test --locked
```

Comprobar que al aplicar el esquema completo en los tests:
- `GET /api/v2/packs/verticales` sigue devolviendo `[flota, retail]`;
- `debe_crear_negocios_y_acotar_roles_e_invitaciones` sigue creando el
  negocio de flota con `pack_flota`;
- los tests de packs legacy/retail especializados siguen verdes;
- añadir una aserción SQL de que `identity.verticales` solo tiene
  `retail`/`flota` (o dejar eso en `vertical-scope.test.mjs` si prefieren no
  duplicar).

Nota: los tests Rust son independientes de `scripts/integration`; no hace
falta aplicar `99z_retail_packs_legacy.sql` antes de los tests si el
`provisionar` aplica todas las migraciones en orden real (las init ya
incluyen todo, luego las incrementales 03–07 y la nueva de remediación).

### 5.2 P1-B · Regla de agnosticismo en Rust

Archivo: `scripts/rules/architecture/agnosticismo.test.mjs`

El test:

```js
test('R-AR-5: los servicios de feature exigen capacidades, no rubro', () => {
  // hoy: walkFiles(... nombre.endsWith('.controller.ts') ...)
});
```

sigue buscando `*.controller.ts` y las rutas de
`CONTROLADORES_TRANSVERSALES` (`packages/orders-service/src/...controller.ts`,
etc.), que no existen en el monorepo Rust; por tanto pasa siempre sin
inspeccionar nada.

**Cambio recomendado** (elegir una opción y dejar el test efectivo):

- Opción 1 (simple y verificable): recorrer `packages/*/service.json` y
  exigir que todo servicio de feature (excluyendo
  identity/api-gateway/storage/notifications) declare `spec.capabilities` no
  vacío, y que su código fuente Rust (`src/http/*.rs` o `src/*.rs`) contenga
  alguna llamada de autorización por capacidad (p. ej. `exigir_capacidad`,
  `CapabilityGuard`, `autorizar(` con capacidades, `capacidades.activas`…).
  Ajustar los nombres reales al patrón existente en los servicios y dejar un
  mensaje claro si un servicio nuevo no cumple.
- Opción 2 (si no se quiere un check heurístico): eliminar el check obsoleto
  `.ts` y sustituirlo por una regla sobre `service.json` + `docs/architecture`
  que no dé un falso verde; documentar la decisión en
  `docs/rules/architecture/03-conformidad.md`.

Además:
- `archivosDePaquetes()` y los tests de literales ya se adaptaron a `.rs`;
  mantenerlos.
- Verificar con `npm run rules:check` y con un caso negativo local (temporal)
  que el test falla si se añade una vertical retirada en un archivo Rust
  activo fuera de identity.

---

## 6. P2 — Limpieza menor (puede ir en PR aparte)

1. **Comentario obsoleto**: `packages/pricing-service/src/tarifas/mod.rs:6`
   dice que la disponibilidad sigue en `scheduling`; actualizar a que
   `scheduling-service`/agenda fue retirada (ADR-0060) y que la cotización
   por fechas es API independiente de pricing.
2. **Referencias de ejemplo en tests Rust**: varios servicios mantienen
   strings de ejemplo `"scheduling-service"`/`"/api/v2/scheduling/..."` en
   tests de métricas/logs/envelope (`packages/*/src/{metrics,logs,http/envelope}.rs`).
   No afectan producción, pero conviene cambiarlos por un servicio vigente
   (p. ej. `orders-service`) para no confundir búsquedas futuras. Buscar con:
   ```bash
   rg -n "scheduling" packages --glob '*.rs' --glob '!**/target/**'
   ```
   Excluir de esta limpieza los tests que verifican explícitamente que las
   rutas retiradas están denegadas/ausentes (`api-gateway/src/{proxy,policy}.rs`).
3. **`docs/plan-verticales-retail-flota.md`**: tiene las 86 casillas sin
   marcar y refleja el plan inicial; añadir arriba una sección
   “Estado de ejecución (2026-12-22)” con enlaces a ADR-0059/0060/0061 y a
   esta guía, o marcar las fases completadas. No reescribir el plan
   histórico si se prefiere conservarlo como línea base.
4. **ADR-0059 criterio 2**: menciona como packs activos permitidos solo
   `pack_retail_ecommerce`, `pack_retail_restaurante` y `pack_flota`, pero
   `pack_retail` v1 sigue `activo=true` como histórico/deprecado (ADR-0057 y
   fixtures lo usan). Precisar la redacción aclarando que `pack_retail`
   permanece activo solo como fila histórica/deprecada y no se ofrece en
   onboarding.
5. **Consumidores de `pack_retail` legacy** (opcional, no bloqueante):
   `qa-harness/src/runner/runner.js`, `qa-harness/README.md`,
   `scripts/tools/smoke.mjs`, `security/k6/order-flow.js` crean empresas con
   `pack_retail`. Funciona porque el pack sigue activo; si se quiere preparar
   su retiro futuro, migrarlos a `pack_retail_ecommerce` en un PR separado
   (recordar ADR-0057).
6. **`packages/README.md`** tiene referencias históricas a `ADR-0001..0050`
   (desactualizada antes del refactor); opcional actualizar el rango a
   `ADR-0001..0061`.

---

## 7. Orden de PRs sugerido

1. **PR 1 — Integración (P0-A)**
   - `scripts/integration/esquema.mjs`
   - `scripts/integration/vertical-packs.test.mjs`
   - Verificación: `test:integration` en BD limpia y en BD con `apply.sh`
     completa; `multi-vertical:check`.
2. **PR 2 — Remediación de tenants (P0-B)**
   - Nueva migración `20261222_01_remediacion_capacidades_tenants.sql`
   - `scripts/config/db-migrations.json` actualizado con
     `npm run db:migrations -- --update`
   - Test de integración con tenant simulado + extensión de
     `multi-vertical-check` si aplica.
   - Verificación: aplicar `apply.sh` dos veces; `test:integration`;
     `multi-vertical:check`; prueba SQL de cero capacidades retiradas
     activas.
3. **PR 3 — Fidelidad de tests y regla (P1)**
   - Fixtures Rust de identity (`http_auth.rs`, `auth_pg.rs`)
   - `scripts/rules/architecture/agnosticismo.test.mjs`
   - Verificación: `cargo test` de identity; `npm run rules:check`.
4. **PR 4 — Limpieza y documentación (P2)**
   - Comentarios/ejemplos/docs/ADR/plan.

---

## 8. Checklist final de aceptación

### Comandos obligatorios

```bash
npm run db:migrations
npm run rules:check
npm run architecture:check
npm run test:engine
npm run test:smoke

# con PostgreSQL efímero (CI rls-integration)
sh infra/db/apply.sh
sh infra/db/apply.sh   # idempotente: 0 aplicadas
TEST_DATABASE_URL=... npm run test:integration
TEST_DATABASE_URL=... npm run multi-vertical:check

# BD completa tipo producción: repetir integración
docker compose -f docker-compose.dev.yml up -d postgres db-migrate
TEST_DATABASE_URL=... npm run test:integration

# Rust tocado
cd packages/identity-service
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cd ../api-gateway && cargo test --locked
# si se toca orders-service: cargo test --locked en packages/orders-service

# Contratos generados
npm run swagger:export
git diff --exit-code docs/api docs/openapi docs/architecture
```

### Checks manuales / SQL

- `SELECT codigo FROM identity.verticales WHERE activo = true` →
  solo `{flota, retail}`.
- `SELECT codigo, version, vertical_codigo FROM identity.packs WHERE activo = true`
  → 4 packs retail/flota esperados; ninguno retirado.
- `identity.negocio_capacidades` / `identity.negocio_addons` / 
  `identity.empresa_capacidades`: cero filas activas de
  `historia_clinica`, `recetas`, `agenda_recursos`.
- Tenant migrado de farmacia: `inventario_lotes` activo en
  `negocio_capacidades` y en `negocio_addons` (si lo tenía activo).
- `GET /api/v2/packs/verticales` → solo `retail` y `flota`.
- `POST /api/v2/packs/verticales` → 404/405 (o denegado en gateway).
- `POST /api/v2/empresas` con `farmacia`/`pack_farmacia` → 400
  `VERTICAL_NO_SOPORTADA`.
- `POST /api/v2/onboarding` con `belleza`/`pack_belleza` → 400
  `VERTICAL_NO_SOPORTADA` aun con empresa previa/plan agotado.
- `npm run test:integration` verde en **ambas** rutas de base de datos
  (fixture CI y `apply.sh` completa).
- `npm run rules:check` verde y con el test de agnosticismo Rust ejecutando
  checks reales (no vacío).

### Archivos que **no** se deben tocar en estos PRs

- Migraciones históricas `infra/db/init/*.sql` (solo nuevas migraciones en
  `infra/db/supabase/migrations/`).
- Migraciones incrementales ya registradas `20261221_02`…`20261221_07`
  (la corrección va en una nueva).
- `docs/audits/*` históricos.
- `packages/scheduling-service/` (ya retirado).
