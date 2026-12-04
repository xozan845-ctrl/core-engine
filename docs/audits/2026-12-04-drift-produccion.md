# Drift de producción — versión desplegada y runbook de deploy

- **Fecha:** 2026-12-04
- **Base:** `develop` @ `e82428a2`.
- **Alcance:** verificación de que producción ejecuta la release promovida;
  endpoint `GET /version`, herramienta `prod:drift` y runbook de deploy.
- **Regla:** R-CD-12 (smoke/verificación post-deploy) y R-CD-13 (rollback).

## 1. Hallazgo

El 2026-12-04, tras promover `v1.16.1` a `:prod`, la comprobación pública
mostró:

| Señal | Valor | Lectura |
|---|---|---|
| `GET /health` | `200`, `uptime_seg = 337510` | El proceso llevaba ~3,9 días arrancado (≈ 2026-11-30) |
| `GET /ready` sin clave | `404` | Puede ser una imagen anterior **o** la ocultación normal sin `x-internal-key` |
| `GET /version` | no existía | No había forma pública de saber la versión desplegada |

La última release confirmada en GHCR era `v1.16.1`, pero el host no se había
reiniciado desde antes de `v1.15.0`. `promote.yml` había movido `:prod`; el
redeploy del host no ocurrió.

## 2. Causa raíz

1. `promote.yml` solo copia la etiqueta `:prod`; **no despliega** el host.
2. El auto-deploy de Dockploy en cada push a `main` se ejecuta **antes** de que
   `promote.yml` mueva `:prod`, así que puede arrancar la release anterior.
3. No había una verificación post-promoción que comparara lo desplegado con el
   tag. `/ready` exige clave y responde `404` sin ella, así que no sirve como
   señal pública de versión.
4. El runbook describía `deploy.yml env=prod` como si desplegara producción;
   en realidad levanta un stack efímero en el runner.

## 3. Cambios aplicados

- **`GET /version`** en el gateway: público, devuelve `{servicio, version}`.
  La versión se inyecta en el build como `APP_VERSION` (tag `vX.Y.Z` en
  `release.yml`, `stage-<sha>` en `stage-images.yml`); en local cae a la versión
  del crate. No expone commit, configuración ni credenciales.
- **`scripts/tools/prod-drift.mjs`** (`npm run prod:drift`): compara
  `GET /version` con el último tag `v*`; falla con un mensaje accionable si hay
  drift o si la imagen no expone la ruta.
- **`.github/workflows/prod-drift.yml`**: ejecución diaria y manual; falla si
  producción no está en la última release.
- **Runbook de entrega**: separa stage (stack efímero) de producción (Dockploy),
  documenta el Redeploy manual y las verificaciones (`/health`, `/ready`,
  `prod:drift`, `smoke:remote`).
- **`docs/dockploy-setup.md`** y ADR-0005/ADR-0015: `/version` público y
  corrección del número real de servicios (15).

## 4. Verificación ejecutada

| Comando / suite | Resultado |
|---|---|
| `cargo test --locked` (api-gateway) | ✅ incluye `/version` y `APP_VERSION` |
| `cargo clippy --locked --all-targets -- -D warnings` | ✅ |
| `cargo fmt --check` | ✅ |
| `npm run test:smoke` | ✅ incluye `prod-drift.test.mjs` |
| `npm run rules:check` | ✅ |
| `npm run lint` | ✅ |
| `npm run architecture:check` | ✅ |
| `npm run baseline:guard` | ✅ |

`npm run prod:drift` contra producción **falla a propósito** hasta que se
redespliegue una imagen con `/version` (la próxima release que incluya este
cambio).

## 5. Pendiente

1. **Redesplegar producción** en Dockploy (`core-engine` → `produccion` →
   Redeploy) después de promover la release que incluya este cambio
   (`v1.17.0` o posterior); verificar `/version` y `npm run prod:drift`.
2. Configurar `SMOKE_ADMIN_EMAIL`/`SMOKE_ADMIN_PASSWORD` en el environment
   `prod` para el smoke remoto real.
3. Revisar por qué el auto-deploy de Dockploy no aplicó `v1.15.0` (credencial
   GHCR, compose o auto-deploy deshabilitado) y decidir si se mantiene o se
   sustituye por un Redeploy explícito tras `promote.yml`.
4. Opcional: webhook de despliegue de Dockploy como paso final de `promote.yml`
   (requiere ADR/enmienda de R-CD-6/R-CD-10).

## 6. Rollback

Sin migraciones. Revertir el commit y redesplegar; `/version` deja de existir y
el resto de rutas no cambia.
