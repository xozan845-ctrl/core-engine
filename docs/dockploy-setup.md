# D3 — Guion operativo: configurar Dockploy (VPS) — un proyecto, dos entornos

> Documento **operativo** (no normativo): la normativa viva está en
> [`rules/cd/`](./rules/cd/README.md) (`R-CD-9..13`) y el modelo de ramas en
> [`rules/git/00-entornos.md`](./rules/git/00-entornos.md) (`R-GE-*`). Este
> guion es la **lista de tareas** para dejar el VPS acorde a esa normativa.
> Etapa **D3** del modelo. **Revisión de coste (ADR-13):** un solo proyecto con
> dos environments, desarrollo local — no una app por entorno.

> [!IMPORTANT]
> **Actualización 2026-10-14 — entrega por imágenes (GHCR).** El despliegue ya no
> construye desde el `Dockerfile` raíz en cada push: `stage-images.yml` construye
> las imágenes `:stage` desde la rama `staging`; `release.yml` construye una
> imagen por servicio al empujar un tag `vX.Y.Z` desde `main` y `promote.yml`
> mueve la de producción `:prod` **por digest** (`R-CD-3`). El entorno arranca
> con **`docker-compose.stage.yml`** (stage) / **`docker-compose.yml`**
> (producción), que consumen esas imágenes. Pasos nuevos: `docker login ghcr.io` en el host (o
> una credencial de registry en Dockploy) y las variables del entorno en la
> pestaña *Environment* (plantillas `.env.stage.example` /
> `.env.production.example`): Dockploy las escribe a `.env`, el archivo que el
> compose consume por defecto (R-CD-7). Runbook:
> [`runbook-entrega.md`](./runbook-entrega.md).

## 0. Objetivo (modelo A: 2 entornos + local)

| Etapa | Rama | Dónde corre | Deploy | Riesgo |
|---|---|---|---|---|
| Desarrollo | `develop` (integración) | **local** (`docker compose -f docker-compose.dev.yml up` + `npm run demo`) | no se despliega | nulo |
| Stage | `staging` | Dockploy `staging` | auto en push a `staging` | bajo (datos de prueba) |
| Producción | `main` | Dockploy `produccion` | auto en push a `main` | **alto: clientes** |

**Regla de oro:** producción se despliega solo desde `main`, y a `main` solo se
llega por la **promoción** `staging → main` (`R-GE-2/R-GE-4`, `R-CD-10`). El
auto-build actual de Dockploy en cada push a `main` **se mantiene**: el modelo de
ramas es la barrera.

## 1. Requisitos antes de empezar

- Acceso de administrador al VPS (donde corre Dockploy) y a la UI de Dockploy.
- Token/credencial de GitHub que Dockploy usará para clonar **este repo privado**
  (reutilice el que hoy ya usa para el deploy, si existe; no cree uno por entorno).
- **Credencial de registry para GHCR** (PAT con `read:packages`), o `docker login
  ghcr.io` en el VPS: las imágenes de la API son **privadas** y el entorno las
  consume promovidas (ver nota de arriba). Sin esto, el `pull` falla.
- Verificar que el repo tiene los composes por entorno (`docker-compose.yml` de
  producción, `docker-compose.stage.yml`) que consumen las imágenes de GHCR.
- Tener a mano `.env.stage.example` / `.env.production.example` → variables por
  entorno (`DATABASE_URL_ANALYTICS`…`DATABASE_URL_STORES` —una URL con rol
  PostgreSQL propio por microservicio—, `RABBITMQ_URL`, `JWT_SECRET`,
  `INTERNAL_API_KEY` para diagnóstico del gateway, las 14
  `INTERNAL_API_KEY_<DESTINO>`, `ADMIN_EMAIL/ADMIN_PASSWORD`, `COMMISSION_RATE`,
  `OUTBOX_TABLA`, `*_SERVICE_URL`, `CORS_ORIGINS`, `LOG_LEVEL` y las 14 claves
  `IDENTITY_SIGNING_KEY_*`). En Dockploy van a la pestaña *Environment* del
  environment; el compose las lee del `.env` que Dockploy escribe.

