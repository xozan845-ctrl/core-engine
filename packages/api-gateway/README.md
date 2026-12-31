# api-gateway · borde único de Core Engine

El **API Gateway** es el único punto de entrada HTTP de la plataforma. Publica
el puerto `8080` al host, valida el JWT de acceso, aplica la tabla de políticas
por ruta y rol, inyecta el contexto de identidad y enruta la petición al
microservicio dueño del recurso dentro de la red Docker `core-engine`.

Es un crate Rust autónomo (`axum` + `tokio` + `reqwest` + `jsonwebtoken`), sin
dependencia del antiguo `packages/shared` de TypeScript. La decisión de
reescritura y sus invariantes están en
[ADR-0015](../../docs/adr/0015-api-gateway-en-rust.md); las reglas de borde en
[`docs/rules/gateway/`](../../docs/rules/gateway/).

> **Regla mental:** el gateway **autentica, filtra por rol en el borde y
> enruta**. Es una primera barrera perimetral, **no** la autorización de
> negocio: no conoce reglas de negocio, no consulta la base de datos y no aplica
> gating de permisos/capacidades ni pertenencia; eso vive en cada microservicio
> (`CapabilityGuard`, guards de rol finos, RLS) y en `identity-service`.

---

## 1. Ficha técnica

| Campo | Valor |
|---|---|
| Crate | `api-gateway` (`packages/api-gateway`) |
| Runtime | Rust 1.94.1 (workspace virtual, imagen base `rust:1.94.1-bookworm@sha256:…`) |
| Framework HTTP | `axum` 0.8 |
| Cliente upstream | `reqwest` 0.12 (rustls, streaming) |
| JWT | `jsonwebtoken` 12, HS256 |
| Puerto real en despliegue | `8080` (`PORT=8080` en compose/stage/prod, `EXPOSE 8080`, `service.json`); si `PORT` no se define, el binario cae a la constante `PUERTO_GATEWAY=3000` |
| Único puerto publicado al host | Sí (`8080:8080`; en stage/prod solo loopback `127.0.0.1:8080:8080`) |
| Esquema de BD | Ninguno: el gateway es *stateless* |
| Outbox / RabbitMQ | No participa |
| Readiness | Agrega en paralelo `GET /ready` profundo (DB + RabbitMQ + versión de esquema) de los 14 servicios downstream (15 servicios desplegables incluyendo el gateway) en producción y stage; `deploy.yml` espera `/ready` en prod (ADR-0082) |
| Documentación | `/docs` autocontenida (CSS, JS y OpenAPI incrustados con nonce CSP, sin CDN ni subpeticiones), `/docs/assets/docs.css`, `/docs/assets/docs.js`, `/docs-json`, `/docs-yaml` (privadas fuera de dev) |
| Métricas | `/metrics` (formato Prometheus) |
| Apagado | Ordenado ante `SIGINT` / `SIGTERM` |

### Variables de entorno

