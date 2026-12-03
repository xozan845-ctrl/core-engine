# Endurecimiento SSRF de webhooks — DNS rebinding

- **Fecha:** 2026-12-03
- **Base:** `develop` @ `7691da24`.
- **Alcance:** webhooks salientes de `notifications-service` (ADR-0045).
- **Regla:** R-DS-5 (SSRF en llamadas salientes) y R-AR-6 (ACL de integraciones).

## 1. Resultado

| Hallazgo | Estado | Evidencia |
|---|---|---|
| La URL se validaba al alta, pero un nombre DNS podía resolver después a una IP privada (DNS rebinding) | ✅ cerrado | `ResolverWebhook` en `packages/notifications-service/src/webhooks.rs` |
| IPv4 mapeada en IPv6 (`::ffff:127.0.0.1`) podía esquivar el filtro de IP literal | ✅ cerrado | `to_ipv4_mapped()` en `es_ip_publica` |
| Rangos reservados (CGNAT, documentación, benchmarking) no se filtraban | ✅ cerrado | `es_ipv4_publica` / `es_ipv6_publica` |
| Redirecciones HTTP podían llevar a la red interna | ✅ ya cubierto | `redirect(Policy::none())` |

Se cierra el pendiente explícito de ADR-0045 §6 («la validación de IP
privada/DNS rebinding queda como endurecimiento posterior»).

## 2. Diseño aplicado

- El cliente HTTP de webhooks usa un `reqwest::dns::Resolve` propio
  (`ResolverWebhook`) que resuelve el nombre en el momento de la conexión y
  descarta las direcciones no públicas. No basta con validar la URL al darla de
  alta: el ataque busca que el segundo DNS devuelva `127.0.0.1` o una IP de la
  red interna.
- Se bloquean loopback, privadas, link-local, CGNAT, documentación,
  benchmarking, multicast, reservadas y `0.0.0.0/8`; en IPv6 se cubren ULA,
  link-local, site-local, documentación, NAT64 y IPv4 mapeada/compatible.
- Si la resolución no deja ninguna dirección pública, la entrega falla de forma
  cerrada y se reintenta según la política existente (no se envía nada).
- `permitir_loopback` se mantiene solo para las pruebas de integración con un
  servidor local (`Webhooks::nueva_para_tests`); en producción es `false`.
- La validación de la URL al alta sigue rechazando `localhost`, IP literales
  privadas y esquemas no HTTP(S).

## 3. Verificación ejecutada

| Comando / suite | Resultado |
|---|---|
| `cargo test --locked --lib` (notifications-service) | ✅ 77 tests |
| `cargo clippy --locked --all-targets -- -D warnings` | ✅ |
| `cargo fmt --check` | ✅ |
| `npm run rules:check` | ✅ incluye las nuevas aserciones de R-DS-5 |
| `cargo test --locked` (integración con PostgreSQL) | CI, con `TEST_DATABASE_URL` |

Pruebas nuevas:

- `bloquea_direcciones_internas_y_permite_publicas`: cubre IPv4, IPv6,
  IPv4 mapeada, CGNAT, documentación y benchmarking.
- `el_resolver_rechaza_nombres_que_resuelven_a_loopback`: valida el resolvedor
  por nombre, no solo la IP literal.

## 4. Pendiente

1. Allowlist de dominios por tenant y proxy de egreso dedicado; hoy el filtro
   es dinámico y fail-closed.
2. Métrica/contador de resoluciones bloqueadas para alertar intentos de SSRF.
3. Repetir la prueba con un dominio controlado que alterne entre IP pública y
   privada en stage.

## 5. Rollback

Sin migraciones ni cambios de contrato. Revertir el commit y redesplegar; el
alta y la entrega de webhooks vuelven al comportamiento anterior.
