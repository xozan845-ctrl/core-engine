# Decisiones de Arquitectura (ADR) — Core Engine Core Engine

Este archivo registra decisiones técnicas deliberadas que se apartan del texto literal del documento de referencia (Core Engine_Informe.pdf) o que requieren justificación para auditoría. Cada decisión se enmarca como **ADR-XX** con estado, contexto y consecuencias.

> **Nuevo registro de arquitectura:** las decisiones de la plataforma
> multi-vertical se mantienen en [`docs/adr/`](./adr/README.md). La primera
> decisión es [ADR-0001: Plataforma multi-vertical por capacidades](./adr/0001-plataforma-multi-vertical.md)
> (también identificada como ADR-44 en el histórico de este archivo).

---

## ADR-44: Plataforma multi-vertical por capacidades

- **Fecha**: 2026-11-06
- **Estado**: Aceptado
- **Decisión**: Adoptar servicios por capacidad, crear `scheduling-service`,
  mantener farmacia/retail, belleza y flota como pilotos iniciales, y dejar
  historia clínica y recetas fuera de la primera fase.
- **Registro canónico**: [`docs/adr/0001-plataforma-multi-vertical.md`](./adr/0001-plataforma-multi-vertical.md)
- **Nota (ADR-0059)**: el alcance activo de verticales se reduce a `retail` y
  `flota`; se retiran los pilotos farmacia, belleza y dental y la creación
  dinámica de verticales. Ver
  [`docs/adr/0059-alcance-verticales-retail-flota.md`](./adr/0059-alcance-verticales-retail-flota.md).
- **Nota (ADR-0060)**: se retira `scheduling-service` y el tipo de orden
  `reserva` del catálogo activo, conservando datos históricos y el fulfillment
  `onsite` sin agenda. Ver
  [`docs/adr/0060-retiro-scheduling-service-y-reserva.md`](./adr/0060-retiro-scheduling-service-y-reserva.md).
- **Nota (ADR-0061)**: con datos de prueba y sin proyecto en producción, se
  ejecuta la limpieza dura del catálogo retirado, el esquema `scheduling` y la
  fila `reserva`. Ver
  [`docs/adr/0061-limpieza-dura-catalogo-y-scheduling.md`](./adr/0061-limpieza-dura-catalogo-y-scheduling.md).

---
---

## ADR-01: Montos en centavos (`*_cents`) — desviación de nombres de contrato

- **Fecha**: 2026-08-09
- **Estado**: Aceptado
- **Contexto**: El documento (Tabla 22, 5.7) especifica campos como `total`, `monto` en los payloads de eventos y respuestas. La implementación usa `total_cents`, `monto_cents`, `precio_base_cents`, etc.
- **Decisión**: Mantener la convención `*_cents` (enteros) en todo el backend.
- **Justificación**:
  - Control OWASP A02: evitar aritmética de punto flotante en montos monetarios.
  - `Money` class encapsula la serialización `"1150.00"` (dos decimales) en `string()`.
  - Cambiar a nombres sin `_cents` rompería la seguridad de tipos y requeriría conversiones en cada límite de servicio.
- **Mitigación**: La API expone montos formateados en respuestas HTTP; los contratos de eventos internos usan centavos. En la documentación OpenAPI/Swagger los campos aparecen con `format: "currency"` y ejemplos en C$ con dos decimales.

---

## ADR-02: Límite de margen RN-01 (0–90 %)

- **Fecha**: 2026-08-09
- **Estado**: Corregido (era 0–100 %)
- **Contexto**: `Money.aplicarMargen` aceptaba 100 % en `shared/src/money.ts:58`, pero RN-01 y `MARGEN_MAXIMO = 90` en `constants.ts` exigen 90 %.
- **Acción**: Cambiado el límite a 90 y mensaje de error acorde. Test unitario actualizado.
- **Impacto**: Ninguno en producción (los servicios validaban contra `MARGEN_MAXIMO`); el helper compartido ahora es consistente.
- **Nota (ADR-0058)**: el límite de margen se conserva para la compatibilidad
  histórica; las ofertas nuevas usan precio de reventa explícito y un mínimo
  del 115 % del precio base.

---

## ADR-03: Rol "logística" — no existe en el MVP

- **Fecha**: 2026-08-09
- **Estado**: Documentado
- **Contexto**: El documento (Tabla 21, 4.3) menciona rol "logística" para avanzar estado de orden (`PATCH /api/v1/orders/:id/estado`). En la implementación los roles son `admin`, `vendedor`, `comprador` (Tabla 15 RLS).
- **Decisión**: Las rutas de logística exigen `admin`. El servicio `logistics-service` existe y consume eventos (`payment.procesado`, `order.status.updated`), pero no hay un rol JWT separado.
- **Justificación**: Simplifica RBAC y RLS en el MVP; el admin cubre la operación de bodega. Si se requiere separación, se añade el rol en `ROLES` y migraciones RLS sin romper APIs.

---

## ADR-04: Frontend Angular + Capacitor — pendiente

- **Fecha**: 2026-08-09
- **Estado**: Pendiente (entregable separado)
- **Contexto**: El documento (AD-07, Cap. 3.3, Tabla 30) exige SPA Angular servida en web y envuelta con Capacitor para Android/iOS.
- **Decisión**: No incluido en este repositorio (backend only). El frontend se desarrollará en repositorio aparte o carpeta `frontend/` futura.
- **Impacto**: RN-05 (carrito 30 min) se implementa en backend (orders-service) para permitir API-first; el frontend consumirá `/api/v1/carrito`.

---

## ADR-05: Rate limiting real en Gateway (429 estructurado)

- **Fecha**: 2026-08-09
- **Estado**: Implementado
- **Contexto**: El documento (5.4, 5.7) exige limitación de tasa en el gateway y error 429 con formato `{codigo, mensaje, detalles}`. `ThrottlerGuard` de Nest estaba declarado pero inerte (gateway sin controllers).
- **Decisión**: `RateLimitMiddleware` en memoria (ventana fija por IP): global 300 req/min, login 10 req/min. Respuesta 429 con `codigo: 'DEMASIADAS_PETICIONES'`, cabeceras `x-ratelimit-*` y `Retry-After`. `ThrottlerModule` removido.
- **Consecuencia**: El 429 ahora es real y estructurado.

---

## ADR-06: Normalización total de errores HTTP (doc 5.7)

- **Fecha**: 2026-08-09
- **Estado**: Implementado
- **Contexto**: `DomainErrorFilter` dejaba pasar `HttpException` de Nest tal cual (sin `{codigo, mensaje, detalles}`).
- **Decisión**: Todo error (DomainError, HttpException, 500) sale normalizado. Mapeo status→codigo: 400 `SOLICITUD_INVALIDA`, 401 `NO_AUTORIZADO`, 403 `ACCESO_DENEGADO`, 404 `NO_ENCONTRADO`, 409 `CONFLICTO`, 429 `DEMASIADAS_PETICIONES`, else `HTTP_<status>`.

---

## ADR-07: Trazabilidad y métricas en TODOS los microservicios

- **Fecha**: 2026-08-09
- **Estado**: Implementado
- **Contexto**: `TrazabilidadInterceptor` solo estaba en gateway (como `APP_INTERCEPTOR`); los microservicios no registraban `http_peticion_*` ni propagaban `request_id` a logs.
- **Decisión**:
  - `TrazabilidadInterceptor` ahora envuelve el handler en `ejecutarConContexto` → `request_id` disponible en `Logger` vía `AsyncLocalStorage`.
  - Cada `main.ts` registra `app.useGlobalInterceptors(new TrazabilidadInterceptor(metrics, NOMBRE_SERVICIOS.X))`.
  - Gateway: `PasarelaMiddleware` genera `x-request-id` y registra métricas en `finish`.

---

## ADR-08: Reintento DLQ vivo con backoff exponencial (AD-04 / TC-06)

- **Fecha**: 2026-08-09
- **Estado**: Implementado
- **Contexto**: `RabbitService.reintentarDesdeDlq` existía pero nunca se invocaba (código muerto). El documento exige backoff y reinyección automática.
- **Decisión**:
  - `RabbitService` rastrea colas declaradas y expone `activarReintento(intervaloMs=10s)` con poller `setInterval`.
  - Al dead-letter se guarda `x-routing-key-original` para reinyectar al exchange de eventos con la routing key correcta.
  - Todos los consumidores (catalog, orders, logistics, commissions, finance, stores) llaman `rabbit.activarReintento()` en `onModuleInit`.

---

## ADR-09: RN-02 — Oferta "agotada" al llegar stock 0 (consumidor real)

- **Fecha**: 2026-08-09
- **Estado**: Implementado
- **Contexto**: `OfertasService.sincronizarStockDeOferta` existía pero no se invocaba (código muerto). No había consumidor de `stock.updated`.
- **Decisión**:
  - `inventory-service` publica `stock.updated` con `{items: [{sku, stock_restante}]}` al reservar, reintegrar, mover stock o ajustar una ubicación.
  - `stores-service` nuevo `StockConsumer` consume `stock.updated` y llama `sincronizarStockDeOferta(sku, stock_restante)` con idempotencia (`stores.eventos_procesados`).
  - Cola `stores.stock` añadida en `rabbit.constants.ts`.

---

## ADR-10: RN-05 — Carrito con expiración 30 min (backend)

- **Fecha**: 2026-08-09
- **Estado**: Implementado
- **Contexto**: El documento trata el carrito como concepto de frontend (SPA) sin endpoints ni tabla. La auditoría exigía entidad + endpoints + expiración.
- **Decisión**: `orders.carritos` (PK `comprador_id`, `items_json`, `total_cents`, `actualizado_en`) con purga perezosa `actualizado_en > NOW() - 30 min`. Endpoints `/api/v1/carrito` (GET, POST items, PATCH item, DELETE item, DELETE all) bajo rol `comprador`. Checkout opcional con `usar_carrito: true` vacía el carrito en la misma transacción que crea la orden.
- **RLS**: Comprador solo su carrito; admin acceso total.

---

## ADR-11: Migraciones SQL y RLS fuera de Docker (doc AD-08)

- **Fecha**: 2026-08-09
- **Estado**: Confirmado
- **Contexto**: `infra/db/init/01_esquemas.sql` se monta en `docker-entrypoint-initdb.d` (Docker local). `infra/db/supabase/99_rls.sql` se aplica manualmente en staging/prod (Supabase provee `auth.uid()/auth.rol()`).
- **Acción**: Añadidas tablas `orders.carritos` e `stores.eventos_procesados` en `01_esquemas.sql` + políticas RLS en `99_rls.sql`.

---

