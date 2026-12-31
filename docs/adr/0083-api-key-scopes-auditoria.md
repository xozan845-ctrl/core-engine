# ADR-0083: Scopes de API keys y auditoría de eventos

- **Fecha**: 2026-12-31
- **Estado**: Aceptado (implementado)
- **Relacionado**: [ADR-0005](./0005-autenticacion-gateway-sin-gate-de-borde.md),
  [ADR-0033](./0033-idempotencia-http.md),
  [ADR-0055](./0055-rotacion-claves-jwt.md),
  R-GW-8, R-GW-10, R-DS-3, R-DB-6, R-DO-6

## Contexto

`identity.api_keys` solo guardaba `rol`, `prefijo`, `hash`, `estado`,
`expira_en`, `creado_por`, `creado_en` y `ultimo_uso_en` (ADR-0005). Una key con
rol `empresario` podía ejercer todo el rol aunque la integración solo necesitara
leer catálogo. Además:

- la rotación era manual (crear una key nueva y revocar la anterior);
- `POST /api/v2/auth/token` actualizaba `ultimo_uso_en`, pero no dejaba rastro
  en `identity.auditoria`;
- creación y revocación tampoco generaban eventos auditables;
- los JWT de key no llevaban un claim que permitiera aplicar mínimo privilegio
  en el gateway ni en los servicios.

La auditoría de plataforma marcó el backlog #2 (scopes de API keys + auditoría
de eventos) como riesgo de integración de terceros.

## Decisión

### 1. Catálogo compartido de scopes

Se crea la crate compartida `packages/api-scopes` con un catálogo único de 28
scopes:

- por dominio, par lectura/escritura: `catalogo`, `inventario`, `pedidos`,
  `tiendas`, `finanzas`, `logistica`, `campo`, `personal`, `empresa`,
  `analitica`, `inteligencia`, `notificaciones` y `storage` (`:leer` y
  `:escribir`);
- scopes transversales: `api_keys:administrar` y `cuenta:administrar`.

`scope_requerido(metodo, ruta)` mapea cada ruta pública `/api/v2/...` y método
a un scope. Las mutaciones (`POST`/`PUT`/`PATCH`/`DELETE`) exigen `:escribir`;
las lecturas (`GET`/`HEAD`/`OPTIONS`) exigen `:leer`. Un contrato público sin
mapeo falla la prueba `packages/api-gateway/tests/matriz_scopes.rs`.

### 2. Persistencia y compatibilidad

Migración `20261231_01_api_key_scopes_auditoria.sql`:

- añade `identity.api_keys.scopes text[] NOT NULL` con default de todos los
  scopes conocidos;
- rellena filas previas con todos los scopes (conserva el acceso que ya tenían;
  el rol de la key sigue limitando en el gateway);
- añade `CHECK` de cardinalidad mínima 1 y allowlist de scopes.

Al crear una key, `scopes` es opcional: si se omite se conceden todos los
scopes (compatibilidad con clientes existentes); si se declara debe ser una
lista no vacía de scopes conocidos, se normaliza (trim, sin duplicados, orden
canónico). Los endpoints `GET/POST /api/v2/api-keys` devuelven `scopes` y el
listado lo incluye.

### 3. JWT, gateway y servicios

- `POST /api/v2/auth/token` emite un JWT de acceso corto con el claim `scopes`
  de la key. Los JWT de usuarios normales no llevan `scopes` (vector vacío
  omitido en JSON).
- El gateway exige **rol permitido Y scope requerido** para tokens con scopes.
  Si falta el scope responde `403 SCOPE_INSUFICIENTE` con
  `detalles.scope_requerido` y `detalles.scopes`; una ruta protegida sin scope
  definido también falla cerrado.
- El gateway propaga `x-user-scopes` en las cabeceras de identidad firmadas
  (`x-identity-signature` incluye cualquier `x-user-*`).
- Todos los microservicios montan el middleware compartido
  `api_scopes::exigir_scopes` como defensa en profundidad: si la petición trae
  `x-user-scopes` y falta el scope de la ruta, responden el mismo
  `403 SCOPE_INSUFICIENTE` aunque el gateway haya fallado o se haya saltado.
  Las rutas internas y las peticiones de usuario sin scopes no se afectan.
- El endurecimiento de cabeceras y la firma de identidad existentes siguen
  impidiendo que un cliente externo inyecte `x-user-scopes` directamente.

### 4. Rotación y auditoría

- Nuevo `POST /api/v2/api-keys/{id}/rotar` (opcional `expira_en_dias` 1–365):
  en una transacción bloquea la key activa, crea una nueva con el mismo
  nombre/rol/scopes y la expiración indicada o la anterior, revoca la vieja y
  devuelve la nueva (con el secreto una sola vez). El contrato OpenAPI y el
  gateway ya contemplan la ruta bajo `/api/v2/api-keys`.
- Se registran eventos en `identity.auditoria` dentro de la misma transacción
  del cambio:
  - `api_key.creada` (nombre, rol, prefijo, scopes, expiración);
  - `api_key.rotada` (id anterior, id nuevo, nombre, rol, prefijo, scopes);
  - `api_key.revocada` (nombre, prefijo, rol, scopes);
  - `api_key.uso` al intercambiar una key activa por JWT (prefijo, rol,
    scopes, resultado `token_emitido`).
  Nunca se guarda el secreto ni el hash en la auditoría.
- La consulta de auditoría por empresa incluye también eventos de ámbito de
  empresa sin negocio (`negocio_id IS NULL`, como `api_key.uso`) cuando el actor
  tiene un negocio activo, para que la bitácora muestre todos los eventos de
  las API keys.

## Consecuencias

### Positivas

- Mínimo privilegio efectivo para integraciones: una key de solo lectura de
  catálogo no puede llamar pedidos, finanzas ni mutaciones.
- La autorización se aplica en dos capas (borde y servicio) con el mismo mapa,
  evitando divergencias.
- Trazabilidad completa de ciclo de vida y uso de credenciales de máquina sin
  exponer secretos.
- Rotación atómica y compatible con los clientes existentes.

### Costes y riesgos

- Los JWT de key ya emitidos antes de desplegar no llevan `scopes` y conservan
  el comportamiento por rol hasta caducar (TTL de acceso de 15 min por
  defecto); las keys nuevas/rotadas ya llevan scopes.
- El catálogo es deliberadamente de dominio; si una integración necesita un
  permiso más fino se añade un scope al catálogo y a la prueba de cobertura
  OpenAPI, no una excepción ad hoc.
- La rotación no invalida los JWT ya emitidos de la key anterior; caducan en
  el TTL de acceso (misma ventana documentada de ADR-0005).

## Criterios de aceptación

- Una key con scopes limitados no puede llamar rutas fuera de su alcance:
  gateway y servicio responden `403 SCOPE_INSUFICIENTE` (probado en unitarios
  de gateway, crate `api-scopes` e integración HTTP de identity).
- La creación, rotación, revocación y uso exitoso de una key aparecen en
  `identity.auditoria` y en `GET /api/v2/empresas/{id}/auditoria`.
- Las keys existentes y las creadas sin `scopes` mantienen su acceso y el rol
  sigue siendo el límite superior.
- Migración registrada en `scripts/config/db-migrations.json`, `apply.sh`
  actualiza `schema_version` y los 14 servicios esperan la nueva versión.
- OpenAPI, ADR, reglas (`R-GW-10`) y runbook actualizados; suite de reglas y CI
  verdes.
