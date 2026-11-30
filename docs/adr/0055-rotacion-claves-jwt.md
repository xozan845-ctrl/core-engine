# ADR-0055 — Rotación de claves JWT con `kid`

- **Fecha:** 2026-11-30
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0015](./0015-api-gateway-en-rust.md),
  [ADR-0036](./0036-endurecimiento-autenticacion.md)

## Contexto

`identity-service` firmaba y `api-gateway` validaba JWT HS256 con un único
`JWT_SECRET` sin identificador de clave. Rotar el secreto invalidaba de golpe
todos los access y refresh tokens vigentes, por lo que en la práctica la clave
no se rotaba. El backlog de plataforma (#5) pedía `kid` y una ventana de
rotación sin cortar sesiones.

## Decisión

1. **Llavero configurable.** `JWT_KEYS` es un objeto JSON `{kid: secreto}` y
   `JWT_ACTIVE_KID` identifica la clave con la que se firman los tokens nuevos.
   Sin `JWT_KEYS`, ambos servicios conservan el modo heredado: firman y validan
   solo con `JWT_SECRET`, sin `kid`.
2. **Emisión con `kid`.** `identity-service` agrega el `kid` activo al
   encabezado de access y refresh tokens. El payload y los TTL no cambian.
3. **Verificación por `kid`.** El gateway y `identity` resuelven el secreto
   según el `kid` del encabezado. Un `kid` desconocido se rechaza con
   `401 NO_AUTORIZADO`; un token sin `kid` se valida con `JWT_SECRET` para
   mantener compatibilidad durante la transición.
4. **Fail-fast.** Definir `JWT_KEYS` sin `JWT_ACTIVE_KID`, un `kid` activo
   ausente del mapa o un mapa vacío/inválido impide el arranque del servicio.
   No hay degradación silenciosa a la clave heredada.
5. **Misma configuración en ambos servicios.** `identity` y gateway comparten
   `JWT_KEYS`/`JWT_ACTIVE_KID`. La rotación se documenta en
   `docs/runbook-gateway-auth.md`: se agrega la clave nueva, se cambia la
   activa, se conserva la anterior al menos `JWT_REFRESH_TTL` y luego se retira.
6. **Alcance.** Se mantiene HS256 y el contrato de claims de `identity`. No se
   introduce JWKS ni firma asimétrica; quedan como evolución futura si aparece
   un consumidor externo de claves públicas.

## Consecuencias

- **Positivas:** rotación sin invalidar sesiones, revocación de una clave
  retirándola del mapa y diagnóstico explícito de configuración inválida.
- **Negativas:** el mapa de claves se replica en dos servicios y sigue siendo
  simétrico; no hay metadatos por clave (fecha, algoritmo) ni publicación de
  claves públicas.
- **Compatibilidad:** los tokens emitidos antes del cambio (sin `kid`) siguen
  funcionando mientras `JWT_SECRET` no cambie. El modo sin `JWT_KEYS` no altera
  el contrato existente.

## Criterios de aceptación

- [x] `identity-service` emite `kid` cuando hay clave activa y sigue emitiendo
      sin `kid` en modo heredado.
- [x] El gateway acepta tokens con `kid` conocido, rechaza `kid` desconocido y
      conserva la validación de tokens sin `kid`.
- [x] La configuración inválida de `JWT_KEYS`/`JWT_ACTIVE_KID` falla al
      arrancar con un error que nombra la variable.
- [x] `.env.example`, `.env.production.example`, `.env.stage.example` y los
      README de ambos servicios documentan las variables.
- [x] El runbook describe la rotación y el rollback.
