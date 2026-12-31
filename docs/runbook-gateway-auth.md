# Runbook — autenticación del gateway y API keys (ADR-0005)

## 1. Desplegar `staging` sin el gate Basic

**Prerrequisito obligatorio:** `staging` debe estar cerrado en el borde externo
(Cloudflare Access, VPN o allowlist de IP en Traefik/Dockploy). El gateway ya no
implementa Basic Auth ni `/api-proxy`; sin ese control, el entorno queda público.

Orden:

1. Configurar el acceso externo y verificar que sin sesión/VPN la API responde
   `403`/`302` en el borde, no en el gateway.
2. Promover `develop → staging` (R-GE-7).
3. Verificar la CI de `staging` (R-PR-8).
4. Ejecutar el smoke (desde dentro del perímetro o con el service token del
   borde):

   ```bash
   BASE_URL=https://<staging> \
   ADMIN_EMAIL=... ADMIN_PASSWORD=... \
   npm run smoke:remote
   ```

5. Rotar/eliminar `EDGE_BASIC_AUTH` y `REQUIRE_EDGE_AUTH` de los entornos.

Diagnóstico:

- `/health` público.
- `/ready` y `/docs*`/`/metrics` exigen `x-internal-key` (404 sin ella) salvo
  `READY_PUBLIC`/`DIAGNOSTICOS_PUBLICOS=true`.

## 2. API keys de integración

Crear (empresario sobre su tenant; admin con `empresa_id`):

```bash
curl -X POST https://api.example.com/api/v2/api-keys \
  -H "Authorization: Bearer $TOKEN" \
  -H 'Content-Type: application/json' \
  -d '{"nombre":"Contabilidad","rol":"vendedor","expira_en_dias":90,"scopes":["catalogo:leer","pedidos:leer"]}'
```

La respuesta incluye `key` **una sola vez**. Guardarla en el gestor de secretos
del cliente; el servidor solo conserva el hash SHA-256 y el prefijo.
`scopes` es opcional: si se omite se conceden todos los scopes (compatibilidad
con keys existentes); para mínimo privilegio declarar solo los necesarios.
La respuesta y el listado incluyen `scopes`.

Scopes disponibles (catálogo `packages/api-scopes`, 28 en total):
`catalogo`, `inventario`, `pedidos`, `tiendas`, `finanzas`, `logistica`,
`campo`, `personal`, `empresa`, `analitica`, `inteligencia`,
`notificaciones` y `storage` con `:leer`/`:escribir`, más
`api_keys:administrar` y `cuenta:administrar`. El método de la petición decide
lectura/escritura; una ruta fuera del alcance responde `403
SCOPE_INSUFICIENTE` (el gateway y el middleware de cada servicio aplican el
mismo catálogo, y el rol de la key sigue siendo el límite superior).

Intercambiar por JWT corto (900 s por defecto):

```bash
curl -X POST https://api.example.com/api/v2/auth/token \
  -H 'x-api-key: cek_<prefijo>_<secreto>'
```

Usar el `access_token` como `Authorization: Bearer` en el resto de llamadas.
El JWT lleva el claim `scopes` de la key. Sin refresh: volver a intercambiar al
caducar.

Listar, rotar y revocar:

```bash
curl https://api.example.com/api/v2/api-keys -H "Authorization: Bearer $TOKEN"
curl -X POST https://api.example.com/api/v2/api-keys/<id>/rotar \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"expira_en_dias":90}'
curl -X DELETE https://api.example.com/api/v2/api-keys/<id> \
  -H "Authorization: Bearer $TOKEN"
```

Rotar crea una key nueva con el mismo nombre/rol/scopes (opcional
`expira_en_dias`), revoca la anterior en la misma transacción y devuelve el
secreto nuevo una sola vez.

Auditoría: `GET /api/v2/empresas/<empresa_id>/auditoria` muestra los eventos
`api_key.creada`, `api_key.rotada`, `api_key.revocada` y `api_key.uso` (prefijo,
rol y scopes; nunca el secreto ni el hash). Se pueden filtrar con
`?accion=api_key.uso`.

Reglas de uso:

- La key **nunca** va al navegador ni a un microservicio; solo al endpoint de
  intercambio por TLS.
- Roles permitidos: `empresario`, `vendedor`, `logistica`, `coordinador`,
  `supervisor`, `operativo`. Nunca `admin`/`super_admin`/`platform_admin`.