## 2. Un solo proyecto con dos environments (Dockploy multi-tenancy)

**NO cree tres aplicaciones.** Estructura objetivo (patrón de la doc oficial de
Dockploy, *Core Concepts / Multi-Tenancy*):

```
Proyecto: core-engine
  ├── environment: production        ← services desde rama main
  │     ├── api-gateway (…-production) · services… · postgres-db (db-production)
  └── environment: staging           ← services desde rama staging
        ├── api-gateway (…-staging) · services… · postgres-db (db-staging)
```

Pasos:

1. **Proyecto `core-engine`** (si hoy tiene apps sueltas, móntelas dentro de
   este proyecto o créelo nuevo y migre).
2. **Environments `produccion` y `staging`** en el proyecto. Variables del
   environment: lo que cambia por entorno (credenciales de la BD/vhost, URLs,
   `JWT_SECRET`); lo común va a nivel de proyecto.
3. **Servicios por environment** — para `produccion` desde `main` y para
   `staging` desde `staging` (mismo repositorio, rama distinta). Auto-deploy
   ("redeploy on new commit") en cada environment apuntado **solo** a su rama;
   el de producción **nunca** escucha otra rama.
4. **Imágenes (GHCR)**: cada environment consume la imagen **promovida**
   (`:staging`/`:prod`) desde `docker-compose.yml` (prod)/`docker-compose.stage.yml`,
   sin construir en el host (`R-CD-3`); sin `ARG`/`ENV` de secretos en la imagen
   (se inyectan en las variables del service/environment — `R-CD-7`).
5. **Variables de entorno (allowlist por servicio)**: cada environment recibe
   las suyas en la pestaña *Environment* (Dockploy las escribe al `.env` que
   interpola el compose). La plantilla de producción es
   **`.env.production.example`** (secretos reales y únicos); dev usa
   `.env.example`. **Ya no se usa `env_file` global**: cada servicio declara
   únicamente las variables que consume (`scripts/config/env-allowlist.mjs`) y
   `npm run env:check` falla si un servicio recibe una variable no declarada.
   El owner de la BD (`POSTGRES_PASSWORD`, `POSTGRES_URL`) queda solo en
   `postgres`, `db-migrate` y `db-backup`; `JWT_SECRET` solo en `gateway` e
   `identity-service`; `MFA_ENCRYPTION_KEY`/`EXPORT_SIGNING_KEY`/credenciales
   SMTP solo en `identity-service`; `PAGO_WEBHOOK_SECRET` solo en
   `orders-service`; `MINIO_ROOT_*` solo en `minio`/`storage-service`.
   **Las 14 claves `IDENTITY_SIGNING_KEY_*` son obligatorias** (una por
   servicio destino, única por entorno; no reutilizar la de dev): el gateway
   firma con ellas las cabeceras `x-user-*` y cada microservicio verifica solo
   la suya. En producción el arranque falla si falta su clave.
   **Las 14 `INTERNAL_API_KEY_<DESTINO>` son obligatorias y por destino
   (ADR-0063):** cada microservicio recibe su propia clave entrante y solo las
   de los destinos que llama (allowlist en `scripts/config/env-allowlist.mjs`);
   no se comparte una clave global. `INTERNAL_API_KEY` queda reservada al
   gateway para `/ready`, `/docs*` y `/metrics`. En producción el arranque falla
   si falta alguna clave requerida para el servicio.
   **Un rol PostgreSQL por microservicio (ADR-0062):** cada servicio recibe
   solo su `DATABASE_URL`, interpolada desde su `DATABASE_URL_<DESTINO>`; los
   roles `core_engine_*` tienen DML solo en su esquema y lecturas cruzadas
   mínimas. `db-migrate` recibe las 14 URLs únicamente para crear/actualizar el
   `LOGIN` y la contraseña de cada rol antes de arrancar los servicios. El rol
   legado `core_engine_app` no se entrega a ningún servicio y queda `NOLOGIN`
   en stage/producción (`CORE_ENGINE_APP_PASSWORD` vacío; solo dev/CI lo usan
   para las pruebas RLS A/B).
   `GRAFANA_ADMIN_PASSWORD` solo hace falta si se activa la capa de
   observabilidad.
