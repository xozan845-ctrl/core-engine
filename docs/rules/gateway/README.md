# Reglas de Gateway — Core Engine

Reglas doradas del **API Gateway** (`packages/api-gateway`, :8080): único
punto de entrada, descarga perimetral (CORS/throttling/TTL), validación JWT
con prevención de spoofing, TTLs de token, errores normalizados (ADR-06) y versionamiento
de rutas (`/api/v2/`).

## Archivos

| Archivo | Contenido | Sufijo |
|---|---|---|
| `01-auth.md` | Single entry point, edge offloading, JWT + scrub de headers, TTLs, errores, versionamiento, credenciales de máquina, especificidad, contrato de roles y scopes de API keys | `R-GW` (1–10) |

> Los documentos derivados de este área (**AUDIT, CHECKLIST, historiales**) no
> viven aquí: están en [`../_meta/`](../_meta/README.md). Un área de reglas solo
> contiene `README.md` + archivos `NN-tema.md`.

## Mapa de IDs

| Prefijo | Rango | Archivo | Ámbito |
|---|---|---|---|
| `R-GW-*` | 1–10 | `01-auth.md` | Perímetro, autenticación y contrato externo |

## Reglas de otras áreas que exige esta (cross-refs)

| ID | Exigencia |
|---|---|
| `R-GW-2` | Rate limiting del borde → `R-DS-6` (`../data/02-seguridad.md`) |
| `R-GW-3` | Scrub de `x-internal-key` → `R-DS-5` (`../data/02-seguridad.md`) |
| `R-GW-4` | TTLs por env, nunca hardcodeados → `R-DS-1` (`../data/02-seguridad.md`) |
| `R-GW-7` | Prefijo `/api/v2/` en todas las rutas (ver `README.md` raíz del repo) |
| `R-GW-8` | API keys → JWT corto (`identity`); privacidad de staging en el borde externo (ver ADR-0005) |
| `R-GW-9` | Gateway como borde y contrato de roles con los servicios → `R-DS-3` (`../data/02-seguridad.md`), ADR-0078 y `tests/matriz_roles.rs` |
| `R-GW-10` | Scopes de API keys (catálogo compartido, JWT, gateway + middleware en servicios) y auditoría de eventos → `R-DS-3`, ADR-0083 y `packages/api-scopes` |

## Pendientes

- Pendiente de auditar: entra en la próxima revisión (`R-COV-3`).