## ADR-12: Entrega continua con tres entornos (desarrollo → stage → producción)

- **Fecha**: 2026-10-01
- **Estado**: Aceptado
- **Contexto**: el VPS (Dockploy) redispliega **producción en cada push a `main`**,
  de modo que cualquier commit que pase los tests aterriza en producción sin
  pasar por un entorno previo. `main` no tenía branch protection (HTTP 404) y
  las reglas de despliegue (`R-CD` en `docs/rules/cd/`) asumían "no hay a dónde
  desplegar" — ambas cosas falsas frente a la realidad.
- **Decisión**: modelo de **tres entornos por rama protegida** — `develop`
  (desarrollo) → `staging` (stage) → `main` (producción), con promoción en un
  solo sentido (PRs `develop → staging` y `staging → main`). A `main` solo llega
  un merge de promoción con CI verde y smoke (R-GE-2/3, R-CD-11/12); el
  auto-deploy de Dockploy en `main` se mantiene porque la promoción es la
  barrera. Cambios normativos: nueva área `docs/rules/cd/` (`R-CD-1..8`
  trasladadas de `ci/03` sin renumerar + `R-CD-9..13` nuevas de Dockploy),
  `docs/rules/git/00-entornos.md` (`R-GE-1..6`), enmienda `R-CI-1` con el
  gatillo de `staging` en `ci.yml`, y actualización de `R-PR-1`/`R-PR-8`/`R-GP-3`.
- **Consecuencias**: se crearon las ramas `develop` y `staging` con branch
  protection en las tres ramas de entorno: **PR obligatorio sin aprobación**
  (`required_approving_review_count: 0` — en repo unipersonal GitHub no cuenta la
  aprobación del propio autor y bloquearía cada merge; la revisión sigue siendo
  el cuerpo del PR con evidencia, R-PR-4), **4 checks de CI** (Security Gate,
  ESLint, Unit Tests + Coverage, Build), **historial lineal** y sin push directo
  ni force (ni admin). Los hotfixes entran por `hotfix/*` a `main` con backport
  obligatorio (R-GE-5/6); la configuración de apps por entorno en Dockploy queda
  documentada en el guion operativo `docs/dockploy-setup.md` (Etapa D3).
- **Mitigación / pendiente**: si en el futuro se desea un pipeline de despliegue
  propio, R-CD-6/11 exigen pasar por `environment` con revisores; el gate de
  producción hoy es la promoción + verificaciones (R-CD-10/11).

---

## ADR-13: Entornos Dockploy — un proyecto, dos entornos, desarrollo local

- **Fecha**: 2026-10-01
- **Estado**: Aceptado
- **Contexto**: el plan inicial del modelo CD preveía **tres aplicaciones
  Dockploy** (desarrollo/stage/producción), replicando la pila 3 veces en el VPS:
  coste fijo innecesario y ajeno al patrón habitual (el entorno de desarrollo no
  se despliega). La revisión de fuentes de CD (continuousdelivery.com →
  deployment pipeline y "deploy the same way to every environment";
  Atlassian → trunk-based/GitFlow; análisis de coste staging vs entornos
  efímeros) concluye que para 1–2 devs lo óptimo es **desarrollo local + un
  checkpoint de staging + producción**, con infraestructura compartida y
  aislamiento lógico ("nunca un recurso físico por entorno").
- **Decisión**: un **solo proyecto Dockploy `core-engine` con dos environments** —
  `staging` (rama `staging`) y `produccion` (rama `main`) — usando el
  multi-tenancy nativo de Dockploy (variables y red por environment). El
  **desarrollo corre local** (`docker compose -f docker-compose.dev.yml up` + `npm run demo`) y `develop`
  queda como rama de integración **sin despliegue**. Infraestructura compartida:
  un Postgres con una base por entorno y un RabbitMQ con un vhost por entorno;
  monitoreo solo en producción (+ opcional staging).
- **Consecuencias**: `R-CD-9` enmendada (proyecto + environments, no app por
  rama); `R-GE-1` aclarada (develop = integración/local); guion operativo
  `docs/dockploy-setup.md` reescrito al modelo de 2 environments; la puerta de
  seguridad (CI 4/4 → staging smoke → promoción a producción) no cambia.

---

## ADR-14: Historiales de entorno divergentes — no realinear; promoción por delta (R-GE-7)

- **Fecha**: 2026-10-01
- **Estado**: Aceptado
- **Contexto**: `develop`, `staging` y `main` tienen el **mismo contenido pero
  linajes distintos**: el contenido del modelo CD (D1/D4 y el modelo A) viajó al
  pipeline por caminos separados (merges desde `develop` + recreaciones de
  promoción), de modo que GitHub responde `This branch can't be rebased` en cada
  promoción entre ramas de entorno y el paso de recreación del delta fue
  necesario en todos los saltos.
- **Decisión**: **no** se realinean los historiales (desproteger `staging`/`main`
  + force-push) porque violaría `R-GP-3`/`R-GE-1` y reescribir el historial de
  una rama de entorno no aporta contenido. En su lugar, cada promoción aplica el
  paso de **R-GE-7**: rama nueva sobre la rama destino + cherry-pick del delta +
  verificación de **árbol idéntico** (`git diff --quiet <origen>` = vacío) antes
  de reabrir el PR. Una realineación futura solo se hace por enmienda explícita.
- **Consecuencias**: cada promoción cuesta ~2–3 min extra (recreación +
  verificación de árbol); el contenido entre ramas de entorno es idéntico en
  cada salto (probado con `git diff --quiet`); el procedimiento está normado en
  **R-GE-7** y queda cubierto por los checks de CI en cada PR.

---

## ADR-15: Compose base + observabilidad opcional; valores dev/prod separados

- **Fecha**: 2026-10-02
- **Estado**: Aceptado (ampliado por ADR-22)
- **Contexto**: Dockploy ejecuta `docker compose -f ./docker-compose.yml` con el
  `.env` del entorno. El compose único incluía la observabilidad (Prometheus,
  Grafana, exporters) y `grafana` exigía `GRAFANA_ADMIN_PASSWORD` con `:?`, así
  que un despliegue de la **aplicación** fallaba por credenciales de dashboards
  que no aplican a producción. Además mezclaba valores de desarrollo
  (`.env.example` con `core_engine_dev`, `guest:guest`, secretos dev) con
  producción, y los defaults del compose (`core-engine`) no coincidían con
  `.env.example` (`core_engine`).
- **Decisión**:
  1. **`docker-compose.yml` = base** (app + Postgres + RabbitMQ): solo exige
     `POSTGRES_PASSWORD` (+ variables de runtime del `.env`).
  2. **`docker-compose.observability.yml` = overlay opcional** (Prometheus,
     Grafana, exporters): se activa con `-f docker-compose.observability.yml` y
     solo entonces exige `GRAFANA_ADMIN_PASSWORD` y `RABBITMQ_PASSWORD`.
  3. **Plantillas de valores separadas**: `.env.example` (desarrollo) y
     `.env.production.example` (producción, con `<CAMBIAR>` y secretos únicos).
  4. Alinear los defaults del compose con `.env.example` (`core_engine`).
- **Consecuencias**: Dockploy despliega la app sin requerir credenciales de
  dashboards; dev y producción tienen plantillas y secretos separados; la
  observabilidad es explícita. **Deuda anotada**: la credencial de RabbitMQ sigue
  fija en `infra/rabbitmq/rabbitmq.conf` (no es paramétrica por entorno); moverla
  a variable de entorno es trabajo pendiente.

---

## ADR-16: Producción publica solo el gateway; puertos de datos/broker interna

- **Fecha**: 2026-10-05
- **Estado**: Aceptado (revisado por ADR-22)
- **Contexto**: el compose base publicaba al host `5432` (Postgres), `5672` y
  `15672` (RabbitMQ) además del `gateway` (8080). Esos puertos no los necesita
  ningún componente de producción (los servicios los alcanzan por la red interna
  `core-engine`), y exponerlos al host amplía innecesariamente la superficie de
  ataque.
- **Decisión**: el `docker-compose.yml` base (válido para stage/producción)
  **solo publica `gateway:8080`**. Los puertos de datos/broker para desarrollo
  (`5432`, `5672`, `15672`) se mueven a un overlay **`docker-compose.dev.yml`**
  que no se usa en producción. La capa de observabilidad sigue en
  `docker-compose.observability.yml` (opcional; añade `grafana:3000`).
- **Consecuencias**: producción/staging exponen un único puerto; en local se
  abre la BD/broker con `docker compose -f docker-compose.yml -f docker-compose.dev.yml up`.
  Ningún microservicio de dominio es accesible desde fuera de la red interna.

---

## ADR-17: `commissions-service` y `market-intelligence-service` fuera de producción (temporal)

- **Fecha**: 2026-10-05
- **Estado**: Aceptado (temporal) — mecanismo de overlay sustituido por ADR-22; la exclusión de stage de `commissions-service` queda sustituida por ADR-37 (producción sigue fuera)
- **Contexto**: por ahora no se quieren desplegar `commissions-service` ni
  `market-intelligence-service` en producción; el `docker-compose.yml` base los
  levantaba junto al resto.
- **Decisión**: **sacar sus definiciones del compose base** (`docker-compose.yml`)
  y llevarlas a un overlay **`docker-compose.extra.yml`** que no se usa en
  producción; se activan con `docker compose -f docker-compose.yml -f
  docker-compose.extra.yml up`. Al **no estar definidos** en el compose base, el
  `up -d --remove-orphans` de producción **elimina** sus contenedores si venían
  de un despliegue anterior (con `profiles` no se eliminaban: seguían definidos,
  solo deshabilitados, y `--remove-orphans` no los toca).
- **Consecuencias**: producción levanta gateway + 7 microservicios (identity,
  catalog, stores, orders, logistics, finance, field) + Postgres + RabbitMQ. Las
  rutas del gateway hacia commissions/intelligence responderán **502** mientras
  estén bajados (no se tocan las políticas de ruta; se registra como punto a
  revisar si se alarga). Reversible: volver a mover las definiciones al compose
  base.
- **Actualización (2026-11-08)**: la lista real de producción es **9
  microservicios**: identity, catalog, stores, orders, logistics, scheduling
  (3011), finance, field y storage. `storage` (ADR-24) y `scheduling` (ADR-44)
  se incorporaron después de este ADR.
- **Actualización (2026-11-03)**: ADR-37 despliega `commissions-service` en
  **stage** para validar el portal de empresa. La exclusión de **producción**
  se mantiene: sigue fuera de `docker-compose.yml`.

---

## ADR-18: Sesiones revocables — logout por `jti` (R-GW-4)

