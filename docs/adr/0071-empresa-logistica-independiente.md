# ADR-0071: Alta de empresa logística independiente

- **Fecha**: 2026-12-29
- **Estado**: Aceptado
- **Ámbito**: `identity-service`, API Gateway, JWT/contexto, frontend de logística
- **Referencias**: [ADR-0025](./0025-empresas-y-negocios.md), [ADR-0059](./0059-alcance-verticales-retail-flota.md), [ADR-0054](./0054-rls-obligatorio.md), [ADR-0002](./0002-envelope-y-desacoplamiento.md)

## Contexto

El onboarding de logística del frontend (`/app/logistica/crear`) llama a
`POST /api/v2/logistics/companies`, pero el backend no exponía esa ruta y no
existía una marca que distinguiera una empresa logística independiente del
tenant comercial. Tampoco viajaba `logistics_company_id` en la sesión/JWT, por
lo que tras recargar la sesión el frontend no podía reconstruir el contexto
`/app/logistica/**`.

## Decisión

1. Nueva columna `identity.empresas.es_empresa_logistica boolean NOT NULL
   DEFAULT false` con índice parcial (`infra/db/init/99e_empresa_logistica_independiente.sql`).
2. Nuevo endpoint `POST /api/v2/logistics/companies` en `identity-service`
   (`http/empresas_logistica.rs`):
   - acepta `empresario` y `vendedor`; valida `nombre`, `slug` opcional,
     `negocio_nombre`, `region_tributaria` y `capacidades_extra`;
   - exige cupo de empresas (`exigir_empresa_extra`) y reutiliza
     `Empresas::crear` con vertical `flota` y pack `pack_flota` v1;
   - marca `es_empresa_logistica=true` en la misma transacción del alta.
3. `CrearEmpresa` incorpora `es_empresa_logistica: bool` (false para altas
   comerciales y onboarding; true solo para este flujo).
4. Contexto y tokens:
   - `Usuario`/`UsuarioSesion` exponen `logistics_company_id` cuando el tenant
     activo tiene `es_empresa_logistica=true`;
   - `UsuarioToken` y `TokenPayload` viajan con el claim
     `logistics_company_id`; el gateway lo inyecta como cabecera firmada
     `x-user-logistica` y `identity` lo devuelve en `/auth/me`.
5. Gateway: ruta en `proxy.rs` hacia `identity-service` y política
   `POST` para `empresario`/`vendedor`; OpenAPI público y agregado, README y
   ADR sincronizados.

## Consecuencias

- El vendedor/empresario puede crear su empresa logística independiente y
  recibir un tenant `flota` con capacidades de campo/logística; el frontend
  conserva el contexto tras login/refresh/me.
- El alta reutiliza reglas existentes de slug, plan, región y packs; no crea un
  segundo esquema ni permisos cruzados.
- Cambio aditivo: las empresas existentes quedan con
  `es_empresa_logistica=false` y sin claim nuevo.

## Criterios de aceptación

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` y tests de
  `identity-service` y `api-gateway` en verde.
- Prueba HTTP con PostgreSQL: vendedor crea empresa logística, queda marcada y
  con capacidades de flota/campo; el login/me expone `logistics_company_id`.
- `npm run swagger:export`, `npm run rules:check` y manifiesto de migraciones
  actualizados.