| Variable | Obligatoria | Default | Uso |
|---|---|---|---|
| `PORT` | No | `8080` en compose/stage/prod; `3000` (`PUERTO_GATEWAY`) si falta | Puerto de escucha |
| `SERVICIO` | No | `api-gateway` | Etiqueta `servicio` en métricas y logs |
| `JWT_SECRET` | **Sí en producción** (`NODE_ENV=production`) | `dev_secret` en dev | Firma/validación HS256 y clave heredada para tokens sin `kid` |
| `JWT_KEYS` | No | — | JSON `{kid: secreto}` con las claves aceptadas para rotación |
| `JWT_ACTIVE_KID` | Sí si hay `JWT_KEYS` | — | `kid` de la clave activa; debe existir en `JWT_KEYS` |
| `NODE_ENV` | No | — | `production` activa el *fail-fast* de `JWT_SECRET` |
| `ENTORNO` | No | vacío | `stage`/`staging` o producción seleccionan la lista de readiness; hoy ambas son la misma lista de 14 servicios downstream (15 servicios desplegables con el gateway, ADR-0060) |
| `INTERNAL_API_KEY` | Recomendada | — | Clave solo del gateway para `/ready`, `/metrics`, `/docs`, `/docs-json`, `/docs-yaml` y `/docs/assets/*` cuando el diagnóstico no es público; no se comparte con microservicios |
| `CORS_ORIGINS` | No | vacío | Lista separada por comas; sin coincidencia no se emite CORS |
| `DIAGNOSTICOS_PUBLICOS` | No | `false` | `true` abre `/docs`, `/docs-json`, `/docs-yaml`, `/metrics` sin clave (solo dev) |
| `READY_PUBLIC` | No | `false` | `true` abre `/ready` sin clave (solo dev/CI) |
| `PROXY_UPSTREAM_TIMEOUT_MS` | No | `30000` | Timeout por defecto de la llamada al servicio destino |
| `PROXY_UPSTREAM_TIMEOUTS_MS` | No | — | JSON `{destino: ms}` con overrides de timeout; un destino desconocido o un valor cero falla al arrancar |
| `PROXY_RETRIES` | No | `1` | Reintentos para métodos idempotentes ante fallo de conexión (`0`–`3`) |
| `BODY_TIMEOUT_MS` | No | `15000` | Timeout para leer el cuerpo de la petición antes de responder `408 SOLICITUD_TIMEOUT` (`1`–`600000`) |
| `MAX_BODY_BYTES` | No | `2097152` | Tamaño máximo del cuerpo en bytes, validado por `Content-Length` y durante el streaming con `http_body_util::Limited` (`1`–`104857600`); excederlo responde `413 HTTP_413` sin bufferizar todo |
| `CIRCUIT_BREAKER_ENABLED` | No | `true` | `false` desactiva el circuit breaker (interruptor de emergencia) |
| `CIRCUIT_BREAKER_FAILURES` | No | `5` | Fallos de transporte consecutivos para abrir un destino (`1`–`100`) |
| `CIRCUIT_BREAKER_COOLDOWN_MS` | No | `30000` | Ventana abierta antes de permitir una sonda semiabierta |
| `RATE_LIMIT_WINDOW_SEC` | No | `60` | Ventana fija del rate limit en segundos (`1`–`86400`) |
| `RATE_LIMIT_GLOBAL` | No | `300` | Límite por IP del cubo global (`1`–`1000000`) |
| `RATE_LIMIT_LOGIN` | No | `10` | Límite por IP de login/token |
| `RATE_LIMIT_ONBOARDING` | No | `10` | Límite por IP de `POST /api/v2/onboarding` |
| `RATE_LIMIT_READY` | No | `10` | Límite por IP de `/ready` |
| `RATE_LIMIT_REGISTRO` | No | `5` | Límite por IP de `POST /api/v2/auth/registro` |
| `RATE_LIMIT_RESTABLECER` | No | `5` | Límite por IP de `POST /api/v2/auth/restablecer-contrasena` |
| `RATE_LIMIT_RESTABLECER_CONFIRMAR` | No | `5` | Límite por IP de `POST /api/v2/auth/restablecer-contrasena/confirmar` |
| `RATE_LIMIT_VERIFICAR_CORREO` | No | `5` | Límite por IP de `POST /api/v2/auth/verificar-correo` |
| `RATE_LIMIT_REENVIAR_VERIFICACION` | No | `5` | Límite por IP de `POST /api/v2/auth/reenviar-verificacion` |
| `RATE_LIMIT_USUARIO` | No | `300` | Límite post-auth por `x-user-id` (`sub` del JWT/API key) |
| `READY_CACHE_MS` | No | `5000` | TTL de la caché del resultado de `/ready` |
| `READY_PROBE_TIMEOUT_MS` | No | `1500` | Timeout por sonda del fan-out de `/ready` (`100`–`10000`) |
| `GATEWAY_REPLICAS` | No | `1` | Réplicas del gateway; si es `> 1` exige `REDIS_URL` al arrancar |
| `REDIS_URL` | Sí si `GATEWAY_REPLICAS > 1` | — | Redis compartido (`redis://:password@redis:6379/0`) para rate limit y circuit breaker entre réplicas (ADR-0082) |
| `IDENTITY_SERVICE_URL` | No | `http://identity-service:3001` | Destino |
| `ITEM_SERVICE_URL` | No | `http://item-service:3015` | Destino |
| `INVENTORY_SERVICE_URL` | No | `http://inventory-service:3013` | Destino |
| `PRICING_SERVICE_URL` | No | `http://pricing-service:3014` | Destino |
| `STORES_SERVICE_URL` | No | `http://stores-service:3003` | Destino |
| `ORDERS_SERVICE_URL` | No | `http://orders-service:3004` | Destino |
| `LOGISTICS_SERVICE_URL` | No | `http://logistics-service:3005` | Destino |
| `COMMISSIONS_SERVICE_URL` | No | `http://commissions-service:3006` | Destino |
| `FINANCE_SERVICE_URL` | No | `http://finance-service:3007` | Destino |
| `FIELD_SERVICE_URL` | No | `http://field-service:3008` | Destino |
| `INTELLIGENCE_SERVICE_URL` | No | `http://market-intelligence-service:3009` | Destino |
| `STORAGE_SERVICE_URL` | No | `http://storage-service:3010` | Destino |
| `ANALYTICS_SERVICE_URL` | No | `http://analytics-service:3016` | Destino de `/api/v2/analytics/*` |
| `NOTIFICATIONS_SERVICE_URL` | No | `http://notifications-service:3012` | Destino de `/api/v2/notifications/*` y `/api/v2/admin/notifications/*` |

La plataforma tiene **15 servicios desplegables**: el `api-gateway` y 14
servicios downstream. El gateway enruta a los 14 servicios downstream,
incluidos `analytics-service` y `notifications-service` (ver §5), y la
readiness agregada consulta el `/ready` de esos mismos 14 servicios. Las URLs
sin esquema o con `/` final se normalizan (`trim_end_matches('/')`).

---

## 2. Ciclo de vida de una petición

```
Cliente
  │
  ▼
axum (fallback → pasarela)
  │
  ├─ 0. ruta_valida → 400 RUTA_INVALIDA (antes de política/destino)
  ├─ 1. OPTIONS → 204 + CORS + cabeceras de seguridad (sin tocar auth)
  ├─ 2. diagnostics::autorizado → /health siempre; /ready, /metrics y /docs*
  │      según flags/clave interna; el resto pasa
  ├─ 3. Rate limit por IP (excepto media pública)
  │      global 300/min · login/token 10/min · onboarding 10/min ·
  │      auth sensible 5/min · /ready 10/min
  │      cabeceras x-ratelimit-limit/remaining en la respuesta permitida
  ├─ 4. x-request-id (valida ASCII imprimible ≤128 o genera UUID v4)
  ├─ 5. proxy::reenviar
  │      a. encontrar_politica(ruta, método)   ← deny-by-default
  │      b. aplicar_auth(JWT, roles)           → 401 / 403
  │      c. límite post-auth por usuario       → 429 (no consume en 401/403)
  │      d. encontrar_destino(ruta, método)    → 404 si no hay patrón
  │      e. lee el cuerpo con timeout y límite durante el streaming (excepto GET/HEAD/OPTIONS)
  │      f. construye cabeceras limpias (no reenvía las del cliente)
  │      g. circuit breaker del destino → 503 si está abierto
  │      h. reqwest con timeout por destino, retry idempotente y streaming
  ├─ 6. métricas + x-request-id + CORS + hardening + access log en la respuesta
  ▼
Microservicio destino
```