- **Fecha**: 2026-10-06
- **Estado**: Aceptado
- **Contexto**: la autenticación era **JWT stateless** sin persistencia: no
  había logout ni forma de revocar el refresh token, aunque **R-GW-4** exige
  ("los refresh tokens pueden revocarse cerrando sesión"). El access token
  caducaba a los 900 s, pero un refresh filtrado era válido 7 días sin remedio, y
  cambiar la contraseña no invalidaba nada.
- **Decisión**: persistir cada sesión emitida en **`identity.sesiones`**,
  identificada por el **`jti`** (uuid) incluido en el refresh token:
  - `login`/`registro` crean la sesión; `refresh` solo renueva si la sesión sigue
    activa (no revocada y no expirada).
  - `POST /api/v1/auth/logout` (autenticado, cualquier rol) revoca la sesión del
    `refresh_token` presentado o, si se omite, **todas** las del usuario.
  - `cambiar-contrasena` revoca **todas** las sesiones (obliga a re-autenticar).
  - Soft delete por `revocada_en` (R-DB-5); DDL canónico en
    `infra/db/init/08_auth_sesiones.sql` (R-DB-6).
- **Consecuencias**: el logout sí invalida el refresh (el access sigue válido
  hasta su TTL de 900 s — lo que se revoca es el refresh, como pide R-GW-4). El
  enrutado sigue **stateless** en el gateway (no consulta la BD) y no añade
  latencia. No hay **rotación** de refresh en esta entrega (misma `jti` al
  renovar); la rotación y el cierre selectivo de sesiones desde un listado quedan
  como deuda si se piden. Sobre una BD ya inicializada el DDL debe aplicarse una
  vez a mano (los scripts de `init/` solo corren en un volumen vacío); es
  idempotente.

---

## ADR-19: Dependencias de desarrollo — poda en la imagen y riesgo aceptado del tooling de test

- **Fecha**: 2026-10-14
- **Estado**: Aceptado
- **Contexto**: la puerta de seguridad de CI (`npm audit --audit-level=high`,
  R-QA-6) reportó **1 critical** (Handlebars, vía `ts-jest`) y **20 moderate**,
  todas en la cadena de **test** (`jest`/`ts-jest`/`babel`/`js-yaml`/`argparse`/
  `sprintf-js`). El critical se cerró fijando `handlebars@^4.7.10` por `overrides`
  (bump no rompiente en 4.x). Las 20 moderate **no tienen fix sin un cambio mayor**
  (el `fixAvailable` que propone npm apunta incluso a *bajadas* de `jest`), y
  `npm audit fix` **no reduce** el número pero reescribe miles de líneas del lock
  sin beneficio. Además, el `Dockerfile` copiaba **todo** `node_modules` al runtime,
  incluidas esas devDependencies.
- **Decisión**:
  1. **Podar el runtime**: las imágenes de servicio ejecutan `npm prune --omit=dev`
     tras compilar, de modo que el tooling de test **no viaja** en la imagen
     publicada (R-CD-7/R-CD-14). Aplica al `Dockerfile` raíz, a la plantilla y a
     los `packages/<servicio>/Dockerfile`.
  2. **No forzar** un major de `jest`/`babel` solo por moderates **dev-only**; el
     gate R-QA-6 se mantiene en `--audit-level=high` (bloquea `high`/`critical`).
  3. Registrar el riesgo residual como **aceptado** y acotado a dependencias que
     **no se despliegan**.
- **Consecuencias**: el `node_modules` del runtime baja de ~190 MB a ~85 MB, se
  elimina superficie de ataque en la imagen (no hay `jest`/`babel` en producción) y
  el gate sigue bloqueando lo que importa. Los 20 moderate quedan como deuda
  **visible** ligada al runner de tests; si se adopta `Vitest` (como en el
  microservicio de almacenamiento) o un major de `jest` que los resuelva, se
  revisará. Verificado con `docker build` real de `orders-service` y
  `finance-service`.

---

## ADR-20: Migración del runner de pruebas de Jest a Vitest

- **Fecha**: 2026-10-14
- **Estado**: Aceptado
- **Contexto**: las suites corrían con **Jest 30 + ts-jest** en los 10 workspaces.
  Esa cadena arrastraba deuda de seguridad **dev-only** (20 moderate, ADR-19) y un
  critical en `handlebars`; `npm audit fix` no los resolvía sin cambios mayores
  (bajadas de `jest`), y el árbol de dependencias era enorme (~1200 paquetes).
- **Decisión**: migrar a **Vitest 4** (compatible con Node 20 del CI):
  - Config **por workspace** en `packages/*/vitest.config.ts` (antes `jest` en
    `package.json`): specs `*.spec.ts`, entorno node, alias `@core/shared`,
    cobertura **v8** con `thresholds` por servicio.
  - API de test `jest.*` → `vi.*`; `jest.Mock` → `Mock` (`vitest`).
  - **SWC** (`unplugin-swc`) para emitir metadatos de decoradores: esbuild (por
    defecto en Vite/Vitest) no los emite y la **DI de NestJS** (`Test.createTestingModule`)
    rompía. Afectaba a 2 specs de `market-intelligence-service`.
  - `require()` dinámico → `import` estático (Vitest no resuelve `require` en ESM).
  - Excluir `src/**/*.spec.ts` del `tsconfig` de build en los workspaces que no lo
    hacían (evita que los specs viajen en `dist/`).
  - El job `test` de CI pasa a `npm test` (el script raíz ya corre cada workspace
    con `--coverage`; el `-- --coverage` extra duplicaba el flag y Vitest lo rechaza).
- **Consecuencias**: `npm audit` baja a **0 vulnerabilidades** (desaparecen las 20
  moderate y el critical de `handlebars`); el árbol de deps se reduce a ~377
  paquetes; **385 tests** en verde. Los **umbrales de cobertura se recalibraron**
  porque el proveedor y el alcance cambian (ahora instrumenta todos los ficheros
  del alcance, como hacía `collectCoverageFrom`), según R-COV-4 y la tabla de
  `test/06-estandares-cobertura.md`. Esta decisión **supersede** la parte de
  devDependencies de ADR-19 (el riesgo aceptado de jest/babel deja de existir).

---

## ADR-21: Credencial de RabbitMQ por entorno (sin secreto en el repo)

- **Fecha**: 2026-10-14
- **Estado**: Aceptado
- **Contexto**: `infra/rabbitmq/rabbitmq.conf` (versionado) fijaba
  `default_user`/`default_pass` con una credencial de **desarrollo**, y los tres
  composes (dev, stage y prod) montaban ese mismo fichero → la credencial de
  RabbitMQ era **idéntica en todos los entornos y estaba commiteada**. La deuda
  estaba anotada en ADR-15 y en `dockploy-setup.md` §5.
- **Decisión**: retirar `default_user`/`default_pass` del conf (que conserva solo
  el hardening: `loopback_users.guest=false`, `default_vhost`) e inyectar la
  credencial por entorno desde `RABBITMQ_USER`/`RABBITMQ_PASSWORD` vía
  `RABBITMQ_DEFAULT_USER`/`RABBITMQ_DEFAULT_PASS` en el servicio `rabbitmq` de
  `docker-compose.yml`, `docker-compose.dev.yml` y `docker-compose.stage.yml`
  (ADR-22).
- **Consecuencias**: la credencial es **única por entorno** y ya **no hay un
  secreto commiteado** (`R-CD-7`); dev no cambia (toma el valor de su `.env`).
  En un volumen ya inicializado, `RABBITMQ_DEFAULT_*` **no** re-crea el usuario
  (RabbitMQ solo crea el usuario por defecto en un volumen vacío): para aplicar
  una credencial nueva en un entorno existente hay que rotarla por la gestión de
  RabbitMQ o recrear el volumen. Cierra la deuda marcada en ADR-15.

---

## ADR-22: Un solo compose por entorno (dev/stage/prod); producción = `docker-compose.yml`

- **Fecha**: 2026-10-14
- **Estado**: Aceptado
- **Contexto**: existían **cuatro** archivos de "entorno" y dos overlays. El
  `docker-compose.yml` era una **base** que construía las imágenes en local (y que
  dev usaba vía overlay de puertos), mientras que `docker-compose.prod.yml` y
  `docker-compose.stage.yml` eran **idénticos entre sí** salvo el tag `:prod`/`:stage`
  y el `env_file`, y a su vez **duplicaban la estructura completa** de la base
  (mismo conjunto de servicios; sólo cambiaba `build:` por `image:`). Cualquier
  cambio en un servicio había que replicarlo en 2–3 archivos, y `commissions-service`
  / `market-intelligence-service` vivían aparte en `docker-compose.extra.yml`.
- **Decisión**:
  1. **`docker-compose.yml` = producción**: asume el contenido del antiguo
     `docker-compose.prod.yml` (imágenes GHCR `:prod`, `env_file: .env.production`,
     sin `build:`).
  2. **`docker-compose.stage.yml` = pre-producción** (GHCR `:stage`, `.env.stage`),
     sin cambios.
  3. **`docker-compose.dev.yml` = desarrollo autocontenido**: construye local
     (`build:`, `env_file: .env`), publica `8080` + `5432`/`5672`/`15672` e incluye
     los **10 servicios** (absorbe el antiguo `docker-compose.extra.yml`).
  4. Se **eliminan** `docker-compose.prod.yml` y `docker-compose.extra.yml`.
  5. `docker-compose.observability.yml` sigue siendo una **capa opcional** que se
     añade con `-f` a dev o a producción.
  6. `deploy.yml` resuelve: dev → `-f docker-compose.dev.yml` (`--build`), stage →
     `-f docker-compose.stage.yml`, prod → `-f docker-compose.yml` (sin `build`).
     El test de reglas `R-CD-3` verifica que prod/stage no contengan `build:` y sí
     las imágenes GHCR con `pull_policy: always`; dev debe tener `build:` y los 10 servicios.
- **Consecuencias**: quedan **tres entornos = tres archivos** (dev, stage, prod),
  sin la duplicación base/prod. `R-CD-3` se mantiene intacto (prod/stage consumen
  GHCR sin reconstruir). Supersede parcialmente **ADR-15/16/17**: el "compose base"
  pasa a ser el de producción, los puertos de datos/broker viven en el entorno dev
  (ya no como overlay) y el overlay `extra` desaparece. **Trade-off asumido**: prod
  y stage siguen compartiendo la lista de servicios entre sí; se aceptan como
  entornos separados con imágenes y variables distintas. **Actualización
  (2026-11-03)**: ADR-37 separa la lista: stage incluye `commissions-service`
  y producción no. **Actualización (2026-11-08)**: dev construye **11
  microservicios** (se añade `scheduling-service`, ADR-44) y stage despliega 10;
  producción despliega 9 (sin `commissions` ni `market-intelligence`).
