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
  -d '{"nombre":"Contabilidad","rol":"vendedor","expira_en_dias":90}'
```

La respuesta incluye `key` **una sola vez**. Guardarla en el gestor de secretos
del cliente; el servidor solo conserva el hash SHA-256 y el prefijo.

Intercambiar por JWT corto (900 s por defecto):

```bash
curl -X POST https://api.example.com/api/v2/auth/token \
  -H 'x-api-key: cek_<prefijo>_<secreto>'
```

Usar el `access_token` como `Authorization: Bearer` en el resto de llamadas.
Sin refresh: volver a intercambiar al caducar.

Listar y revocar:

```bash
curl https://api.example.com/api/v2/api-keys -H "Authorization: Bearer $TOKEN"
curl -X DELETE https://api.example.com/api/v2/api-keys/<id> \
  -H "Authorization: Bearer $TOKEN"
```

Reglas de uso:

- La key **nunca** va al navegador ni a un microservicio; solo al endpoint de
  intercambio por TLS.
- Roles permitidos: `empresario`, `vendedor`, `logistica`, `coordinador`,
  `supervisor`, `operativo`. Nunca `admin`/`super_admin`.
- Rotación: crear una key nueva, desplegar el cliente con ella y revocar la
  anterior. Los JWT ya emitidos caducan en el TTL.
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

## 4. Rollback

Revertir el PR de ADR-0005 restaura Basic y `/api-proxy`, y exige volver a
configurar `EDGE_BASIC_AUTH` en `staging`. No se recomienda: reintroduce el
bypass y la credencial estática.