### Orden exacto del middleware de borde (`http::borde`)

1. Validación de ruta: segmentos `.`/`..` (incluidos `%2e`/`%2E` y
   `%2e%2e`/`%2E%2E`), `%2f`/`%2F`, `%5c`/`%5C`, `//` y `\` responden
   `400 RUTA_INVALIDA` antes de política o destino.
2. `OPTIONS` responde `204` inmediatamente con CORS/hardening.
3. `diagnostics::autorizado` puede ocultar rutas de diagnóstico con `404`
   (no `403`) para no revelar su existencia.
4. Rate limit en memoria por IP y cubo (incluido `onboarding` y los cubos de
   correo/registro); las respuestas permitidas exponen `x-ratelimit-limit` y
   `x-ratelimit-remaining`; al exceder devuelve `429` + `Retry-After` +
   `x-ratelimit-limit` + `x-ratelimit-remaining: 0` y suma
   `core_engine_gateway_rate_limit_rejected_total{cubo}`.
5. Correlación: `x-request-id` válido (ASCII imprimible ≤128) se propaga; si
   falta o es inválido se genera UUID v4.
6. Proxy, autenticación y límite post-auth por usuario.
7. Cierre único con métricas, `x-request-id`, CORS, hardening, CSP específica
   para `/docs` (nonce por respuesta) y assets y access log.

### Validación de entrada en el borde

- La ruta se valida antes de evaluar política, autenticación o destino. Se
  rechazan con `400 RUTA_INVALIDA` los segmentos `.` y `..` (incluidos
  `%2e`/`%2E` y `%2e%2e`/`%2E%2E`), `%2f`/`%2F`, `%5c`/`%5C`, `//` y `\`. El
  percent-encoding legítimo (`%20`, `%C3%A9`, `%2D`, etc.) se conserva sin
  decodificar; `archivo%2Ehtml` sigue siendo válido porque el segmento completo
  no es `.` ni `..`.
- `x-request-id` entrante solo se acepta si es ASCII imprimible (`0x20`–`0x7E`)
  de hasta 128 bytes; si falta o es inválido se genera un UUID v4.
- Para métodos con cuerpo, la lectura tiene timeout `BODY_TIMEOUT_MS`
  (`408 SOLICITUD_TIMEOUT` si se agota) y un error de lectura responde
  `400 SOLICITUD_INVALIDA`. El límite `MAX_BODY_BYTES` se comprueba primero
  contra `Content-Length` y luego se aplica durante el stream con
  `http_body_util::Limited`: al superar el límite se corta la lectura y
  responde `413 HTTP_413` sin bufferizar el resto del cuerpo.
- Los claims de identidad no ASCII o de control se codifican en
  percent-encoding al construir las cabeceras internas hacia el upstream; no
  se omiten en silencio.

---

## 3. Autenticación y contexto inyectado

### Token esperado

- Firma **HS256** con `JWT_SECRET` compartido con `identity-service`. Si el
  token trae `kid`, el secreto se resuelve en `JWT_KEYS`; un `kid` desconocido
  se rechaza con `401`. Los tokens sin `kid` siguen validándose con
  `JWT_SECRET` durante la transición de rotación.
- Debe tener `tipo = "access"`; un refresh token se rechaza con `401`
  (`NO_AUTORIZADO`).
- `exp` se valida siempre (`Validation::validate_exp = true`).
- No se valida `aud` ni `iss` ni se endurece el `leeway`; el contrato es el
  payload de `identity`. Incorporar esos controles exige coordinación previa
  con `identity` (ADR-0055) para no rechazar tokens vigentes; JWKS/RS256/EdDSA
  solo entran cuando exista ese emisor/trigger acordado.
- Los tokens emitidos por una API key llevan `scopes`: el gateway exige rol
  permitido y scope de la ruta+método (`packages/api-scopes`) y propaga
  `x-user-scopes` firmado. Sin scope responde `403 SCOPE_INSUFICIENTE`
  (ADR-0083, R-GW-10).

### Claims leídos (`TokenPayload`)

| Claim | Tipo | Se propaga como |
|---|---|---|
| `sub` | UUID | `x-user-id` |
| `email` | string | `x-user-email` |
| `rol` | string | `x-user-rol` |
| `nombre` | string? | `x-user-nombre` |
| `tenant_id` | UUID? | `x-tenant` |
| `personal_id` | UUID? | `x-user-personal` |
| `rol_empresa_id` | UUID? | `x-user-rol-empresa` |
| `negocio_id` | UUID? | `x-negocio` |
| `scopes` | string[]? | `x-user-scopes` (solo API keys; el gateway exige scope por ruta+método) |
| `permisos` | string[] | `x-user-permisos` (separados por coma) |
| `tipo` | `access` | No se propaga |

### Anti-spoofing

El gateway **no copia** las cabeceras entrantes: construye un `HeaderMap` nuevo
con `x-request-id`, `Content-Type`, `Accept`, `Range` (solo media),
`Idempotency-Key` y las cabeceras derivadas del JWT. Cualquier `x-user-*`,
`x-tenant`, `x-negocio`, `x-internal-key` enviada por el cliente se descarta.
Esto implementa R-GW-3.

### Rutas públicas y deny-by-default

- Una política con `roles: None` es pública (p. ej. login, registro,
  catálogo público de tienda, media pública).
- Si la ruta no coincide con ninguna política, se aplica la última regla
  `^/api/v2/` con lista de roles vacía: exige token válido pero **ningún rol
  alcanza**, por lo que responde `403`.