---

## ADR-23: Arquitectura modular del motor de gobernanza (`scripts/`)

- **Fecha**: 2026-10-14
- **Estado**: Aceptado (implementado el 2026-10-14 en cuatro fases)
- **Contexto**: `scripts/` es el mecanismo que mantiene el proyecto en su
  **punto fijo**: ejecuta las reglas de `docs/rules` que son verificables por
  máquina (job `rules-check` de CI, `npm run rules:check`). Hoy mezcla tres
  responsabilidades —**motor de gobernanza**, utilidades de build
  (`swagger-aggregate.mjs`) y demo E2E (`smoke.mjs`)— y dentro del motor no
  separa infraestructura reutilizable de reglas del proyecto:
  - `cli.mjs rules` descubre suites por **nombre de archivo** (`*.test.mjs`):
    no hay registro ni metadata de qué IDs cubre cada suite.
  - `helpers/repo.mjs` mezcla utilidades genéricas (git, paths) con datos del
    proyecto (`MAIN_BRANCH`).
  - `project.config.mjs` afirma ser "el único archivo a editar al portar el
    motor", pero en la práctica hay que arrastrar el runner y los helpers.
  - El regex de IDs y la ruta `scripts/rules` están **duplicados/hardcodeados**
    en `meta.test.mjs`.
  - El motor queda **fuera de ESLint** (~160 errores acumulados,
    `docs/rules/test/README.md`) y no tiene tests propios.
  - Con ~269 IDs de regla en `docs/rules` y sólo una veintena codificados, el
    crecimiento por dominio no tiene dónde ocurrir.
- **Decisión**: adoptar una arquitectura en capas con dependencias en un solo
  sentido y un contrato explícito por suite.
  1. **Capas**: `engine/` (infra reutilizable, **cero** conocimiento del
     proyecto), `config/` (datos del proyecto), `rules/<dominio>/` (reglas
     ejecutables), `tools/` (operaciones: smoke, swagger) y `cli.mjs` (único
     entrypoint). Regla de dependencia: `rules → engine + config`;
     `engine → nada del proyecto`; `tools → engine/lib`.
  2. **Contrato `defineSuite`**: cada suite exporta
     `{ id, area, rules[], mode: 'pure'|'repo', run }`. El runner descubre
     **importando**, obtiene metadata y puede filtrar por modo/dominio y
     **reportar cobertura de reglas**.
  3. **Manifiesto** en `config/manifest.mjs`: lista de suites exigidas
     (`{ id, archivo }`) que sucede a `REQUIRED_RULE_SUITES` preservando
     **R-CI-7**; el mapa regla→suite se **deriva** de la metadata de cada suite
     para el reporte de cobertura (qué reglas tienen check ejecutable y cuáles
     son sólo-auditoría).
  4. **`cli.mjs`** con subcomandos (`rules`, `smoke`, `swagger`); los
     `npm scripts` (`rules:check`, `demo`, `swagger:export`) pasan a envoltorios,
     sin ruptura para CI ni para el flujo local.
  5. **El motor se valida a sí mismo**: `engine/lib/*` con tests propios y
     `scripts/**` incorporado al alcance de ESLint (cierra la deuda declarada).
- **Consecuencias**: añadir una regla pasa a ser *un archivo en
  `rules/<dominio>/`*; portar el motor a otro repo del stack es `engine/` +
  `config/` sin tocar `rules/`; las suites puras corren sin git ni red. El motor
  **conserva `node:test`** (built-in, reporter `spec`), coherente con ADR-20 —
  que migró a Vitest sólo los workspaces TypeScript—. La migración es
  incremental en **4 fases**, cada una con `rules:check` verde y commit atómico
  propio (**R-IA-6**); no cambia el comportamiento de ninguna regla. El diseño
  detallado y el contrato viven en [`scripts/README.md`](../scripts/README.md).
- **Implementado (2026-10-14):** las cuatro fases quedaron aplicadas; el motor
  ahora se lintea y tiene autotests (`npm run test:engine`). El nuevo reporte de
  cobertura destapó un hallazgo de gobernanza: **`R-CI-9` y `R-CD-22` se citaban
  en los scripts sin existir en `docs/rules`** (rangos reales `R-CI` 1–6 y
  `R-CD` 1–13). Resuelto definiendo **R-CI-7** (manifiesto de suites) y
  **R-CD-14** (higiene de imagen) y ajustando las referencias.

---

## ADR-24: Almacenamiento de objetos con MinIO y multi-tenancy por bucket

- **Fecha**: 2026-10-16
- **Estado**: Aceptado
- **Contexto**: el MVP necesita guardar binarios (imágenes de producto, adjuntos) que hoy
  no tienen sitio: los servicios solo persisten metadata en Postgres. La regla `R-SB-6`
  pide que, si se adopta almacenamiento de objetos, el acceso se abstraiga tras una
  interfaz en `packages/shared`. El proyecto es **multi-tenant** (`tenant_id` en el JWT que
  emite `identity-service`) y se quiere aprovechar el aislamiento nativo de los buckets.
- **Opciones**:
  1. **Supabase Storage**: encaja con AD-08, pero ata el dominio a un proveedor y a un SDK,
     y en local obliga a emularlo.
  2. **MinIO (S3-compatible)**: corre en la misma red Docker, es el estándar S3 y soporta
     URLs prefirmadas y políticas por bucket, con paridad local/stage/producción.
  3. Prefijos por tenant en un bucket único: más barato de operar, pero sin políticas,
     cuotas ni ciclos de vida por organizacion.
- **Decisión**:
  1. **MinIO** como almacén de objetos, con **un bucket por tenant** (`t-<tenantId>`)
     creado de forma perezosa por un microservicio nuevo, `storage-service` (puerto 3010,
     esquema `storage`), con la misma arquitectura que el resto (NestJS + outbox + métricas
     + OpenAPI + tests + Dockerfile por servicio).
  2. **URLs prefirmadas**: la subida es un `PUT` directo del cliente a MinIO (los bytes no
     pasan por el servicio) y la descarga un `GET` firmado con TTL corto. El servicio solo
     valida (tipo, tamano, cuota) y registra la metadata.
  3. El host de firma se separa del de operación (`MINIO_PUBLIC_ENDPOINT`): el servicio
     opera contra el nombre interno del compose y **firma con el host público** que resuelve
     el cliente. En stage/producción el `9000` de MinIO se publica **solo en loopback**
     (lo alcanza Traefik) y el acceso público va por su **dominio HTTPS**.
  4. Cuotas y límites por tenant (`storage.buckets`: cuota, uso y estado) con whitelist de
     content-types y tamano máximo por objeto; los objetos `pendiente` no consumen cuota
     hasta confirmarse contra MinIO.
  5. El acceso se abstrae tras el puerto `AlmacenObjetos` de `packages/shared` (R-SB-6),
     implementado por `MinioAlmacen` dentro del servicio: cambiar de proveedor S3-compatible
     solo toca esa clase y sus dobles de test.
  6. El tenant viene del JWT de `identity-service` (cabecera `x-tenant` que inyecta el
     gateway, R-GW-3); se añade `tenant_id` a los claims SQL (`request.jwt.claims`) para que
     RLS pueda aislar por organizacion (R-DB-2/R-SB-3).
- **Consecuencias**:
  - `storage-service` entra en dev, staging y producción (a diferencia de ADR-17) y cuenta
    para la readiness del gateway; se publica el 9000 de MinIO (API, nunca la consola)
    porque es el host firmado en las URLs prefirmadas.
  - Un usuario sin `tenant_id` (p. ej. un comprador recién registrado) no tiene
    almacenamiento: responde `TENANT_REQUERIDO`. Asignarle tenant es trabajo de
    `identity-service`.
  - MinIO requiere credencial propia por entorno (`MINIO_ROOT_USER`/`MINIO_ROOT_PASSWORD`,
    R-CD-7/ADR-21) y un volumen `minio_data`; sin la credencial el servicio no arranca.
  - Los objetos `pendiente` que nunca se confirman no consumen cuota, pero dejan fila
    huerfana: se deja como trabajo futuro una limpieza por ciclo de vida.
  - Si algún día se adopta Supabase Storage, la interfaz de `shared` permite sustituir la
    implementación sin tocar el dominio.
  - La imagen de MinIO se fija por **digest** de un espejo del proyecto oficial
    (`elestio/minio`, = `RELEASE.2025-09-07T16-13-09Z`), porque `minio/minio` no está
    disponible en este entorno; sigue siendo un MinIO auténtico y S3-compatible.

---

## ADR-25: Empresas multi-tenant, participación de vendedores y modalidad logística

- **Fecha**: 2026-10-19
- **Estado**: Aceptado
- **Contexto**: el modelo inicial usa `admin` como autoridad global y
  `vendedor_id` simultáneamente como usuario, propietario de tienda, titular de
  ofertas y beneficiario de liquidaciones. El negocio requiere separar al
  operador global, al empresario propietario de productos y a sus vendedores.
  Al crear un vendedor, el empresario debe asignarle un porcentaje de
  participación sobre las ventas. Cada empresa también debe poder usar la
  logística global de la plataforma, operar una flota propia o combinar ambas.
- **Decisión**:
  1. `super_admin` será el rol global de plataforma. Una `empresa` será el
     tenant comercial y sus permisos se expresarán mediante membresías con
     roles `empresario` y `vendedor`; un usuario no representará por sí mismo
     la propiedad de una empresa o tienda.
  2. La membresía del vendedor guardará una `participacion_porcentaje`
     predeterminada, definida por el empresario al invitarlo o crearlo. Esta
     participación es distinta del `margen` comercial de una oferta: el margen
     determina el precio de venta y la participación determina cuánto recibe el
     vendedor. Futuras excepciones por producto podrán sobrescribir el valor
     predeterminado sin cambiar su significado.
  3. La empresa elegirá `modalidad_logistica` entre `plataforma`, `propia` e
     `hibrida`. En modo híbrido, la asignación se resolverá por envío y quedará
     auditada; no se inferirá únicamente de la configuración vigente.
  4. No se creará otro microservicio logístico. `logistics-service` conservará
     la responsabilidad sobre guías, asignación y ciclo del envío;
     `field-service` conservará personal, vehículos, rutas y tracking aislados
     por tenant. La flota global será un proveedor/tenant de plataforma y las
     flotas propias pertenecerán al tenant empresarial.
  5. Las mutaciones entre identidad, pedidos y logística se propagarán mediante
     eventos y outbox (R-AR-2/R-AR-3). Cada servicio mantendrá sus tablas en su
     propio esquema (R-DB-1); los eventos transportarán los identificadores y
     porcentajes necesarios para conservar el histórico de cada venta.
  6. La liquidación se calculará por línea de orden, congelando en la venta el
     `empresa_id`, `tienda_id`, `vendedor_id` y porcentaje aplicable. Cambiar la
     participación de un vendedor no modificará ventas anteriores.