6. **Puertos/red**: el gateway se publica **solo en loopback**
   (`127.0.0.1:8080:8080`) sobre la red `edge`; el proxy de borde
   (Traefik/Dockploy) enruta el 443 hacia él. MinIO también se publica solo en
   loopback (`127.0.0.1:9000`) para el proxy. La red `core-engine` es
   **interna** (APIs y datos no salen a Internet); los servicios que llaman a
   terceros (identity, notifications, orders, commissions, finance) se conectan
   además a `egress`. Nunca publicar `8080:8080` en todas las interfaces:
   saltaría TLS y el propio proxy. Red aislada por environment (lo gestiona
   Dockploy).
7. **Healthcheck/Readiness**: `GET /health` (liveness del gateway; lo usa el
   healthcheck de Dockploy, siempre abierto), `GET /version` (público; solo el
   tag de release, usado por `prod:drift`) y `GET /ready` (readiness agregada:
   consulta en paralelo el `GET /ready` de los 14 servicios downstream —15
   servicios desplegables incluyendo el gateway— y responde **503** si alguno
   no está `ok`; lo usa el smoke, R-CD-12). `/ready` exige `x-internal-key`
   salvo `READY_PUBLIC=true` (solo desarrollo) y está limitado a 10 req/min
   por IP con caché de 5 s.
8. **Redeploy de producción**: `promote.yml` solo mueve la etiqueta `:prod`.
   El host se redespliega **manualmente en Dockploy** después de la promoción;
   el auto-deploy de `main` puede ejecutarse antes de que `:prod` cambie. Tras
   el redeploy, verificar `/health`, `/ready` con `x-internal-key` y
   `npm run prod:drift`.

> Dockploy corre el compose del entorno: **`docker-compose.yml`** (producción) o
> **`docker-compose.stage.yml`** (imágenes de GHCR + Postgres + RabbitMQ). La
> observabilidad vive en **`docker-compose.observability.yml`** y es **opcional**:
> solo se añade con `-f docker-compose.observability.yml` (y entonces sí exige
> `GRAFANA_ADMIN_PASSWORD`).

## 3. Infraestructura compartida (nunca un recurso físico por entorno)

| Recurso | Diseño | Entornos |
|---|---|---|
| Postgres | **1 instancia**, una **base de datos** por entorno | `core_engine_staging` · `core_engine_produccion` |
| RabbitMQ | **1 broker**, un **vhost** por entorno | `/staging` · `/produccion` o por base |
| MinIO (ADR-24) | Bucket **por tenant** (`t-<tenantId>`) dentro del MinIO del entorno; el `9000` queda **solo en loopback** (lo alcanza Traefik) y el acceso público va por su dominio HTTPS (`MINIO_PUBLIC_ENDPOINT`) | `staging` · `produccion` |
| Prometheus/Grafana | **capa opcional** (`docker-compose.observability.yml`); si se activa, exige `GRAFANA_ADMIN_PASSWORD` | `produccion` (+ opcional staging) |