- Si el método no coincide, tampoco se relaja la política: cae en
  deny-by-default. Ejemplo: `GET /api/v2/auth/login` no es pública.

---

## 4. Roles reconocidos

`super_admin`, `admin`, `empresario`, `vendedor`, `comprador`, `logistica`,
`coordinador`, `supervisor`, `operativo`.

La autorización fina por negocio, permisos JSON, puesto o asignación **no** se
resuelve aquí: el gateway solo comprueba el rol global del JWT. Los servicios
(`identity`, `orders`, etc.) validan `negocio_id`, permisos y capacidades.

---

## 5. Tabla de enrutamiento (prefijo → servicio)

Las reglas se evalúan **en orden**; gana la primera coincidencia de ruta y
método.

| Servicio | Patrones | Métodos |
|---|---|---|
| `identity` | `/api/v2/auth/*` | `*` |
| | `/api/v2/usuarios/*` | `*` |
| | `/api/v2/empresas/*` | `*` |
| | `/api/v2/incorporaciones/*` | `*` |
| | `/api/v2/packs/*` | `GET`, `POST` |
| | `/api/v2/configuracion/*` | `*` |
| `storage` | `/api/v2/storage/*`, `/api/v2/admin/storage/*` | `*` |
| `inventory` | `/api/v2/admin/inventario/*`, `/api/v2/admin/ubicaciones/*`, `/api/v2/catalog/inventario/*`, `/api/v2/catalog/configuracion-inventario` | `*` |
| `pricing` | `/api/v2/catalog/listas-precio/*`, `/api/v2/catalog/items/:id/{precio,escalas,tarifas,cotizacion}/*`, `/api/v2/catalog/promociones/*` | `*` |
| `item` | `/api/v2/catalog/*` (resto) | `*` |
| `stores` | `/api/v2/vendedores/{productos,tienda,me/ofertas,me/tienda}`, `/api/v2/empresarios/me/tiendas`, `/api/v2/tiendas/*` | `*` / `GET` |
| `logistics` | `PATCH|POST /api/v2/orders/:id/estado`, `/api/v2/admin/envios*`, `/api/v2/empresarios/me/envios*`, `PATCH /api/v2/envios/:id/estado` | según patrón |
| `orders` | `/api/v2/orders/*`, `/api/v2/carrito/*` | `*` (salvo `orders/:id/estado`, que ya capturó logistics) |
| `commissions` | `/api/v2/vendedores/me/{ventas,liquidaciones}`, `/api/v2/empresarios/me/{liquidaciones,ventas}`, `/api/v2/admin/reportes*`, `/api/v2/admin/liquidaciones*` | `*` |
| `finance` | `/api/v2/finanzas/*`, `/api/v2/comercio/*`, `/api/v2/vendedores/me/fiscal` | `*` |
| `field` | `/api/v2/field/*` | `*` |
| `intelligence` | `/api/v2/inteligencia/*` | `*` |
| `analytics` | `/api/v2/analytics/*` | `*` |
| `notifications` | `/api/v2/notifications/*`, `/api/v2/admin/notifications/*` | `*` |

### Rutas propias del gateway (no proxificadas)

| Ruta | Método | Acceso |
|---|---|---|
| `/health` | GET | Siempre público |
| `/version` | GET | Siempre público (solo tag de versión) |
| `/ready` | GET | `READY_PUBLIC=true` o `x-internal-key` |
| `/metrics` | GET | `DIAGNOSTICOS_PUBLICOS=true` o clave |
| `/docs` | GET | idem; página autocontenida con CSS/JS/OpenAPI incrustados y CSP con nonce |
| `/docs/assets/docs.css` | GET | idem; asset CSS embebido (`include_str!`) |
| `/docs/assets/docs.js` | GET | idem; asset JS embebido (`include_str!`) |
| `/docs-json` | GET | idem (sirve `docs/api/core-engine.openapi.json`) |
| `/docs-yaml` | GET | idem (mismo JSON con `application/yaml`) |

**Decisión sobre `/docs` protegido (ADR-0015):** la página `/docs` es una
respuesta autocontenida: incrusta su CSS, su JS y el contrato OpenAPI en el
mismo HTML y fija una CSP con un nonce por respuesta. Así el flujo completo de
lectura funciona con una única petición autenticada con `x-internal-key` (o en
`DIAGNOSTICOS_PUBLICOS=true` para dev), sin que el navegador tenga que pedir
`/docs/assets/*` ni `/docs-json` sin cabecera. Los endpoints `/docs/assets/*`,
`/docs-json` y `/docs-yaml` siguen existiendo y protegidos para consumo
programático con `x-internal-key`. Se descartó hacer públicos los assets o el
JSON porque debilitaría el cierre de diagnóstico de ADR-0005; documentar
`solo-dev` tampoco cubría el uso con clave en staging/producción.

Cualquier otra ruta fuera de `/api/v2/` responde `404 NO_ENCONTRADO`.

---

## 6. Políticas destacadas (resumen funcional)

La tabla completa vive en `src/policy.rs` y se evalúa **por especificidad**:
cuando varias políticas coinciden con ruta+método gana la de mayor cantidad de
literal de ruta (el orden solo desempata), nunca la primera coincidencia. Así
una regla específica no queda sombreada por una general. La prueba
`tests/matriz_roles.rs` detecta políticas inalcanzables, contrasta la matriz de
roles del gateway con las constantes `ROLES_*` de los servicios y documenta las
excepciones delegadas (permisos/capacidades que valida el microservicio). Las
familias más relevantes:

| Recurso | Roles |
|---|---|
| `POST /auth/{registro,login,refresh,token,restablecer-contrasena*}` | Público |
| `GET /configuracion/sitio`, `GET /tiendas/:id`, `GET /tiendas/:id/tema.css` | Público |
| `GET /incorporaciones/:token`, `POST /incorporaciones/:token/aceptar` | Público |
| `GET /storage/public/objetos/:id` | Público |
| `POST /empresas` | `empresario` |
| `GET/POST /packs*` | `super_admin`, `admin` (GET también `empresario`) |
| `PATCH /empresas/:id/{perfil,tipo,slug,vendedores}` | `empresario` (+admin donde aplica) |
| `GET/PATCH /empresas/:id/negocios/:n/capacidades` | Todos los roles globales (autorización fina en `identity`) |
| `* /catalog/items*`, precios, inventario | `super_admin`, `platform_admin`, `empresario` (base; el personal operativo con permisos `catalogo.*` llega al servicio, que valida el permiso; subrutas de precio/escalas/tarifas/cotización exigen la base) |
| `POST /orders`, `GET /orders`, carrito, cotización aceptar/rechazar | `comprador` |
| `GET /orders/{admin/todas,empresa,…}` | `admin`/`empresario` según ruta |
| `PATCH /orders/:id/estado` | `super_admin`, `empresario`, `admin`, `logistica` |
| `* /finanzas/*` | `super_admin`, `admin` |
| `* /comercio/*` | `super_admin`, `platform_admin`, `empresario`, `vendedor` (`ROLES_COMERCIO` de finance) |
| `* /field/*` | Roles operativos y de administración |
| `GET /inteligencia/*` | `super_admin`, `admin` (variantes `/me` para `vendedor`) |
| `* /api-keys` | `super_admin`, `admin`, `empresario` |
| `* /api/v2/*` no declarada | Deny-by-default |

---

## 7. Rate limiting

Ventana fija configurable (`RATE_LIMIT_WINDOW_SEC`, 60 s por defecto) y clave
`<cubo>:<sujeto>`. Con `REDIS_URL` el contador es atómico y compartido entre
réplicas (script Lua); sin Redis (una réplica/tests) vive en memoria por
proceso. Todos los límites se leen de variables de entorno y un valor inválido
impide el arranque (`fail-fast`).

| Cubo | Límite por defecto | Rutas |
|---|---|---|
| `global` | 300 req/min | Todo el tráfico restante por IP |
| `login` | 10 req/min | `POST /api/v2/auth/login`, `POST /api/v2/auth/token` |
| `onboarding` | 10 req/min | `POST /api/v2/onboarding` |
| `ready` | 10 req/min | `/ready` |
| `registro` | 5 req/min | `POST /api/v2/auth/registro` |
| `restablecer` | 5 req/min | `POST /api/v2/auth/restablecer-contrasena` |
| `restablecer-confirmar` | 5 req/min | `POST /api/v2/auth/restablecer-contrasena/confirmar` |
| `verificar-correo` | 5 req/min | `POST /api/v2/auth/verificar-correo` |
| `reenviar-verificacion` | 5 req/min | `POST /api/v2/auth/reenviar-verificacion` |
| `usuario` | 300 req/min | Post-auth por `x-user-id` (`sub` del JWT; cubre API keys intercambiadas por JWT, R-GW-8) |

- **Requisito de borde para la IP:** el límite pre-auth usa como sujeto la IP
  resuelta por `ip_de`. Solo si `TRUST_FORWARDED_FOR=true` se lee `X-Real-IP`
  (preferida) o el primer valor de `X-Forwarded-For`; el proxy/balanceador de
  borde debe **sobrescribir o sanear** esas cabeceras y no reenviar valores
  aportados por el cliente, porque de lo contrario se podrían falsificar para
  evadir el límite. Con `TRUST_FORWARDED_FOR=false` (por defecto en local) se
  ignora `X-Forwarded-For`/`X-Real-IP` y se usa un único sujeto `"directo"`.
- La IP de sesión reenviada al upstream como `X-Client-IP` sigue la misma regla
  de confianza (`TRUST_FORWARDED_FOR=true`), prefiriendo `X-Real-IP` y luego
  `X-Forwarded-For`.
- El límite **post-auth** se consume en `proxy` después de validar el JWT y la
  política de rol, con la clave `usuario:<x-user-id>` (`sub` del token). Las
  respuestas `401`/`403` no consumen este cubo. La media pública
  (`GET/HEAD /api/v2/storage/public/objetos/:id`) no consume cuota.
- **Cota de memoria:** el mapa mantiene como máximo 10 000 ventanas; al llenarse
  purga las vencidas y, si siguen llenas, expulsa solo la ventana más antigua
  (nunca hace `clear()` global ni reinicia las vigentes).
- Las respuestas permitidas (incluidas las `2xx` proxificadas) devuelven
  `x-ratelimit-limit` y `x-ratelimit-remaining` con el cupo del cubo de borde;
  las cabeceras no se inyectan en la petición al upstream.
- Cada rechazo incrementa `core_engine_gateway_rate_limit_rejected_total{cubo}`.
- Con `REDIS_URL` las réplicas comparten ventanas y contadores; si Redis falla
  temporalmente se registra un warning y se degrada al contador local para no
  perder protección. Con `GATEWAY_REPLICAS > 1` el arranque falla si falta
  `REDIS_URL`; con una sola réplica el estado local es válido.
- Respuesta al exceder: `429 DEMASIADAS_PETICIONES` con
  `detalles: {limite, ventana_seg, reintente_en_seg}`, `Retry-After`,
  `x-ratelimit-limit`, `x-ratelimit-remaining: 0` y `x-request-id`.

---

## 8. CORS, cabeceras y compresión