- **Consecuencias**:
  - La migración se hará incrementalmente: identidad empresarial; catálogo y
    tiendas por empresa; pedidos multi-vendedor; liquidaciones; asignación
    logística. Cada etapa será un PR revisable hacia `develop` (R-PR-1/2).
  - JWT mantendrá `tenant_id` como empresa activa, pero la autorización sensible
    comprobará una membresía activa y RLS; el frontend no será autoridad de
    permisos (R-DS-3/R-DB-2).
  - La modalidad logística podrá elegirse durante la creación de la empresa y
    modificarse posteriormente, sin crear automáticamente vehículos o personal.
    Elegir flota propia habilita su administración en `field-service`.

---

## ADR-26: Slugs públicos de empresas y tiendas

- **Fecha**: 2026-10-23
- **Estado**: Aceptado
- **Contexto**: las rutas de empresa y tienda usan UUID, que son claves
  internas correctas pero no legibles ni estables para compartir. El negocio
  necesita URLs públicas con el nombre del recurso, sin romper los enlaces
  existentes ni las rutas UUID que ya consumen otros servicios. Además, un
  cambio de nombre no debe dejar enlaces muertos.
- **Decisión**:
  1. El soporte de slugs es **aditivo**: cada empresa y tienda conserva su UUID
     como clave interna y las rutas existentes (`/api/v1/empresas/{id}` y
     `/api/v1/tiendas/{id}`) aceptan **UUID o slug**. En OpenAPI se mantiene el
     nombre de path `{id}` y se documenta que admite ambas formas, para no
     romper el contrato.
  2. La **unicidad es global por tipo**: un slug de empresa es único entre
     todas las empresas y uno de tienda entre todas las tiendas. No se usan
     prefijos ni el ámbito de la empresa.
  3. El slug se deriva del nombre con una normalización determinista
     (`packages/shared/src/slug.ts`): sin diacríticos, minúsculas, solo
     `[a-z0-9-]`, entre 2 y 80 caracteres. Se puede enviar un slug explícito al
     crear; si se omite, las colisiones se resuelven con sufijos `-2`, `-3`, …
     Un slug explícito ocupado responde `409`.
  4. Los slugs **no se reutilizan nunca**. Las tablas
     `identity.empresa_slugs` y `stores.tienda_slugs` conservan el historial
     completo y su clave primaria es el propio slug; el slug vigente es la fila
     con `reemplazado_en IS NULL`. Así un slug antiguo siempre tiene un destino
     inequívoco.
  5. Al cambiar un slug (`PATCH /api/v1/empresas/{id}/slug` o
     `PATCH /api/v1/tiendas/{id}/slug`), el anterior queda en el historial y las
     consultas que lo usen responden **301** con `Location` apuntando al slug
     actual. El gateway usa `redirect: 'manual'` para no convertir ese 301 en un
     200 y propagar la redirección al cliente.
  6. `GET /api/v1/empresas/{id}` **nunca es público**: exige JWT y membresía
     activa (o rol global `super_admin`/`admin`). La autorización se comprueba
     antes de emitir el 301 para no revelar la existencia de empresas ajenas.
     `GET /api/v1/tiendas/{id}` sigue siendo público para el storefront; el
     frontend puede montar la URL legible `/tienda/{slug}/shop` sobre ese
     contrato.
  7. El historial se mantiene por trigger `SECURITY DEFINER` para que cualquier
     vía de escritura registre el slug, y las tablas nuevas tienen RLS
     (`identity.empresa_slugs`, `stores.tienda_slugs`).
- **Consecuencias**:
  - La migración `01f_slugs.sql` hace backfill de empresas y tiendas existentes
    con sufijos deterministas y registra el slug inicial en el historial. Es
    idempotente y solo hacia adelante (R-CD-5/R-DB-6).
  - Renombrar una empresa o tienda no rompe enlaces compartidos, pero un slug
    liberado no puede reasignarse a otra entidad: el alias anterior es
    permanente para evitar redirecciones ambiguas.
  - El UUID sigue siendo la referencia para eventos, pedidos y llamadas
    servicio→servicio; el slug es solo una clave de presentación y resolución.
  - Los slugs reservados (`admin`, `api`, `empresa`, `tienda`, etc.) se rechazan
    para no colisionar con rutas del gateway ni roles de la plataforma.

---

## ADR-27: Catálogo de productos por empresa

- **Fecha**: 2026-10-24
- **Estado**: Aceptado
- **Contexto**: `catalog.productos` nació como catálogo maestro único de la
  plataforma. ADR-25 le añadió `empresa_id` como etiqueta opcional, pero el SKU
  siguió siendo `UNIQUE` global, el stock se proyectó por SKU y la sincronización
  de ofertas actualizaba todas las tiendas con ese SKU. El resultado es un
  catálogo compartido: dos empresas no pueden usar el mismo código y el stock de
  una contamina a la otra.
- **Decisión**:
  1. El catálogo es **por empresa**. `catalog.productos.empresa_id` es
     obligatorio y la unicidad pasa de `sku` a `(empresa_id, sku)`. El SKU sigue
     siendo el identificador legible dentro de cada empresa, no entre empresas.
  2. Las proyecciones y agregados heredan la clave compuesta:
     `producto_catalogo_vista` y `stock_vista` usan `(empresa_id, sku)`;
     `inventario_mensual_mv` usa `(empresa_id, sku, periodo)`; históricos y
     ajustes guardan `empresa_id` y dejan de referenciar el SKU global.
  3. El stock se reserva, reintegra y sincroniza por `(empresa_id, sku)`.
     `stock.updated` incluye `empresa_id` por ítem, de modo que stores solo
     actualiza las ofertas de la empresa dueña y market-intelligence no mezcla
     demanda de productos homónimos.
  4. Solo las empresas de tipo `comercial` tienen catálogo.
     `identity.empresas.tipo_empresa` (`comercial | logistica | plataforma`) se
     asigna por defecto a `comercial`; la logística y la plataforma quedan
     excluidas. El alta de producto valida la empresa por API interna de identity
     y falla cerrado si no puede verificarla.
  5. La lectura pública del catálogo exige `empresa_id` (o la empresa del token):
     `GET /api/v1/catalog/productos` y su detalle ya no exponen el catálogo de
     todas las empresas. Se retira la política RLS de lectura anónima directa.
  6. Los productos legados sin empresa se asignan a una empresa comodín
     (`00000000-0000-0000-0000-000000000000`, tipo `plataforma`, estado
     `inactiva`). No se listan, no se pueden publicar y no admiten altas nuevas;
     un administrador debe reasignarlos para reactivarlos.
- **Consecuencias**:
  - La migración `01h_catalogo_por_empresa.sql` es aditiva e idempotente sobre
    bases existentes (R-DB-6) y reconstruye las proyecciones con la nueva clave.
  - Los clientes que listaban el catálogo global deben enviar `empresa_id`; es un
    cambio de contrato de lectura documentado en OpenAPI.
  - `stock.updated` y `devolucion.solicitada` cambian su payload (campo
    `empresa_id` por ítem); productores y consumidores se actualizan en el mismo
    cambio.
  - El catálogo legado no se borra (R-DB-5): queda inactivo y auditable.

---

## ADR-28: Productos con variantes e imágenes públicas

- **Fecha**: 2026-10-25
- **Estado**: Aceptado
- **Contexto**: el onboarding de empresa crea productos y los publica en una
  tienda, pero el contrato de `catalog` no modela variantes ni imágenes. ADR-24
  ya construyó `storage-service` con buckets por tenant y citó las imágenes de
  producto como motivación, pero nunca se creó la relación producto↔objeto. El
  resultado es un flujo a medias: se pueden crear y publicar productos, pero no
  adjuntarles imágenes.
- **Decisión**:
  1. **Variante = fila hija de `catalog.productos`** (`producto_padre_id`), con
     SKU, precio y stock propios y `atributos` JSON (color, talla, etc.). El
     padre es una ficha de presentación: agrega stock y precio mínimo de sus
     hijas y **no se vende directamente** si tiene variantes; las ofertas y
     pedidos usan el SKU de la variante. Un producto sin variantes sigue siendo
     vendible como hasta ahora.
  2. **Imágenes**: `catalog.producto_imagenes` asocia un `producto_id` (padre o
     variante) con un `objeto_id` de `storage.objetos`, con `orden` 0–2
     (`CHECK`) y una sola principal por producto. El máximo de 3 se garantiza
     por la clave `(producto_id, orden)`; el servicio valida el tenant, el
     estado `activo`, el `content_type` de imagen y que el objeto sea público.
  3. **Servido estático**: `storage.objetos` añade `publico` (default `false`).
     `GET /api/v1/storage/public/objetos/:id` sirve el binario desde MinIO sin
     autenticación, con `Cache-Control` inmutable. El UUID del objeto es la
     capacidad: no se expone el bucket ni la clave interna. Las rutas públicas
     se excluyen del gate Basic de staging y del rate limit global para no
     romper las páginas de catálogo.
  4. **Ofertas**: `stores.ofertas` congela `producto_padre_id`, `atributos` e
     `imagen_objeto_id` al publicar. La tienda pública agrupa por
     `producto_padre_id` y muestra la imagen principal de la variante.
  5. **Contrato**: `CrearProductoRequestDto` acepta `variantes[]` e `imagenes[]`;
     el detalle devuelve `variantes[]` e `imagenes[]` (máx. 3 por nivel). Las
     operaciones de variantes e imágenes tienen endpoints propios para edición
     posterior.
- **Consecuencias**:
  - Migraciones aditivas: `01i_variantes_imagenes.sql` (catálogo),
    `09a_storage_publico.sql` (storage) y `09b_ofertas_variantes.sql` (stores).
  - Los listados públicos muestran solo productos padre; el detalle incluye sus
    variantes. El inventario agregado excluye la fila contenedora para no contar
    el stock dos veces.
  - `storage-service` pasa a servir bytes (no solo firmar URLs); se añade
    `leer` al puerto `AlmacenObjetos` y el endpoint público correspondiente.
  - El frontend debe subir cada imagen con `publico=true`, confirmar el objeto y
    enviar los `objeto_id` al crear el producto o la variante.
  - `catalog` consulta a `stores` (`/internal/ofertas/producto/:id/activas`)
    antes de crear/eliminar una variante o borrar la imagen principal. Si hay
    ofertas activas, la operación falla cerrada (`OFERTAS_ACTIVAS`): primero se
    desactivan las ofertas. Los ajustes manuales de stock publican
    `stock.updated` para que las ofertas vivas reflejen el stock real.
  - Deuda residual: borrar un objeto directamente en `storage` no consulta las
    referencias de `catalog`; la URL pública quedaría rota. La baja de imágenes
    debe hacerse por el endpoint de catálogo.

