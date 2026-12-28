# ADR-0063 — Claves internas servicio→servicio por destino

- **Fecha:** 2026-12-28
- **Estado:** Aceptado (implementado)
- **Relacionado:** ADR-0062, R-DS-5, R-MS-5, R-GW-3, P0-1

## Contexto

P0-1 dejó firmadas las cabeceras de identidad (`x-user-*`) entre gateway y
microservicios, pero todas las llamadas a `/internal/*` seguían autenticándose
con la misma variable `INTERNAL_API_KEY` repartida a los 15 servicios. Un
microservicio comprometido de bajo privilegio (por ejemplo `analytics` o
`field`) podía reutilizar esa clave para llamar a los endpoints internos de
cualquier otro dominio, y el gateway compartía la misma credencial que usaba
para proteger `/ready`, `/docs*` y `/metrics`.

## Decisión

1. **Una clave por servicio destino.** Cada microservicio valida
   `x-internal-key` contra su propia variable
   `INTERNAL_API_KEY_<DESTINO>` (`ANALYTICS`, `COMMISSIONS`, `FIELD`, `FINANCE`,
   `IDENTITY`, `INTELLIGENCE`, `INVENTORY`, `ITEM`, `LOGISTICS`, `NOTIFICATIONS`,
   `ORDERS`, `PRICING`, `STORAGE`, `STORES`). El valor se entrega únicamente al
   servicio destino y a los emisores que lo llaman según la tabla
   `INTERNAL_KEY_DESTINOS` de `scripts/config/env-allowlist.mjs`.
2. **Emisores con claves de sus destinos.** Cada cliente HTTP interno recibe la
   clave del destino concreto (`Config::clave_interna("destino")`), incluso en
   clientes que hablan con varios servicios (`orders`, `stores`, `item`,
   `commissions`, `finance`, `notifications`). `identity-service`, que orquesta
   la purga/exportación de todos los tenants, recibe las 14 porque su lista de
   destinos es dinámica.
3. **Gateway separado.** `INTERNAL_API_KEY` queda reservada exclusivamente al
   gateway para su superficie de diagnóstico (`/ready`, `/docs*`, `/metrics`).
   El gateway no llama a `/internal/*` y no recibe ninguna
   `INTERNAL_API_KEY_<DESTINO>`. Su valor no es aceptado por los microservicios.
4. **Allowlist y fail-fast.** `env:check` y la suite `delivery-compose`
   verifican que cada servicio declara exactamente sus claves permitidas y que
   ningún microservicio recibe `INTERNAL_API_KEY` ni claves de destinos que no
   consume. En producción (`NODE_ENV=production`) `config.rs` falla al arrancar
   si falta la clave propia o la de alguno de sus destinos; no existe fallback a
   una clave compartida.
5. **Rotación por destino.** Rotar una clave implica actualizar
   `INTERNAL_API_KEY_<DESTINO>` en el destino y en los emisores que lo llaman y
   redesplegar ambos; no afecta al resto de destinos. Comprometer una clave de
   un destino no da acceso a los demás.

## Consecuencias

- **Positivas:** se elimina la credencial interna compartida; el impacto de un
  servicio o secreto comprometido se limita a los destinos que ese servicio
  llamaba legítimamente; el gateway deja de compartir su clave de diagnóstico
  con los microservicios.
- **Operación:** hay 14 secretos `INTERNAL_API_KEY_*` adicionales por entorno
  (documentados en `.env.example`, `.env.stage.example` y
  `.env.production.example`). El compose falla al interpolar si falta alguno
  requerido por el servicio.
- **Compatibilidad:** las pruebas se actualizaron a
  `INTERNAL_API_KEY_<DESTINO>`; los tests de configuración verifican la carga
  por destino y el fail-fast productivo, y el E2E usa claves distintas por
  servicio.
- **Límite conocido:** la clave identifica al servicio destino, no al emisor
  concreto; no sustituye mTLS ni autorización por caller. Endurecer a claves
  por par emisor→destino o mTLS queda como evolución posterior.

## Criterios de aceptación

- `npm run env:check` y `npm run rules:check` validan la allowlist de claves
  internas por servicio.
- `cargo test --locked` mantiene las pruebas de cada servicio y añade pruebas de
  carga/fail-fast de `INTERNAL_API_KEY_<DESTINO>`.
- Prueba E2E local con las 14 claves distintas: una clave de otro destino o la
  del gateway responde `403` en un microservicio, mientras la clave correcta
  autentica la llamada.