El esquema se aplica **solo desde el DDL versionado**
(`infra/db/init/01_esquemas.sql` + `infra/db/supabase/99_rls.sql` en Supabase) — `R-DB-6/R-CD-5`.
Migraciones solo hacia adelante.
> **Entornos ya desplegados**: un DDL nuevo (p. ej. `09_storage.sql`, ADR-24) **no**
> se aplica solo (el init corre únicamente en un volumen Postgres nuevo). Aplícalo
> a mano antes de desplegar el servicio que lo usa:
> `docker compose exec -T postgres psql -U $POSTGRES_USER -d $POSTGRES_DB < infra/db/init/09_storage.sql`.
>
> Para `commissions-service` en stage, la migración necesaria es
> `01e_adr25_empresas.sql` (ADR-25/ADR-37). Aplícala si la BD de stage es anterior
> a ADR-25 y verifica que el esquema quedó completo:
>
> ```bash
> docker compose -f docker-compose.stage.yml exec -T postgres \
>   psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" < infra/db/init/01e_adr25_empresas.sql
> docker compose -f docker-compose.stage.yml exec -T postgres \
>   psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" -c "
>     SELECT column_name FROM information_schema.columns
>     WHERE table_schema = 'commissions' AND table_name = 'comisiones'
>       AND column_name IN ('linea_clave','empresa_id','tienda_id',
>                           'monto_empresario_cents','participacion_porcentaje')
>     ORDER BY column_name;"
> ```
>
> La consulta debe devolver **5 filas**. Si falta alguna, no despliegues
> `commissions-service`: `/empresarios/me/ventas` fallaría al consultar la tabla.

## 4. Verificaciones por entorno (lista de comprobación)

| # | Comprobación | staging | produccion |
|---|---|---|---|
| 1 | Environment apunta a su rama (`staging` / `main`) | ☐ | ☐ |
| 2 | Auto-deploy solo por push de esa rama | ☐ | ☐ |
| 3 | `GET /ready` con `x-internal-key: $INTERNAL_API_KEY` → 200 (todos los servicios `ok`) | ☐ | ☐ |
| 4 | Un flujo de lectura real devuelve datos (smoke, `R-CD-12`) | ☐ | ☐ |
| 5 | BD/vhost del entorno aislados (nada compartido) | ☐ | ☐ |
| 6 | Secretos solo en variables de service/environment (`R-CD-7`) | ☐ | ☐ |
| 7 | Rollback posible (redeploy de la versión/commit anterior) | ☐ | ☐ |
| 8 | TLS en **todos** los dominios (API y MinIO) | ☐ | ☐ |
| 9 | `/docs`, `/docs-json` y `/metrics` ocultos (`DIAGNOSTICOS_PUBLICOS=false`) | ☐ | ☐ |
| 10 | MinIO sin puerto público (`9000` solo detrás de Traefik con TLS) | ☐ | ☐ |
| 11 | Acceso externo a `staging` (Cloudflare Access/VPN/allowlist) verificado; el gateway no implementa Basic (ADR-0005) | ☐ | n/a |
| 12 | `CORS_ORIGINS` con los orígenes reales del frontend | ☐ | ☐ |
| 13 | `TRUST_PROXY=1` y rate limit por IP real (probar dos IPs o revisar `x-ratelimit-remaining`) | ☐ | ☐ |
| 14 | `8080` solo en loopback y cerrado en el firewall del VPS | ☐ | ☐ |
| 15 | Frontend público llama directo a `/api/v2` con JWT y su origen está en `CORS_ORIGINS` (ADR-0005) | ☐ | ☐ |

> El smoke remoto del workflow corre contra `localhost` dentro del runner. Si se
> ejecuta desde fuera del perímetro de `staging`, debe hacerse por VPN o con un
> service token del borde externo. El gateway no tiene credencial Basic.
>
> Para cubrir `commissions-service` (ADR-37), añade además los secretos
> `SMOKE_EMPRESARIO_EMAIL`/`SMOKE_EMPRESARIO_PASSWORD` con un usuario de rol
> `empresario` y empresa activa. Sin ellos el smoke omite la comprobación de
> `/api/v2/empresarios/me/ventas`; con ellos falla si el servicio no responde.
>
> Desarrollo local: `docker compose -f docker-compose.dev.yml up -d --build` + `npm run demo` es la
> verificación equivalente antes de cualquier PR (R-GC-5).