---

## ADR-29: Proxy público del API para el frontend de Firebase

- **Fecha**: 2026-10-25
- **Estado**: Aceptado — **sustituido por ADR-0005** (2026-11-12)
- **Contexto**: el frontend público de Firebase no puede enviar el Basic Auth del
  gate de staging sin exponer la credencial en el bundle. Firebase Functions
  requeriría plan Blaze/Secret Manager; el bypass por `Origin` es falsificable y
  no es autenticación.
- **Decisión**:
  1. El gateway expone un prefijo **público** `/api-proxy/api/v1/**` que actúa
     como proxy server-side. El handler añade el `Authorization: Basic` con
     `EDGE_BASIC_AUTH` (variable del gateway) y reenvía al gateway interno
     (`127.0.0.1:$PORT`) con `x-forwarded-for` del cliente.
  2. Si la petición trae un **Bearer**, se reenvía tal cual y el gateway valida
     el JWT; el Basic solo se usa en `login`, `registro`, `refresh`,
     `restablecer-contrasena` o cuando no hay Bearer.
  3. CORS se limita a `CORS_ORIGINS`; el preflight se responde en el proxy. El
     cuerpo se limita a 1 MB y la respuesta se transmite en streaming (imágenes
     incluidas). Timeout de 60 s.
  4. La ruta pública no es una frontera de seguridad: cualquiera que la conozca
     puede usarla, igual que el frontend público. La autorización real de datos
     sigue siendo el JWT y RLS. El secreto Basic no se expone.
  5. Producción no configura `EDGE_BASIC_AUTH`; el proxy funciona igual sin
     añadir Basic. El frontend apunta a
     `https://api.kbcoleccion.com/api-proxy/api/v1`.
- **Consecuencias**:
  - No hace falta Firebase Functions/Blaze ni una credencial Basic en el
    navegador.
  - El forward interno añade un salto; el 504 de identity sigue siendo un
    problema del backend, no del proxy.
  - El bypass por `Origin` se retira en el mismo cambio.
  - La API directa sigue exigiendo Basic para clientes que no usan el proxy.

---

## ADR-30: Backend de operación de comercio para los módulos de workspace

- **Fecha**: 2026-10-29
- **Estado**: Aceptado
- **Contexto**: los módulos `banks`, `barcodes`, `clients`, `credits`, `expenses`,
  `finance`, `payables` y `purchases` del frontend persistían en `localStorage`
  porque el contrato público no exponía sus operaciones. `catalog`, `sales` y
  `reports` ya estaban cubiertos por `/catalog/productos` y `/orders`.
- **Decisión**:
  1. Exponer una superficie `/api/v1/comercio/**` atendida por
     `finance-service` con los recursos que faltaban: bancos, créditos, gastos,
     cuentas por pagar, proveedores, compras, órdenes de compra, caja
     (movimientos, métodos, cierres, caja chica y transferencias), clientes y
     códigos de barras.
  2. Persistir en `finance.workspace_registros` con columnas de control
     (`tenant_id`, `propietario_id`, soft delete) y un payload JSONB por
     recurso. El empresario se aísla por tenant; el vendedor por
     `propietario_id = auth.uid()` (RLS incluida).
  3. Mantener montos en centavos enteros (`*_cents`) según R-DI-1 y reutilizar
     `Money` para totales de compras y saldos de transferencias.
  4. El gateway enruta `/api/v1/comercio/**` a `finance-service` y autoriza a
     `super_admin`, `admin`, `empresario` y `vendedor`; los recursos de caja y
     compras quedan restringidos a empresa en el servicio.
- **Consecuencias**:
  - El frontend puede migrar de `localStorage` a la API sin cambiar sus modelos
    de dominio, y el contrato OpenAPI documenta cada operación.
  - El libro JSONB prioriza la paridad con los cálculos locales; si un recurso
    necesita consultas relacionales intensivas se promoverá a tabla propia.
  - Los cierres y transferencias se calculan en servidor para evitar
    duplicados y sobregiros por concurrencia.

---

## ADR-31: Catálogo operativo con metadatos y servicios

- **Fecha**: 2026-10-30
- **Estado**: Aceptado
- **Contexto**: el QA del módulo Productos/Servicios detectó que costo y
  metadatos operativos vivían en `localStorage`, que los servicios no tenían
  recurso backend y que el estado comercial (`activo/inactivo`) se confundía con
  la disponibilidad de stock (`disponible/agotado`).
- **Decisión**:
  1. Incorporar al contrato de producto `costo`, `marca`, `codigo_barras`,
     `unidad`, `permite_fracciones`, `unidad_compra`, contenido, tipo de
     precio/costo, stock mínimo/máximo, garantía, materia prima, ubicación y
     `estado_operativo`.
  2. Mantener `estado` como disponibilidad de stock y `estado_operativo` como
     alta/baja comercial. El listado público solo devuelve activos; el dueño y
     los admin ven también los inactivos.
  3. Publicar `catalog.servicios` con CRUD por empresa, código único por empresa,
     baja lógica y validación de precio, costo y duración (1-1440 min).
  4. Reforzar el aislamiento: el empresario siempre consulta su tenant y no puede
     pedir el catálogo de otra empresa.
- **Consecuencias**:
  - El frontend puede hidratar el modal y la tabla desde la respuesta del API y
    dejar de usar `localStorage` como fuente de verdad.
  - Los códigos de barras son únicos por empresa cuando están informados.
  - Los servicios quedan separados del inventario: no afectan stock ni reservas.

---

## ADR-32: Contrato backend de operaciones avanzadas de catálogo

- **Fecha**: 2026-10-30
- **Estado**: Aceptado
- **Contexto**: el QA dejó como “próxima fase” importación, configuración de
  inventario, combos, promociones, movimientos/traslados y escaneo. El backend
  es la fuente de verdad, así que esas funciones necesitan contrato y semántica
  propias antes de habilitarlas en la UI.
- **Decisión**:
  1. `GET/PUT /catalog/configuracion-inventario`: método de costeo
     (`promedio`/`fifo`/`ueps`), permitir stock negativo, alerta de stock bajo,
     actualización de costo en compra y unidad por defecto.
  2. `POST /catalog/productos/importar`: recibe filas ya parseadas (máx. 200),
     reutiliza la validación de alta y devuelve `importados`, `omitidos` y
     `errores` por fila.
  3. `GET /catalog/escanear?codigo=`: busca primero producto por código de barras
     y luego servicio por código/barras, respetando el tenant.
  4. `catalog.combos`: SKU/precio/estado + componentes; el costo total se calcula
     con el costo actual de los productos.
  5. `catalog.promociones`: tipos `2x1`, `descuento_cantidad`,
     `descuento_porcentaje` y `regalo`, con vigencia, producto y estado.
  6. `POST /catalog/inventario/movimientos`: `entrada`, `salida`, `ajuste` y
     `traslado`. Entrada/salida/ajuste modifican el stock y dejan auditoría en
     `catalog.ajustes_stock`; el traslado conserva el stock total y registra
     origen/destino. `salida` respeta `permitir_stock_negativo`.
- **Consecuencias**:
  - La UI ya tiene endpoints y reglas para dejar de mostrar “próximamente”.
  - Los combos no crean stock paralelo: su venta deberá descontar componentes.
  - Los traslados son un libro de movimientos; el stock por ubicación queda como
    evolución futura si se necesita inventario multiubicación.

---

## ADR-33: Contrato OpenAPI por servicio y por superficie

- **Fecha**: 2026-10-30
- **Estado**: Aceptado
- **Contexto**: cada servicio exportaba un único JSON con rutas públicas e
  internas mezcladas. El agregador separaba por prefijo, pero el contrato
  interno arrastraba todos los schemas, incluso los de uso exclusivamente
  público, y no había una validación por archivo de la superficie.
- **Decisión**:
  1. Cada servicio exporta `docs/openapi/<servicio>/public.openapi.json` e
     `internal.openapi.json` desde **el mismo documento Nest**. No se editan a
     mano.
  2. El exportador compartido calcula la clausura transitiva de `$ref`, de modo
     que cada archivo solo incluye los schemas que realmente usa.
  3. El agregador lee las carpetas, valida que el archivo público solo tenga
     `/api/v1/**` y el interno solo `/internal/**`, y rechaza specs planos
     obsoletos.
  4. Se añaden validaciones de layout: ambos archivos existen por servicio, los
     `$ref` resuelven y no quedan JSON planos.
- **Consecuencias**:
  - El contrato interno ya no incluye DTOs públicos (baja de ~155 a ~17 schemas
    en la superficie interna agregada).
  - El gate G-8 sigue igual (`git diff --exit-code docs/openapi ...`), pero ahora
    cubre 20 archivos generados.
  - Cinco servicios sin rutas internas mantienen un `internal.openapi.json`
    vacío para que la verificación sea uniforme.

---

---

## ADR-34: Perfil comercial y logo de empresa

- **Fecha**: 2026-10-30
- **Estado**: Aceptado
- **Contexto**: la empresa solo exponía nombre, slug, modalidad logística y tipo.
  El frontend necesitaba RUC opcional, datos de contacto/fiscales y logo para
  usarlo en documentos y storefront, pero no existía contrato.
- **Decisión**:
  1. Añadir a `identity.empresas` metadatos editables: `ruc`, razón social,
     nombre comercial, descripción, teléfono, correo, sitio web, dirección,
     ciudad, departamento, país, moneda, zona horaria, sector, representante
     legal y horario.
  2. Exponer `PATCH /api/v1/empresas/{id}/perfil` para edición parcial; el
     empresario solo edita su empresa y admin/super_admin cualquiera.
  3. El logo se sube con el flujo existente de `storage-service` (objeto público)
     y la empresa guarda `logo_objeto_id`. Identidad valida por API interna que
     el objeto sea imagen, esté activo y pertenezca al tenant.
  4. La respuesta incluye `logo_url` derivada; no se persiste una URL firmada.
  5. `ruc` es opcional pero único por empresa cuando está informado.
  6. `tipo_empresa` se puede enviar opcionalmente en `POST /empresas` y el
     empresario dueño puede cambiarlo con `PATCH /empresas/{id}/tipo`; admin y
     super_admin conservan el cambio global.
