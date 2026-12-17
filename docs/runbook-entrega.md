# Runbook — Entrega: `release` → `promote` → `deploy`

Guía operativa para llevar un cambio desde `main` hasta un entorno. Une lo que
está repartido entre [`.github/README.md`](../.github/README.md),
[`docs/rules/cd/01-despliegue.md`](./rules/cd/01-despliegue.md) (`R-CD-1..8`) y
[`docs/rules/cd/02-entornos.md`](./rules/cd/02-entornos.md) (`R-CD-9..13`).

> **Idea clave.** Tres acciones distintas que se confunden a menudo:
> 1. **Release** — se construye **una imagen por servicio** una sola vez y se publica versionada (tag de Git).
> 2. **Promote** — se **copian por digest** las etiquetas a un entorno (`stage`/`prod`), sin reconstruir.
> 3. **Deploy** — se **arranca** el compose del entorno con esas imágenes y se valida el smoke.
>
> El **tag de Git** decide **qué versión**; el input **`environment`** decide **a qué entorno**.

---

## 1. Modelo mental

```mermaid
flowchart LR
    A[rama develop] -->|PR| B[staging]
    B -->|push| SI["stage-images.yml\n16 imágenes :stage"]
    B -->|PR, CI verde| C[main]
    C -->|git tag vX.Y.Z| R["release.yml\n16 imágenes + digests"]
    R -->|"promote.yml env=prod, source=vX.Y.Z"| P["GHCR :prod"]
    SI --> DS["deploy.yml env=stage → stack efímero"]
    P --> DP["Dockploy produccion → Redeploy manual"]
```

Cada servicio se publica y se promueve con su propia imagen:

```text
ghcr.io/xozan845-ctrl/core-engine-<servicio>:<tag|stage|prod>
```

Servicios: `api-gateway`, `identity-service`, `item-service`, `inventory-service`,
`pricing-service`, `stores-service`, `orders-service`, `logistics-service`,
`scheduling-service`, `commissions-service`, `finance-service`, `field-service`,
`market-intelligence-service`, `storage-service`, `notifications-service`,
`analytics-service` (16 imágenes en total).

> `deploy.yml env=prod` levanta un stack **efímero en el runner** para validar
> el compose; no despliega el host de producción. Producción se redespliega en
> Dockploy después de que `promote.yml` mueva `:prod`.

---

## 2. Requisitos previos

- **`gh` autenticado** para lanzar los workflows manuales (o usar la pestaña *Actions*).
- **Login en GHCR** en el host que tire de las imágenes (repo privado → paquetes privados):

  ```bash
  echo "$GHCR_TOKEN" | docker login ghcr.io -u xozan845-ctrl --password-stdin
  # GHCR_TOKEN = PAT con permiso read:packages
  ```

- **Procedencia** (`R-CD-2`): el commit del tag debe estar en `main` y tener un run de
  `ci.yml` en `success` **en ese mismo SHA**.

---

## 3. Paso 1 — Release (construir una vez)

```bash
# El tag se crea sobre un commit ya presente en main.
git switch main && git pull --rebase
git tag v1.0.0
git push origin v1.0.0
```

**Simulacro** (construye y no publica, `R-CD-8` — por defecto):

```bash
gh workflow run release.yml -f source_tag=v1.0.0            # dry_run=true por defecto
gh workflow run release.yml -f source_tag=v1.0.0 -f dry_run=false   # publica
```

`release.yml`: `gate` valida tag semver + procedencia; luego el job **E2E**
levanta el stack limpio, ejecuta `npm run demo` y verifica R-E-8 antes de
construir una sola imagen. Si E2E falla, `images` no arranca. Después se publica
**una imagen por servicio** con etiquetas `vX.Y.Z`, `X.Y.Z`, `X.Y`, `X`, `latest`
(solo no-prerelease), `sha-<corto>`, labels OCI y **digest** en el resumen del
run (`R-CD-4`).

---

## 4. Paso 2 — Promote (mover sin reconstruir, por digest)

```bash
# A stage (con gate del Environment "stage" si está configurado)
gh workflow run promote.yml -f environment=stage -f source=v1.0.0 -f dry_run=true
gh workflow run promote.yml -f environment=stage -f source=v1.0.0

# A prod, solo tras validar stage
gh workflow run promote.yml -f environment=prod -f source=v1.0.0
```

`promote.yml` resuelve el digest del índice publicado por `release.yml`
(`docker buildx imagetools inspect`) y lo **copia** con `buildx imagetools create`
a `:stage`/`:prod`, verificando que el digest destino es **idéntico** al de
origen (si no, el run falla). Promover **no** reconstruye ni reempaqueta el
artefacto, y **no** despliega.