- CORS solo se emite si el `Origin` coincide **exactamente** con un elemento de
  `CORS_ORIGINS`. No hay comodines.
- Métodos permitidos: `GET, POST, PATCH, PUT, DELETE, OPTIONS`.
- Cabeceras permitidas: `Content-Type, Authorization, x-request-id,
  Idempotency-Key`.
- Expuestas: `x-request-id, Idempotency-Replayed`.
- `Vary: Origin`.
- Cabeceras de hardening aplicadas a toda respuesta (incluidas las proxificadas):
  `x-content-type-options`, `x-frame-options: DENY`,
  `referrer-policy: no-referrer`, CSP `default-src 'none'`,
  HSTS (`max-age=31536000; includeSubDomains`),
  `permissions-policy`, COOP, COEP `require-corp`, CORP `same-site`,
  `x-permitted-cross-domain-policies: none`.

---

## 9. Proxy: detalles de transporte

- Solo se lee el cuerpo en métodos con cuerpo; `GET/HEAD/OPTIONS` viajan sin
  cuerpo. La lectura usa `http_body_util::Limited` con `MAX_BODY_BYTES` para
  cortar durante el stream y no bufferizar cuerpos que exceden el límite.
- Los redirects **no** se siguen (`Policy::none`): el `3xx` del servicio llega
  al cliente (necesario para los `301` de slugs históricos).
- La respuesta se devuelve en **streaming** (`Body::from_stream`), sin cargarla
  en memoria.
- Se eliminan cabeceras hop-by-hop antes de reenviar la respuesta:
  `connection`, `keep-alive`, `transfer-encoding`, `upgrade`,
  `proxy-authenticate`, `proxy-authorization`, `te`, `trailer`.
- `Content-Type`/`Accept` se fijan a JSON salvo media pública, donde se usa
  `application/octet-stream` / `image/*,video/*`.
- Solo se reenvía `Range` en media pública (soporte de vídeo/imagen parcial).
- Timeout de upstream: `PROXY_UPSTREAM_TIMEOUT_MS` (30 s por defecto) con
  overrides por destino en `PROXY_UPSTREAM_TIMEOUTS_MS`
  (`{"identity":5000,"orders":10000}`). Al expirar: `504 DESTINO_TIMEOUT` con
  `{servicio, timeout_ms}`. Cualquier otro error de red: `502
  DESTINO_NO_DISPONIBLE` con `{servicio}`.
- **Circuit breaker por destino** (ADR-0056) con estado compartido en Redis
  cuando `REDIS_URL` está configurado (ADR-0082); sin Redis usa memoria local. Cerrado → abierto tras
  `CIRCUIT_BREAKER_FAILURES` fallos de transporte/timeout consecutivos; abierto
  rechaza en caliente con `503 CIRCUITO_ABIERTO` + `Retry-After` durante
  `CIRCUIT_BREAKER_COOLDOWN_MS`; después permite una sonda y se cierra si
  responde. Una respuesta HTTP (incluso `5xx`) cuenta como destino alcanzable.
  `CIRCUIT_BREAKER_ENABLED=false` lo desactiva.
- **Reintento idempotente:** solo `GET`, `HEAD`, `OPTIONS`, `PUT` y `DELETE`,
  solo ante error de conexión/envío y solo `PROXY_RETRIES` veces (1 por
  defecto, máximo 3, espera de 25 ms). Los timeouts y `POST`/`PATCH` no se
  reintentan.

---

## 10. Errores

Formato único (R-GW-6/R-C-8):

```json
{ "codigo": "NO_AUTORIZADO", "mensaje": "Se requiere un token JWT valido." }
```

Con detalles opcionales:

```json
{
  "codigo": "DEMASIADAS_PETICIONES",
  "mensaje": "Se excedio el limite de peticiones; intente de nuevo en unos segundos.",
  "detalles": { "limite": 300, "ventana_seg": 60, "reintente_en_seg": 42 }
}
```