- **Consecuencias**:
  - El frontend puede completar el perfil gradualmente sin bloquear el alta.
  - No hay FK cruzada entre identidad y storage (R-DB-1).
  - El RUC vacío no participa en la unicidad; los RUC repetidos devuelven 409.

---

---

## ADR-35: Avatar de vendedor y usuario

- **Fecha**: 2026-11-03
- **Estado**: Aceptado
- **Contexto**: el empresario podía ver nombre, correo y participación de sus
  vendedores, pero no una imagen. La empresa ya tenía logo; faltaba el avatar
  individual.
- **Decisión**:
  1. Añadir `avatar_objeto_id` a `identity.usuarios` y validar el objeto contra
     `storage-service` (imagen pública, activa y del mismo tenant).
  2. Exponer `PATCH /api/v1/usuarios/{id}/avatar` para el propio vendedor, el
     empresario de su tenant y admin/super_admin. `null` elimina el avatar.
  3. Devolver `avatar_url` derivada en el usuario, la sesión y el listado de
     vendedores de la empresa (`GET /empresas/{id}/vendedores`).
  4. Mantener el binario en storage y la referencia en identidad, sin FK
     cruzada (R-DB-1).
- **Consecuencias**:
  - El empresario puede mostrar el avatar de cada vendedor en su panel.
  - El vendedor puede cambiar su propio avatar sin depender del empresario.
  - El frontend reutiliza el flujo de subida de storage y solo envía el UUID.

---

---

## ADR-36: Logo de tienda

- **Fecha**: 2026-11-03
- **Estado**: Aceptado
- **Contexto**: el frontend del vendedor y del storefront ya esperaba
  `logo_objeto_id`/`logo_url` en la tienda, pero `stores.tiendas` solo guardaba
  nombre, descripción y slug.
- **Decisión**:
  1. Añadir `logo_objeto_id` y `actualizado_en` a `stores.tiendas`.
  2. Exponer `PATCH /api/v1/tiendas/{id}/logo` para vendedor dueño, empresario
     de la empresa y admin/super_admin. `null` elimina el logo.
  3. Validar el objeto contra storage: imagen pública, activa y del tenant de la
     empresa dueña de la tienda.
  4. Devolver `logo_url` derivada en `GET /vendedores/me/tienda`,
     `GET /empresarios/me/tiendas` y `GET /tiendas/{id}`.
- **Consecuencias**:
  - El logo de tienda y el avatar del vendedor son independientes.
  - El binario sigue en storage; stores solo guarda la referencia (R-DB-1).
  - El frontend reutiliza el flujo de subida y solo envía el UUID.

---

## ADR-37: `commissions-service` en stage, fuera de producción

- **Fecha**: 2026-11-03
- **Estado**: Aceptado
- **Contexto**: el portal de empresa consume
  `GET /api/v1/empresarios/me/ventas` y recibe 502 porque
  `commissions-service` no está en el compose de stage (ADR-17/ADR-22). El
  frontend ya está desplegado y la ruta está autorizada en el gateway para el
  rol `empresario`; el gap es de despliegue, no de código. Se necesita validar
  el flujo en stage antes de decidir producción.
- **Decisión**:
  1. Incluir `commissions-service` en `docker-compose.stage.yml` con la imagen
     `ghcr.io/xozan845-ctrl/core-engine-commissions-service:stage`, puerto 3006
     y `OUTBOX_TABLA: commissions.outbox` (ADR-25).
  2. Mantenerlo fuera de `docker-compose.yml` (producción) y mantener
     `market-intelligence-service` fuera de stage y producción; ambos siguen en
     `docker-compose.dev.yml`.
  3. Hacer la readiness dependiente del entorno: el gateway de stage declara
     `ENTORNO: stage` y `/ready` incluye `commissions`; producción usa la lista
     sin `commissions` (ADR-17/ADR-22).
  4. Separar las exclusiones del test de composes: stage excluye solo
     `market-intelligence-service`; producción excluye además
     `commissions-service`.
  5. Verificar la migración `01e_adr25_empresas.sql` en la BD de stage antes de
     desplegar (las migraciones de `infra/db/init` solo corren en volúmenes
     nuevos; en una BD existente se aplican a mano, R-DB-6/R-CD-5).
- **Consecuencias**:
  - Stage valida el portal de empresa y el smoke puede cubrir
    `GET /api/v1/empresarios/me/ventas` con credenciales de empresario (R-CD-12).
  - Producción sigue devolviendo 502 en esa ruta mientras `commissions` esté
    fuera; es el comportamiento esperado, no un incidente.
  - El compose de stage y el de producción dejan de compartir exactamente la
    misma lista de servicios; el test de entrega lo hace explícito.
  - Supersede parcialmente ADR-17/ADR-22 solo para stage; la exclusión de
    producción se mantiene.

---

## ADR-38: Media background de plataforma, empresa y tienda

- **Fecha**: 2026-11-04
- **Estado**: Aceptado
- **Contexto**: el frontend necesita fondos de imagen o video para la
  plataforma, la empresa y la tienda, con metadatos de presentación (poster,
  texto alternativo, overlay y posición). Solo existían logos; storage no
  servía video ni rangos HTTP, y no había configuración global del sitio. El
  contrato funcional está en
  `frontend-ecomerce/frontend-app/docs/backend-media-background.md`.
- **Decisión**:
  1. Compartir un contrato único de campos: `background_objeto_id`,
     `background_media_type`, `background_url`, `background_poster_objeto_id`,
     `background_poster_url`, `background_alt`, `background_overlay`
     (0-100), `background_position` (`center|top|bottom|left|right`) y
     `background_activo`.
  2. El cliente solo envía ids y metadatos. `background_media_type` se deriva
     del `content_type` real del objeto y las URLs se derivan en cada
     respuesta; ninguna URL firmada se persiste ni se devuelve.
  3. Validar cada objeto contra la API interna de storage: mismo tenant,
     `estado = activo`, `publico = true` y MIME
     `image/jpeg|png|webp` o `video/mp4|webm` (el poster solo admite imagen).
     `background_objeto_id: null` limpia el bloque completo; un campo ausente
     no cambia.
  4. Plataforma: tabla singleton `identity.configuracion_plataforma`,
     `GET /api/v1/configuracion/sitio` público y `PATCH` para
     admin/super_admin. Los assets se validan contra `PLATFORM_TENANT_ID`.
  5. Empresa: columnas de fondo en `identity.empresas`, expuestas en
     `EmpresaResponseDto` y actualizables con `PATCH /api/v1/empresas/{id}/perfil`.
  6. Tienda: columnas de fondo en `stores.tiendas`, expuestas en
     `TiendaResponseDto` y actualizables con `PATCH /api/v1/tiendas/{id}/background`.
  7. Storage sirve imagen y video públicos con `Accept-Ranges`, `HEAD`, `206`
     y `416`; el video tiene un límite propio de 100 MiB y SVG sigue
     rechazado.
  8. Migraciones separadas por ámbito: `16_media_background_plataforma.sql`,
     `17_media_background_empresa.sql` y `18_media_background_tienda.sql`.
- **Consecuencias**:
  - Los tres ámbitos comparten normalización, validación y derivación de URLs
    (helper de identity y equivalente en stores), sin duplicar reglas.
  - El gateway autoriza la lectura pública de la configuración y reserva la
    escritura a roles globales; empresa y tienda conservan sus reglas de
    propiedad.
  - El binario permanece en storage y los dominios solo guardan referencias
    (R-DB-1); una caída de storage bloquea la actualización del fondo, no la
    lectura del resto del recurso.
  - El frontend puede precargar el poster y reproducir video por streaming sin
    exponer credenciales de storage.

---

## ADR-39: Personalización visual de tienda

- **Fecha**: 2026-11-04
- **Estado**: Aceptado
- **Contexto**: cada tienda es la identidad pública de su vendedor y el
  storefront se resuelve por URL (`/tienda/:storeId`, ADR-15). Hasta ahora la
  tienda solo tenía nombre, descripción, slug, logo y fondo (ADR-38); no podía
  definir una plantilla, una paleta, tipografía, hero ni metadatos SEO. El
  frontend necesita un diseño por defecto y overrides por tienda sin aceptar
  CSS/HTML/JS libres.
- **Decisión**:
  1. El backend guarda **tokens validados**, no estilos: `plantilla`, `tema`
     (colores, fuente, radio y modo), textos del hero y SEO. El frontend
     traduce los tokens a su sistema de diseño.
  2. Persistencia en `stores.tiendas` (`plantilla`, `tema jsonb`, `hero_*`,
     `seo_*` y `personalizacion_actualizada_en`). El fondo sigue en las
     columnas del ADR-38.
  3. Allowlists cerradas: plantilla (`clasica|minimal|boutique|mercado`),
     fuente (`system|inter|poppins|montserrat|playfair`), modo
     (`claro|oscuro|auto`), colores hexadecimales `#RGB|#RRGGBB|#RRGGBBAA` y
     radio de bordes entero `0..32`.
  4. Actualización parcial: un campo ausente conserva su valor; `tema` se
     mezcla token a token. La respuesta siempre devuelve el tema completo
     resuelto con los valores por defecto.
  5. `PATCH /api/v1/tiendas/{id}/personalizacion` con la misma autorización
     que el logo y el fondo (vendedor dueño, empresario de la empresa o
     admin/super_admin).
  6. `GET /api/v1/tiendas/{id}` (público) devuelve la personalización resuelta
     junto con la tienda y sus ofertas, para que el storefront pinte la
     identidad en una sola llamada.
  7. La imagen SEO se valida contra storage (imagen pública, activa y del
     mismo tenant que la empresa) y su URL se deriva; nunca se acepta del
     cliente. `hero_cta_url` solo admite rutas relativas seguras o HTTPS.
  8. Migración `19_personalizacion_tienda.sql`. Sin cambios de RLS: las
     columnas viven en `stores.tiendas`, que ya tiene lectura pública y
     escritura restringida.
- **Consecuencias**:
  - Una tienda sin configuración devuelve `plantilla: "clasica"` y el tema por
    defecto; el vendedor puede sobrescribir solo lo que quiera.
  - El backend no puede ser vector de inyección de CSS/HTML/JS; el frontend
    mantiene el control del renderizado y la accesibilidad.
  - Quedan fuera de esta fase las secciones ordenables, el contenido
    (sobre nosotros, políticas, redes, anuncio), la herencia
    tienda→empresa→plataforma, las variantes móviles y el borrador/publicado.
  - El contrato es aditivo para el frontend actual (`R-C-7`): los campos
    nuevos son opcionales en el DTO y siempre vienen resueltos en runtime.

---

