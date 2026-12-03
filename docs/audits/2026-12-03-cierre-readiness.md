# Cierre de readiness — R-MS-11 en los 15 servicios

- **Fecha:** 2026-12-03
- **Base:** `develop` @ `6d070769` + este incremento.
- **Alcance:** los 11 servicios con base de datos que aún no exponían `/ready`,
  la readiness agregada del gateway y la exclusión de `/ready` del envelope.
- **Regla:** R-MS-11 (salud y readiness separadas).

## 1. Resultado

| Hallazgo original | Estado | Evidencia |
|---|---|---|
| 11 servicios con BD sin `/ready` | ✅ cerrado | `packages/*/src/http/mod.rs` exponen `GET /ready` |
| Gateway consultaba `/health` (liveness) como readiness | ✅ cerrado | `packages/api-gateway/src/readiness.rs` consulta `/ready` |
| Readiness agregada excluía `notifications`, `analytics` y `market-intelligence` | ✅ cerrado | lista de 15 servicios en producción y stage |
| `/ready` se envolvía en `{data, meta}` en respuestas 200 | ✅ cerrado | `/ready` en `RUTAS_SIN_ENVELOPE` de los 14 servicios con envelope |

La deuda arquitectónica baja de **29 a 18** entradas: se retiran las 11
entradas `readiness:*:ready` y desaparece la sección `readiness` de
`docs/architecture/deuda-arquitectura.md`.

## 2. Diseño aplicado

- Cada servicio con BD ejecuta `SELECT 1` contra su pool en `GET /ready`.
  Devuelve `200 {"listo":true}` si PostgreSQL responde y
  `503 {"listo":false}` si el pool no está configurado o la consulta falla.
- `/health` sigue siendo liveness puro: no consulta dependencias.
- `notifications-service` obtiene la BD con un accessor explícito de `AppState`.
- `storage-service` obtiene la BD a través de `Buckets`, dueño del pool.
- El gateway sondea los 15 servicios en paralelo (`join_all`), con timeout de
  1,5 s por sondeo y caché de 5 s. Así el peor caso agregado no crece con el
  número de servicios.
- La lista agregada incluye ahora `analytics` (3016),
  `market-intelligence` (3009) y `notifications` (3012), los tres servicios que
  la auditoría de producción señalaba como ausentes.

## 3. Verificación ejecutada

| Comando / suite | Resultado |
|---|---|
| `cargo check --locked` en los 12 crates afectados | ✅ |
| `cargo test --locked --lib --bins` en los 12 crates | ✅ 746 tests |
| `npm run architecture:check` | ✅ |
| `npm run baseline:guard` | ✅ |
| `npm run rules:check` | ✅ |
| `npm run lint` | ✅ |
| `npm run env:check` | ✅ |
| `npm run test:engine` | ✅ |
| `npm run test:smoke` | ✅ |

Pruebas nuevas por servicio: `debe_responder_ready_sin_base_de_datos`
(503 y `listo=false`), más la exclusión de `/ready` del envelope. En el gateway:
`debe_consultar_ready_y_no_health`, `debe_cubrir_los_servicios_criticos_de_la_auditoria`
y la lista actualizada a 15 servicios.

## 4. Pendiente

1. Añadir a `/ready` la comprobación de RabbitMQ en los servicios que lo usan;
   hoy la señal es PostgreSQL, igual que en los cuatro servicios ya existentes.
2. Verificar en stage el `503` real deteniendo PostgreSQL, y el `200` tras
   recuperarlo.
3. Ejecutar el smoke remoto de stage antes de promover.

## 5. Rollback

Sin migraciones ni cambios de esquema. El rollback es revertir el commit y
redesplegar; `/health` y las rutas de negocio no cambian de comportamiento.