| Código | HTTP | Cuándo |
|---|---|---|
| `SOLICITUD_INVALIDA` | 400 | Error al leer el cuerpo de la petición |
| `RUTA_INVALIDA` | 400 | Ruta con segmentos `.`/`..` (incluidos `%2e`/`%2E`), separadores codificados (`%2f`/`%5c`), `//` o `\` |
| `NO_AUTORIZADO` | 401 | Sin token, token inválido/expirado o refresh usado como acceso |
| `ACCESO_DENEGADO` | 403 | Rol sin permiso o ruta deny-by-default |
| `NO_ENCONTRADO` | 404 | Ruta fuera de `/api/v2`, sin destino o diagnóstico oculto |
| `SOLICITUD_TIMEOUT` | 408 | La lectura del cuerpo superó `BODY_TIMEOUT_MS` |
| `DEMASIADAS_PETICIONES` | 429 | Rate limit |
| `HTTP_413` | 413 | Cuerpo demasiado grande al leerlo en streaming (`MAX_BODY_BYTES`) |
| `CIRCUITO_ABIERTO` | 503 | Circuit breaker abierto; incluye `Retry-After` |
| `DESTINO_TIMEOUT` | 504 | Upstream sin respuesta en el timeout del destino |
| `DESTINO_NO_DISPONIBLE` | 502 | Error de conexión con upstream |
| `ERROR_INTERNO` | 500 | Fallo no clasificado |

Los errores de los microservicios **se reenvían sin transformar** (código,
cuerpo y status), de modo que el contrato de dominio se mantiene.

---

## 11. Readiness agregada

`GET /ready` consulta **en paralelo** (`futures_util::future::join_all`) el
`GET <url-del-destino>/ready` de los servicios downstream, reutilizando el
`reqwest::Client` de `AppState`, con timeout configurable (`READY_PROBE_TIMEOUT_MS`,
**1500 ms** por defecto) por servicio. Cada servicio expone readiness profundo
(DB + RabbitMQ + `schema_version`); el gateway devuelve `503` si cualquiera no
está listo y `deploy.yml` espera `/ready` también en producción. La
lista y las URLs se derivan de `proxy::destinos(config)` (sin una segunda lista
hardcodeada) y el resultado se cachea `READY_CACHE_MS`. Las peticiones
concurrentes que llegan con la caché vencida se serializan con un lock
*single-flight*: solo una ejecuta el fan-out y las demás esperan y reutilizan el
resultado cacheado. Cada evaluación registra un log JSON `READINESS` con
`status`, `duracion_ms` y cantidad de servicios.

- La plataforma tiene **15 servicios desplegables**: el `api-gateway` y 14
  servicios downstream (`identity`, `item`, `inventory`, `pricing`, `stores`,
  `orders`, `logistics`, `commissions`, `finance`, `field`, `storage`,
  `analytics`, `market-intelligence`, `notifications`). La readiness consulta
  esos 14 servicios downstream; nunca se consulta a sí misma ni usa `/health`
  como readiness.
- Producción y stage comparten hoy la misma lista de 14 servicios.
- `commissions` se consulta desde ADR-0053, que lo incorpora a producción.
- `scheduling-service` fue retirado en ADR-0060.
- `200` si todos responden `2xx`; `503` + `status: "degraded"` si alguno falla.
- El cuerpo es `{status, servicios: {nombre: "ok"|"error:500"|"caido"}}`.

> Al lanzarse en paralelo, la primera evaluación tarda como máximo ~1500 ms más
> el overhead, no `n × 1500 ms`; la caché evita repetir el fan-out en cada
> sonda mientras `READY_CACHE_MS` siga vigente.

---

## 12. Observabilidad

### Métricas Prometheus

| Métrica | Tipo | Etiquetas |
|---|---|---|
| `core_engine_http_requests_total` | counter | `estado`, `metodo`, `ruta`, `servicio` |
| `core_engine_http_server_errors_total` | counter | idem (5xx) |
| `core_engine_http_relevant_client_errors_total` | counter | idem (401, 403, 409) |
| `core_engine_http_request_duration_seconds` | histogram | idem + `le` |
| `core_engine_gateway_circuit_breaker_state` | gauge | `destino` (`0` cerrado, `1` abierto, `2` semiabierto) |
| `core_engine_gateway_circuit_breaker_open_total` | counter | — |
| `core_engine_gateway_circuit_breaker_rejected_total` | counter | — |
| `core_engine_gateway_rate_limit_rejected_total` | counter | `cubo` |
| `core_engine_gateway_upstream_retries_total` | counter | — |

Buckets: `0.05, 0.1, 0.2, 0.4, 0.8, 1.6, 3.2` segundos.

La alerta `GatewayCircuitoAbierto` (2 min) se dispara cuando el gauge de estado
de cualquier destino vale `1`; el runbook es el de observabilidad.

La etiqueta `ruta` se deriva del patrón de política/destino (`/api/v2/orders/:id/estado`)
para mantener baja cardinalidad; los fallbacks fijos son `/no-encontrado` y
`/no-autorizado`, y el registro agrupa en `/otro` cualquier excedente sobre 256
rutas distintas. Las rutas propias (`/health`, `/ready`, `/docs`, etc.) conservan
su nombre literal. Los contadores/gauges de negocio deben llamarse
`core_engine_<subsistema>_<nombre>_total` o
`core_engine_<subsistema>_<nombre>_<unidad>`; el registro lo valida con
`assert!`.

### Logs

JSON por línea con `nivel`, `ts`, `servicio`, `request_id` y el contexto de
correlación por tarea (`tokio::task_local`, equivalente a `AsyncLocalStorage`).
El access log incluye `metodo`, `ruta`, `etiqueta`, `status`, `duration_ms` y,
cuando aplica, `destino`, `usuario_id`, `rol` y `tenant_id`; nunca incluye
tokens ni cabeceras sensibles. Los errores de proxy (timeout 504, transporte
502, circuito abierto, reintentos y transiciones del breaker) también se
registran.

El proxy propaga `traceparent`/`tracestate` W3C válidos hacia el upstream; si
`traceparent` falta o es inválido genera uno nuevo `00-<trace_id>-<parent_id>-01`
y descarta un `tracestate` mal formado.

### Salud

`GET /health` es siempre público y devuelve
`{"api_gateway":"ok","servicio":"api-gateway","uptime_seg":N}`.

---

## 13. Pruebas

```bash
cd packages/api-gateway
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo llvm-cov --ignore-filename-regex 'src/main\.rs' --summary-only
```

Cobertura de los casos de borde:

- `config`: defaults de desarrollo, `JWT_SECRET` obligatorio en producción,
  normalización de URLs/CORS.
- `policy`: rutas públicas, deny-by-default, independencia por método, roles
  de negocios/capacidades/media y selección por especificidad.
- `tests/matriz_roles.rs`: contrato de roles gateway ↔ `ROLES_*` de los
  servicios, constantes compartidas sin deriva, excepciones delegadas
  documentadas, reglas específicas no sombreadas y cero políticas explícitas
  inalcanzables.
- `auth`: aceptación y propagación de claims, rechazo de refresh y de rol
  insuficiente, verificación por `kid` y rechazo de claves desconocidas.
- `jwt_keys`: resolución de clave activa, mapa `{kid: secreto}` y modo heredado
  sin `kid`.
- `rate_limit`: ventana, agotamiento, aislamiento por IP y clasificación de
  login/media.
- `readiness`: derivación de servicios desde `proxy::destinos`, misma lista en
  stage/producción, sondeos a `/ready`, single-flight/caché y mapeo a HTTP.
- `diagnostics`: cierre de `/ready`, `/metrics`, `/docs`; `health` siempre
  abierto.
- `proxy`: enrutado por servicio y método, prioridad de `logistics` sobre
  `orders` en `PATCH /orders/:id/estado`, 404 sin destino, timeout por destino
  y clasificación de métodos idempotentes, validación de rutas y cabeceras de
  identidad no ASCII.
- `circuit_breaker`: apertura por umbral, rechazo en caliente, sonda
  semiabierta, cierre por éxito, reapertura por fallo, aislamiento por destino
  y métricas de estado.
- `rate_limit`: cubos nuevos (registro, restablecimiento, verificación,
  reenvío, onboarding), límite post-auth por usuario, evicción sin `clear()`,
  configuración fail-fast y contador de rechazos.
- `tests/resiliencia.rs`: upstream TCP real; el circuito se abre sin tocar el
  upstream, se recupera con una sonda, un `GET` se reintenta una vez mientras un
  `POST` no se reintenta, y se cubren 504 por timeout y 502 de transporte con
  propagación de `x-request-id`.
- `http`: `/health`, `/metrics` protegido, `/docs` autocontenida con clave y
  CSP con nonce, endpoints protegidos `/docs/assets/*`, `/docs-json` y
  `/docs-yaml`, `/ready`, rate limit con `x-ratelimit-*` en respuestas 2xx,
  408/413 (incluido corte de `Body::from_stream` sin `Content-Length`) y
  validación de `x-request-id`.
- `tests/blackbox.rs`: rutas con `.`/`%2e` rechazadas antes del upstream,
  streaming 413 sin bufferizar todo, cabeceras de rate limit en 2xx y flujo de
  `/docs` protegido/autocontenido con sus endpoints bajo clave.

Los tests no requieren PostgreSQL ni RabbitMQ.

---

## 14. Operación y despliegue

```bash
# Build local de la imagen (contexto = raíz del repo)
docker build -f packages/api-gateway/Dockerfile -t core-engine-api-gateway .

# Desarrollo con el stack completo
docker compose -f docker-compose.dev.yml up -d --build gateway

# Verificación rápida
curl -s http://localhost:8080/health
curl -s -H "x-internal-key: $INTERNAL_API_KEY" http://localhost:8080/ready
curl -s -H "x-internal-key: $INTERNAL_API_KEY" http://localhost:8080/docs-json | head
```

La imagen es multi-stage, corre como `10001:10001`, no incluye toolchain ni
código fuente y hornea el contrato OpenAPI agregado en el binario
(`include_str!("docs/api/core-engine.openapi.json")`). **Si cambia el contrato,
hay que reconstruir la imagen**; en CI lo verifica el gate G-8.

### Checklist de producción

- [ ] `JWT_SECRET` idéntico al de `identity-service` (o `JWT_KEYS` +
      `JWT_ACTIVE_KID` idénticos si se rota con `kid`).
- [ ] `INTERNAL_API_KEY` definida y `DIAGNOSTICOS_PUBLICOS`/`READY_PUBLIC`
      apagados.
- [ ] `CORS_ORIGINS` con los dominios reales (nunca `*`; el código no soporta
      comodines).
- [ ] `ENTORNO=stage` solo en staging (la lista de readiness es la misma desde
      ADR-0053, pero stage mantiene su configuración propia).
- [ ] Timeout de upstream alineado con el SLA de cada servicio
      (`PROXY_UPSTREAM_TIMEOUTS_MS` para los lentos).
- [ ] `CIRCUIT_BREAKER_*` revisado; `CIRCUIT_BREAKER_ENABLED=false` solo como
      rollback temporal.
- [ ] TLS terminado antes del gateway (Traefik/Dockploy); el gateway no hace
      TLS.
- [ ] Con `GATEWAY_REPLICAS > 1`, `REDIS_URL` configurado y Redis comprobado;
      con una réplica, estado local aceptado y documentado.

---

## 15. Límites conocidos y deudas

- **Dependencia de Redis para réplicas**: con `REDIS_URL`, si Redis cae se
  degrada al estado local (warning) hasta que vuelva; una sola réplica no
  necesita Redis.
- **Rate limit y circuit breaker** comparten backend Redis (ADR-0082); la caché
  de lectura distribuida no forma parte de este alcance.
- **Reintentos solo de transporte idempotente**: no cubren `5xx` de aplicación
  ni `POST`/`PATCH`; la idempotencia de negocio sigue viviendo en cada
  servicio (`Idempotency-Key`).
- **Readiness derivada de destinos**: un servicio nuevo se incorpora al
  configurar su `Destino` y URL en `proxy`/entorno; la lista se actualiza sin
  duplicarla en `readiness.rs`.
- La autenticación solo entiende HS256 y el payload de `identity`; la rotación
  de claves usa `kid` + `JWT_KEYS`/`JWT_ACTIVE_KID`, sin JWKS ni algoritmos
  asimétricos.

---

## 16. Referencias

- [ADR-0015 · API Gateway en Rust](../../docs/adr/0015-api-gateway-en-rust.md)
- [Reglas de gateway](../../docs/rules/gateway/README.md)
- [Políticas de autenticación de borde](../../docs/rules/gateway/01-auth.md)
- [Contrato público agregado](../../docs/api/core-engine.openapi.json)
- [Contrato interno agregado](../../docs/api/core-engine.internal.openapi.json)
- [Runbook de autenticación del gateway](../../docs/runbook-gateway-auth.md)
- [README general de paquetes](../README.md)