## ADR-40: Contenido del storefront de tienda

- **Fecha**: 2026-11-04
- **Estado**: Aceptado
- **Contexto**: el ADR-39 resolvió la identidad visual (plantilla, tema, hero y
  SEO), pero la tienda seguía sin estructura de contenido: no se podían
  ordenar secciones ni publicar “sobre nosotros”, políticas, redes o un
  anuncio. El storefront necesita un contrato estable para renderizar sin
  aceptar HTML libre.
- **Decisión**:
  1. `secciones` JSONB con una lista ordenada de tipos permitidos (`hero`,
     `destacados`, `categorias`, `ofertas`, `sobre_nosotros`, `politicas`,
     `contacto`, `redes`). Máximo 12, sin tipos ni órdenes repetidos; una
     lista vacía delega el orden por defecto a la plantilla del frontend.
  2. `sobre_nosotros` (máx. 2000), `politicas` JSONB (`envio`, `devolucion`,
     `privacidad`, máx. 1000 cada una), `redes` JSONB (máx. 6, URL HTTPS) y
     `anuncio_texto` / `anuncio_enlace` / `anuncio_activo` (máx. 120/300).
  3. Actualización parcial: un campo ausente conserva su valor; `secciones` y
     `redes` se reemplazan completas y `null`/`[]` las limpia.
  4. `PATCH /api/v1/tiendas/{id}/contenido` con la misma autorización que el
     logo, el fondo y el tema (vendedor dueño, empresario o admin/super_admin).
  5. `GET /api/v1/tiendas/{id}` devuelve el contenido junto con la tienda y sus
     ofertas; el contrato es aditivo para el frontend actual (R-C-7).
  6. El enlace del anuncio solo admite ruta relativa segura o HTTPS; las redes
     exigen HTTPS. No se aceptan `javascript:`, `data:` ni `//host`.
  7. Migración `20_contenido_tienda.sql`. Sin cambios de RLS: las columnas
     viven en `stores.tiendas`, que ya tiene lectura pública y escritura
     restringida.
- **Consecuencias**:
  - Una tienda sin configuración devuelve listas vacías y textos vacíos; el
    frontend aplica el orden de secciones de su plantilla.
  - El backend no renderiza ni acepta HTML: solo estructura y texto validados.
  - Quedan para una fase posterior la herencia tienda→empresa→plataforma, las
    variantes móviles, el borrador/publicado y el endpoint `tema.css`.

---

## ADR-41: Variante móvil del fondo y CSS del tema

- **Fecha**: 2026-11-04
- **Estado**: Aceptado
- **Contexto**: el ADR-38 definió un fondo único por tienda y el ADR-39 los
  tokens del tema. El storefront necesita un fondo específico para móvil (un
  video horizontal no encuadra en vertical) y una forma barata de aplicar los
  tokens sin duplicarlos en el cliente.
- **Decisión**:
  1. Añadir a `stores.tiendas` la variante móvil del fondo:
     `background_movil_objeto_id`, `background_movil_media_type`,
     `background_movil_poster_objeto_id`, `background_movil_alt` y
     `background_movil_activo`. Reutiliza la validación del ADR-38 (mismo
     tenant, objeto público y activo, imagen o video; poster solo imagen).
  2. `PATCH /api/v1/tiendas/{id}/background` acepta los campos
     `background_movil_*` en la misma actualización parcial. `null` en
     `background_movil_objeto_id` limpia el bloque móvil; si no hay objeto, no
     se puede activar ni poner poster.
  3. `GET /api/v1/tiendas/{id}/tema.css` (público) devuelve
     `text/css` con las variables `--tienda-*` del tema resuelto y
     `color-scheme` (`light`, `dark` o `light dark`). Es una comodidad
     cacheable (`max-age=60`); el frontend puede seguir usando el JSON.
  4. Migración `21_variantes_moviles_tienda.sql`. Sin cambios de RLS: las
     columnas viven en `stores.tiendas`.
- **Consecuencias**:
  - El frontend puede elegir el fondo móvil sin descargar el de escritorio y
    aplicar el tema con un `<link rel="stylesheet">` o inline.
  - La herencia tienda→empresa→plataforma, el borrador/publicado y la
    previsualización quedan como trabajo posterior: requieren un contrato
    entre stores e identity y un modelo de overrides parciales que no se
    resuelve en este PR.

---

## ADR-42: Herencia de tema tienda → empresa → plataforma

- **Fecha**: 2026-11-04
- **Estado**: Aceptado
- **Contexto**: el ADR-39 guardaba en la tienda un tema completo, así que una
  tienda sin personalización no podía heredar el tema de su empresa o de la
  plataforma: cualquier valor por defecto pisaba la capa superior. Se necesita
  distinguir “override explícito” de “heredar” y resolver la cadena sin
  duplicar reglas entre identity y stores.
- **Decisión**:
  1. Mover el contrato del tema (tipos, allowlists, defaults, normalización,
     validación, `resolverPersonalizacion` y `generarTemaCss`) a
     `@core/shared` (`packages/shared/src/tienda/tema.ts`).
  2. Guardar **overrides parciales** en `plantilla_override` y `tema_override`
     (JSONB) en `identity.configuracion_plataforma`, `identity.empresas` y
     `stores.tiendas`. Un valor `null`/`{}` significa heredar.
  3. Resolver en orden `tienda → empresa → plataforma → defaults`, token a
     token. La respuesta expone `plantilla`, `tema` y
     `origen_personalizacion` (`tienda|empresa|plataforma|defecto`).
  4. La tienda resuelve la cadena al leer: `GET /api/v1/tiendas/{id}` incluye
     el tema efectivo. Para ello stores consulta los overrides de identity en
     `GET /internal/empresas/{id}/tema` y
     `GET /internal/configuracion-sitio/tema` (protegidos con
     `x-internal-key`).
  5. Cachear la herencia en stores con TTL de 60 s (R-AR-7) y degradar a
     “sin herencia” si identity no responde (R-RB-4): la tienda conserva sus
     overrides y los defaults.
  6. `PATCH /api/v1/tiendas/{id}/personalizacion`,
     `PATCH /api/v1/empresas/{id}/perfil` y
     `PATCH /api/v1/configuracion/sitio` aceptan `plantilla` y `tema` como
     overrides; `null` los limpia y devuelve el control a la capa superior.
  7. Migración `22_herencia_tema.sql`. Conserva la personalización explícita de
     la Fase 1 copiándola a los overrides de la tienda.
- **Consecuencias**:
  - Una tienda sin overrides hereda el tema de su empresa y, si esta tampoco
    define, el de la plataforma; el diseño por defecto sigue disponible.
  - La respuesta de empresa resuelve su propia capa (empresa ← defaults); la
    cadena completa se materializa en la respuesta de tienda.
  - Identity caído no rompe el storefront: se sirve el tema de la tienda con
    los defaults hasta que vuelva la caché.
  - Sigue prohibido aceptar CSS/HTML/JS libres: la herencia solo mezcla tokens
    validados.

---

## ADR-43: Fondo del panel de IA (extensión de ADR-38)

- **Fecha**: 2026-11-05
- **Estado**: Aceptado
- **Contexto**: el chat de IA global necesita un fondo de imagen o video. El
  contrato de media background de ADR-38 ya resuelve validación, poster,
  overlay, posición y derivación de URLs para plataforma, empresa y tienda; no
  hace falta un recurso nuevo.
- **Decisión**:
  1. Añadir un **segundo bloque** de fondo en la configuración singleton de
     plataforma (`identity.configuracion_plataforma`), prefijado
     `panel_ai_background_*`.
  2. Reutilizar el mismo contrato y las mismas reglas de ADR-38: el cliente
     envía ids y metadatos; el `media_type` se deriva del `content_type` real
     de storage; el poster solo admite imagen; `panel_ai_background_objeto_id:
     null` limpia el bloque completo.
  3. Exponerlo en `GET /api/v1/configuracion/sitio` (público, cacheado 60 s) y
     actualizarlo con el mismo `PATCH` para admin/super_admin.
  4. Migración aditiva e idempotente: `23_configuracion_panel_ai.sql`.
- **Consecuencias**:
  - No hay endpoint ni entidad nueva: el panel de IA reutiliza el branding de
    plataforma y el contrato existente.
  - El frontend consume `panel_ai_background_url`,
    `panel_ai_background_poster_url`, `panel_ai_background_media_type`,
    `panel_ai_background_alt`, `panel_ai_background_overlay`,
    `panel_ai_background_position` y `panel_ai_background_activo`.
  - La personalización se edita desde `/admin/personalizacion`; el chat
    `/ia/chat` solo lo visualiza.
  - Si más adelante se necesita un fondo de panel de IA por empresa o tienda,
    se reutiliza el mismo patrón de bloque prefijado en esas tablas.

---

## Resumen de cumplimiento post-corrección

| Ítem del documento          | Estado  | Nota |
|----------------------------|---------|------|
| RN-01 (margen 0-90)        | ✅      | compatibilidad histórica; ofertas nuevas: ADR-0058 |
| RN-02 (oferta agotada)     | ✅      | consumidor `stock.updated` vivo |
| RN-03 (descuento atómico)  | ✅      | transacción catalog + evento |
| RN-04 (comisión 12 %)      | ✅      | `Money.comision(0.12)` |
| RN-05 (carrito 30 min)     | ✅      | tabla + endpoints + expiración |
| RN-06 (devolución stock)   | ✅      | `stock.reintegrado` + `stock.updated` |
| RN-07 (liquidación 1/15)   | ✅      | `LIQUIDACION_DIAS = [1,15]` |
| RN-08 (histórico precios)  | ✅      | `historico_precios` en catalog y stores |
| Tabla 13 (ciclo orden)     | ✅      | `puedeTransicionar` + handler |
| Tabla 21 (10 endpoints)    | ✅      | + carrito endpoints |
| Tabla 22 (eventos)         | ✅      | nombres exactos; `stock.updated` extendido |
| AD-02 (RabbitMQ + DLQ)     | ✅      | exchanges + colas + DLQ |
| AD-03 (Outbox)             | ✅      | tabla por servicio + poller |
| AD-04 (backoff DLQ)        | ✅      | poller 10s + reinyección |
| 5.3 (métricas + request_id)| ✅      | todos los servicios |
| 5.4 (gateway rate limit)   | ✅      | 429 real + cabeceras |
| 5.7 (errores estructurados)| ✅      | normalizador universal |
| 4.3/RLS (seguridad)        | ✅      | esquemas + políticas nuevas |

---

*Generado tras auditoría 2026-08-09. Todas las correcciones verificadas con `npm run build`, `npm run test`, `npm run lint`.*