---

## 5. Paso 3 — Deploy (stage y producción)

### 5.1 Stage — stack efímero del runner

```bash
gh workflow run deploy.yml --ref staging -f environment=stage
```

`deploy.yml` arranca el compose de stage con las imágenes `:stage` ya
promovidas, espera el smoke `GET /health` del gateway y ejecuta el flujo E2E
(`R-CD-12`). Al terminar, hace teardown del stack.

> En el host de staging gestionado por Dockploy, `stage-images.yml` publica las
> imágenes `:stage` de forma asíncrona al empujar `staging`. Si el auto-deploy
> de Dockploy se ejecutó antes de que terminara `stage-images.yml`, las
> imágenes desplegadas siguen siendo las anteriores: comprueba `GET /version`
> (`stage-<sha>`) y, si no coincide con `staging`, pulsa **Redeploy** en
> Dockploy o vuelve a disparar el despliegue cuando el workflow haya terminado.

**En un host de stage** (equivalente manual):

```bash
docker compose -f docker-compose.stage.yml up -d
curl -fsS http://localhost:8080/health
(cd . && npm run demo)   # flujo real contra el entorno
```

### 5.2 Producción — Dockploy

`promote.yml` **solo mueve la etiqueta `:prod`**; no toca el host. El deploy
real de producción se hace en Dockploy:

1. Promover el tag publicado:

   ```bash
   gh workflow run promote.yml -f environment=prod -f source=vX.Y.Z -f dry_run=false
   ```

2. En Dockploy: proyecto `core-engine` → environment `produccion` →
   **Redeploy**. El compose consume las imágenes `:prod` recién promovidas.

3. Verificar (R-CD-12):

   ```bash
   curl -fsS https://api.kbcoleccion.com/health          # uptime reiniciado
   curl -fsS -H "x-internal-key: $INTERNAL_API_KEY" \
     https://api.kbcoleccion.com/ready                  # 200, todos los servicios ok
   npm run prod:drift                                   # /version == último tag
   npm run smoke:remote                                 # requiere SMOKE_ADMIN_*
   ```

> `deploy.yml env=prod` levanta un stack **local/efímero** en el runner para
> validar el compose; su smoke apunta a `localhost` y **no** representa
> producción. No lo uses como deploy de producción.

> `GET /version` es público y solo devuelve el tag inyectado en el build
> (`APP_VERSION`). Es la señal que usa `prod-drift.yml` para detectar que
> `:prod` se promovió pero el host no se redesplegó.

---

## 6. Rollback

```bash
# A) Re-promover la versión anterior al mismo entorno (por digest)
gh workflow run promote.yml -f environment=prod -f source=v0.9.0

# B) En Dockploy, redesplegar la versión/imagen anterior del environment (R-CD-13)
```

> **Nunca** se revierte el historial de migraciones (`R-CD-5`): deshacer SQL ya
> aplicado en producción significa perder datos.

---

## 7. Diagnóstico rápido

| Síntoma | Causa probable | Dónde mirar |
|---|---|---|
| `release.yml` falla en `gate` | tag inválido, commit fuera de `main`, o sin `ci.yml` verde en el SHA | job `gate` |
| `promote.yml` no publica | `dry_run: true` (por defecto), falta `packages: write`, o el Environment exige revisores | job `promote` |
| `deploy.yml` agota el *health* | compose sin `.env` (variables del environment sin definir), GHCR sin credencial, o la etiqueta `:<env>` no existe aún | logs + `docker compose ps` |
| Producción sigue en una versión anterior | `promote.yml` movió `:prod` pero no se pulsó **Redeploy** en Dockploy, o el auto-deploy quedó atrás | `npm run prod:drift`, Dockploy → `produccion` |
| El gateway arranca pero `/health` no | algún servicio no llegó a `ready` (dependencia caída) | `docker compose logs <servicio>` |

---

## 8. Referencias

- Workflows: [`.github/workflows/release.yml`](../.github/workflows/release.yml),
  [`promote.yml`](../.github/workflows/promote.yml), [`deploy.yml`](../.github/workflows/deploy.yml),
  [`prod-drift.yml`](../.github/workflows/prod-drift.yml), [`ci.yml`](../.github/workflows/ci.yml).
- Guía de automatización: [`.github/README.md`](../.github/README.md).
- Reglas: [`R-CD-1..8`](./rules/cd/01-despliegue.md), [`R-CD-9..13`](./rules/cd/02-entornos.md),
  modelo de ramas en [`R-GE-*`](./rules/git/00-entornos.md).
- Decisiones: [`docs/decisiones.md`](./decisiones.md) (ADR-12, ADR-13).