- Rotación: usar `POST /api/v2/api-keys/{id}/rotar` (o crear una nueva y
  revocar la anterior). Los JWT ya emitidos de la key anterior caducan en el
  TTL de acceso.
- El endpoint de intercambio comparte el límite estricto de 10/min con login.

## 3. Rotación de claves JWT (`kid`)

`identity-service` firma con la clave activa y el gateway valida por el `kid`
del encabezado. Los tokens sin `kid` siguen validándose con `JWT_SECRET`.

1. Genera el secreto nuevo (por ejemplo `openssl rand -base64 48`).
2. En **ambos** servicios define el mismo mapa y la clave activa, conservando
   la anterior:

   ```bash
   JWT_KEYS='{"2026-11":"<secreto-nuevo>","2026-05":"<secreto-viejo>"}'
   JWT_ACTIVE_KID=2026-11
   ```

3. Despliega primero el gateway con el mapa que ya incluye la clave nueva y
   después `identity-service`; o ambos a la vez. Así el gateway acepta los
   tokens con el `kid` nuevo antes de que `identity` empiece a emitirlos. Los
   access tokens nuevos llevan `kid=2026-11`; los antiguos `kid=2026-05` y los
   previos sin `kid` siguen funcionando.
4. Mantén la clave anterior al menos `JWT_REFRESH_TTL` (7 días por defecto)
   para no invalidar refresh tokens vigentes. Pasado ese plazo, retírala del
   mapa y vuelve a desplegar.
5. Rollback: devuelve `JWT_ACTIVE_KID` al `kid` anterior sin quitar claves del
   mapa; los tokens ya emitidos con la clave nueva seguirán validando mientras
   permanezca en `JWT_KEYS`.

Un `kid` que no exista en `JWT_KEYS` se rechaza con `401 NO_AUTORIZADO`.

## 4. Firma de cabeceras de identidad (gateway → microservicios)

El gateway valida el JWT y reconstruye las cabeceras `x-user-*`, `x-tenant` y
`x-negocio`; además las firma con HMAC-SHA256 (cabeceras
`x-identity-timestamp` y `x-identity-signature`) usando la clave del servicio
destino (`IDENTITY_SIGNING_KEY_<DESTINO>`). Cada microservicio verifica su
propia clave (`IDENTITY_SIGNING_KEY`) antes de confiar en esas cabeceras; una
petición directa a la red interna sin firma válida o con timestamp fuera de la
ventana de 5 minutos se rechaza con `401 NO_AUTORIZADO`. En imágenes de
producción (`NODE_ENV=production`) la clave es obligatoria al arrancar.

- Las claves son **por servicio destino y por entorno**; no se comparten entre
  servicios ni entre `staging`/`produccion`. El gateway conoce las 14; cada
  microservicio solo la suya.
- Rotación: actualizar la clave del servicio destino y la del gateway de forma
  coordinada (misma ventana de despliegue) para no dejar peticiones sin firmar;
  si se requiere rotación sin corte, desplegar primero soporte de clave
  anterior/nueva en el servicio y después cambiar el gateway.
- El gateway sigue eliminando cualquier `x-internal-key` o `x-user-*` que
  provenga de una petición pública; los servicios internos no deben exponerse
  fuera de la red interna.

## 5. Claves internas servicio→servicio (ADR-0063)

Los endpoints `/internal/*` de cada microservicio validan `x-internal-key`
contra su propia clave `INTERNAL_API_KEY_<DESTINO>`. Los emisores reciben solo
las claves de los destinos que llaman (allowlist en
`scripts/config/env-allowlist.mjs`); `INTERNAL_API_KEY` es únicamente la clave
de diagnóstico del gateway (`/ready`, `/docs*`, `/metrics`) y no autentica
llamadas a microservicios.

- Ante compromiso de un servicio, rotar solo las claves `INTERNAL_API_KEY_*`
  de los destinos que ese servicio podía llamar, redesplegando destino y
  emisores coordinadamente.
- En producción el arranque falla si falta la clave propia o de un destino
  declarado; `npm run env:check` valida la allowlist antes del despliegue.
- Una clave de otro destino o la clave del gateway debe responder `403` en un
  microservicio; verificar tras rotaciones con un `curl` sin sesión a un
  endpoint `/internal/*`.

## 6. Rollback

Revertir el PR de ADR-0005 restaura Basic y `/api-proxy`, y exige volver a
configurar `EDGE_BASIC_AUTH` en `staging`. No se recomienda: reintroduce el
bypass y la credencial estática.