## 5. Checklist de seguridad y nombres (al desplegar producción)

- **`CORS_ORIGINS`** con los dominios reales del frontend, **nunca `*`** en producción (R-DS).
- **Rotar `ADMIN_PASSWORD`** tras el primer arranque (identity-service crea el admin en el primer inicio).
- **Secretos únicos por entorno**: `POSTGRES_PASSWORD`, `DATABASE_URL_*` (una contraseña única por rol de servicio), `JWT_SECRET`, `INTERNAL_API_KEY` (diagnóstico del gateway), `INTERNAL_API_KEY_<DESTINO>` (una por destino), `IDENTITY_SIGNING_KEY_*` (una por servicio destino) y `RABBITMQ_PASSWORD` distintos en `staging` y `produccion`; **jamás** los valores de `.env.example` (dev). Plantilla: `.env.production.example`. Usa contraseñas URL-safe (por ejemplo `openssl rand -hex 24`) o codifica los caracteres especiales en la URL.
- **Sin secretos cruzados**: `npm run env:check` valida la allowlist por servicio y prohíbe que el gateway o un microservicio reciba credenciales de owner/BD de otros, claves internas de destinos que no usa, `MINIO_ROOT_*` fuera de storage/minio o claves de pasarela fuera de su consumidor. `docker inspect` de un microservicio solo debe mostrar su propia `DATABASE_URL` (no `POSTGRES_PASSWORD`, `POSTGRES_URL`, otras `DATABASE_URL_*`, `INTERNAL_API_KEY` del gateway, otras `INTERNAL_API_KEY_<DESTINO>`, `JWT_SECRET` salvo gateway/identity, ni `MFA_ENCRYPTION_KEY` salvo identity). `npm run test:roles` verifica además en CI los privilegios mínimos de cada rol.
- **Credencial de RabbitMQ**: ya **no** está en el repo; se inyecta por entorno desde `RABBITMQ_USER`/`RABBITMQ_PASSWORD` (ADR-21). Debe ser **única por entorno**. En un volumen ya inicializado, cambiar la variable **no** re-crea el usuario: rota la credencial por la gestión de RabbitMQ o recrea el volumen.
- **Nombre del proyecto/app**: debe ser `core-engine` con environments `staging`/`produccion` (R-CD-9). Si la app arrastra el nombre de otro proyecto (p. ej. `kb-coleccion-...`), renómbrala o recrea el proyecto para no mezclar entornos ajenos.
- **Coexistencia de entornos**: `docker-compose.yml` **no** fija `container_name`, así que `staging` y `produccion` pueden correr a la vez en el mismo VPS sin colisionar.
- **Puertos**: en producción/staging **solo se publica el `gateway` (8080)**; Postgres y RabbitMQ son **internos**. **No** uses `docker-compose.dev.yml` en producción (ese entorno abre `5432`/`5672`/`15672` y construye local).
- **Servicios por entorno**: `commissions-service` **sí se despliega en stage** (`docker-compose.stage.yml`, ADR-37) y **no en producción**; `market-intelligence-service` no se despliega en stage ni producción y vive solo en `docker-compose.dev.yml`. El `up --remove-orphans` de producción **elimina** `commissions`/`market-intelligence` si venían de un despliegue anterior **en ese mismo proyecto**; no toca el environment de stage (red y proyecto separados).

## 6. Rollback en producción (si algo sale mal)

1. En Dockploy, **redeploy de la versión anterior** de la environment
   `produccion` (commit/digest previo) — `R-CD-13`.
2. **Nunca** revertir migraciones ya aplicadas (`R-CD-5`).
3. Registrar el incidente y corregir por **hotfix** (`hotfix/*` → PR a `main`,
   `R-GE-6`) con **backport** a `staging` y `develop` (`R-GE-5`).

## 7. Configuración "bloqueada" (no tocar)

