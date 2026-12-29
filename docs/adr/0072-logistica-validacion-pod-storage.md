# ADR-0072: Validación de evidencia POD contra storage

- **Fecha**: 2026-12-29
- **Estado**: Aceptado
- **Ámbito**: `logistics-service`, `storage-service`, API Gateway
- **Referencias**: [ADR-0010](./0010-logistics-service-en-rust.md), [ADR-0002](./0002-envelope-y-desacoplamiento.md), [ADR-0043](./0043-cierre-p0-retail-flota.md)

## Contexto

`POST /api/v2/envios/{id}/prueba-entrega` aceptaba UUIDs arbitrarios de
`foto_objeto_id` y `firma_objeto_id` sin comprobar que existieran, estuvieran
activos en storage o pertenecieran al tenant de la flota. El frontend sube y
confirma los objetos, pero el backend debía validar la evidencia de forma
independiente para evitar referencias huérfanas o cruzadas entre tenants.

## Decisión

1. `logistics-service` incorpora el cliente interno de solo lectura
   `Storage`/`StorageHttp` (`clients.rs`) que consulta
   `GET /internal/storage/objetos/{id}?tenant_id=…` con `x-internal-key`,
   `STORAGE_SERVICE_URL` y timeout acotado.
2. La verificación exige que el objeto devuelto tenga el mismo `id`,
   `tenant_id` y `estado = activo`. Un `404` responde
   `EVIDENCIA_INVALIDA` (400) y un fallo/timeout de storage falla cerrado con
   `SERVICIO_NO_DISPONIBLE` (503), sin escribir POD en logistics.
3. `Envios` acepta el puerto `Storage` (`con_storage`) y `main.rs` inyecta
   `StorageHttp`; los tests unitarios usan `StorageNoValida` explícitamente
   para no requerir red.
4. Se añaden `INTERNAL_API_KEY_STORAGE` y `STORAGE_SERVICE_URL` a la
   configuración fail-fast, compose dev/stage/prod, allowlist de entorno y
   `service.json` (`dependencies.sync` incluye `storage-service`).

## Consecuencias

- La evidencia POD queda validada contra el servicio dueño de los objetos y
  aislada por tenant; no se persisten referencias inválidas.
- La llamada es de solo lectura, idempotente y con timeout; su indisponibilidad
  degrada de forma segura (no se registra el POD).
- Pruebas de integración cubren evidencia válida, ajena y storage caído; las
  unitarias cubren el cliente y la configuración.

## Criterios de aceptación

- `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings` y
  `cargo test --locked --lib` + integración de `logistics-service`.
- `npm run rules:check` y `swagger:export` sin cambios de contrato pendientes.