- La entrega de producción son las **imágenes promovidas** (`:prod`) que consume
  `docker-compose.yml` (R-CD-3/R-CD-10). El gate de producción se mantiene:
  a `main` solo se llega por `staging → main`, y solo se promueve un tag cuyo
  commit tiene `ci.yml` verde (R-CD-2).
- No creará un environment "desarrollo" siempre-encendido (el desarrollo es
  local, R-CD-9) ni disparadores sueltos de despliegue (webhooks fuera del
  auto-deploy por rama) — `R-CD-6/R-CD-10`.

## 8. Cierre de D3

Con los dos environments operativos y la tabla §4 completa:

1. Hacer un deploy real a `staging` (un push a `staging` o la próxima
   promoción) y registrar su smoke.
2. En la siguiente promoción `staging → main`, verificar el run de `main` verde
   y el smoke de producción (R-PR-8, R-CD-12) antes de cerrar.
3. Actualizar la tabla de comprobación §4 en este doc si algo difiere de la
   práctica real.

## 9. Errores frecuentes en el deploy (Dockploy)

- **`required variable POSTGRES_PASSWORD is missing a value`** — falla en la
  *interpolación* del compose, antes de construir. El environment no tiene
  `POSTGRES_PASSWORD`. Dockploy escribe la pestaña *Environment* al `.env` que
  consume el compose: añade ahí las variables de `.env.production.example`
  (mínimo `POSTGRES_PASSWORD`; y para que arranquen los servicios:
  `DATABASE_URL_ANALYTICS`…`DATABASE_URL_STORES`, `RABBITMQ_URL`, `JWT_SECRET`,
  `INTERNAL_API_KEY`, `INTERNAL_API_KEY_ANALYTICS`…`INTERNAL_API_KEY_STORES`,
  `ADMIN_EMAIL`, `ADMIN_PASSWORD`, `CORS_ORIGINS`). Valor fuerte y **único por
  entorno** (R-CD-7). No hay default a propósito: mejor fallar al inicio que
  arrancar con una contraseña débil. Si falta una `DATABASE_URL_<DESTINO>` o
  una `INTERNAL_API_KEY_<DESTINO>`, el compose también falla al interpolar con
  un mensaje explícito.
- **`env file ./.env.stage not found`** — el compose exigía un archivo que
  Dockploy **no** escribe: su pestaña *Environment* va a `.env`, y además
  Dockploy **re-clona** el repo en cada deploy, así que un archivo creado a mano
  en el VPS se pierde. Los composes de stage/producción leen `ENV_FILE`, con
  `.env` por defecto (R-CD-7): en el VPS no dependas de `.env.stage`/`.env.production`.
- **El proyecto/app no se llama `core-engine`** (p. ej.
  `kb-coleccion-backend-corporativo-pegot2`): renómbralo/recrea el proyecto
  (R-CD-9). Compose nombra los contenedores como `<proyecto>-<servicio>-1`, así
  que un nombre ajeno no rompe el arranque, pero mezcla dominios/entornos.
- **`unauthorized`/`denied` al hacer pull de `ghcr.io/...`**: el host o Dockploy no
  está autenticado contra GHCR. Configura una credencial de registry
  (`read:packages`) y `docker login ghcr.io`; además, la etiqueta `:staging`/`:prod`
  debe existir (alguien debe haber corrido `promote.yml` con un `source` publicado).
- **`market-intelligence-service` sigue corriendo** tras un deploy de stage o
  producción: no está en esos composes y el `up --remove-orphans` lo elimina. Si
  persistiera, `docker rm -f <proyecto>-market-intelligence-service-1` (ADR-17).
- **`commissions-service` no arranca en stage**: comprueba que la imagen
  `ghcr.io/<owner>/core-engine-commissions-service:stage` exista (la construye
  `stage-images.yml` en cada push a `staging`) y que `01e_adr25_empresas.sql`
  esté aplicada en la BD de stage
  (ver §3). En producción es esperado que no exista: `commissions` sigue fuera
  de `docker-compose.yml` (ADR-17/ADR-37).