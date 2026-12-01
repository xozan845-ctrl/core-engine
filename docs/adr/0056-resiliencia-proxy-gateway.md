# ADR-0056 — Resiliencia del proxy: circuit breaker, reintentos y timeout por destino

- **Fecha:** 2026-12-01
- **Estado:** Aceptado (implementado)
- **Relacionado:** [ADR-0015](./0015-api-gateway-en-rust.md),
  [ADR-0055](./0055-rotacion-claves-jwt.md)

## Contexto

El gateway reenviaba cada petición con un timeout global de 30 s
(`PROXY_UPSTREAM_TIMEOUT_MS`) y traducía cualquier fallo de transporte a `502`.
No existía estado de circuito: si un upstream dejaba de aceptar conexiones,
cada petición esperaba su timeout y el gateway seguía enviando tráfico a un
servicio caído. Tampoco había reintentos para fallos transitorios de conexión
ni un presupuesto de timeout distinto por destino. El ítem #4 del backlog pedía
estados cerrado/abierto/semiabierto, retry idempotente y timeout por destino.

El despliegue sigue siendo de una réplica y el rate limit es en memoria; el
backlog descarta introducir Redis solo para el rate limit. Por coherencia, el
estado del circuit breaker también vive en memoria y no añade infraestructura.

## Decisión

1. **Circuit breaker por destino.** Cada servicio de la tabla de rutas tiene un
   circuito con estados `Cerrado`, `Abierto` y `Semiabierto`.
   - **Cerrado:** el tráfico pasa. Los fallos consecutivos se cuentan; al
     alcanzar el umbral (`CIRCUIT_BREAKER_FAILURES`, 5 por defecto) se abre.
   - **Abierto:** las peticiones fallan rápido con
     `503 CIRCUITO_ABIERTO` y `Retry-After`, sin tocar el upstream, durante
     `CIRCUIT_BREAKER_COOLDOWN_MS` (30 s por defecto).
   - **Semiabierto:** al vencer el enfriamiento se permite una única sonda. Si
     responde, el circuito vuelve a cerrado; si falla, se reabre. Una sonda
     cancelada no bloquea el circuito para siempre: al vencer otro
     enfriamiento se permite una nueva.
   - Solo cuentan como fallo los errores de transporte y los timeouts. Una
     respuesta HTTP, incluso `5xx`, demuestra que el destino está alcanzable y
     no abre el circuito: el breaker protege disponibilidad, no corrige
     errores de aplicación.
   - `CIRCUIT_BREAKER_ENABLED=false` es el interruptor de emergencia y deja el
     comportamiento anterior (sin estado abierto) sin retirar el código.

2. **Reintento idempotente y acotado.** Solo se reintentan métodos idempotentes
   (`GET`, `HEAD`, `OPTIONS`, `PUT`, `DELETE`) y solo ante errores de conexión o
   de envío de la petición. **No** se reintentan timeouts (el upstream pudo
   procesar la petición) ni `POST`/`PATCH`. `PROXY_RETRIES` vale 1 por defecto
   (máximo 3; 0 desactiva) y la espera entre intentos es de 25 ms. El cuerpo ya
   está bufferizado, así que un `PUT`/`DELETE` puede reenviarse sin reconstruir
   el stream.

3. **Timeout por destino.** `PROXY_UPSTREAM_TIMEOUT_MS` sigue siendo el valor
   por defecto. `PROXY_UPSTREAM_TIMEOUTS_MS` es un objeto JSON opcional
   `{"identity":5000,"orders":10000}` con overrides por destino. Un destino
   desconocido, un valor cero o un JSON inválido impiden el arranque; no hay
   degradación silenciosa.

4. **Contrato de error.** El circuito abierto responde
   `503 CIRCUITO_ABIERTO` con `detalles: {servicio, reintente_en_seg}` y
   `Retry-After`. El timeout sigue siendo `504 DESTINO_TIMEOUT` (ahora con el
   timeout efectivo del destino) y el fallo de transporte `502
   DESTINO_NO_DISPONIBLE`.

5. **Observabilidad.** Se exponen:
   - `core_engine_gateway_circuit_breaker_state{destino}`: gauge `0` cerrado,
     `1` abierto, `2` semiabierto, inicializado para todos los destinos.
   - `core_engine_gateway_circuit_breaker_open_total`: transiciones a abierto.
   - `core_engine_gateway_circuit_breaker_rejected_total`: peticiones
     rechazadas en caliente.
   - `core_engine_gateway_upstream_retries_total`: reintentos ejecutados.

## Consecuencias

- **Positivas:** un upstream caído deja de consumir timeouts y workers del
  gateway; el fallo se propaga en milisegundos y el servicio se recupera solo
  con una sonda. Los timeouts por destino permiten alinear cada upstream con su
  SLO sin relajar el resto. No se añade Redis ni otra dependencia operativa.
- **Negativas:** el estado es por réplica; con varias réplicas cada una abre su
  propio circuito (igual que el rate limit actual). Un `5xx` persistente no
  abre el circuito, así que no sustituye una alerta de errores de aplicación.
  Los reintentos solo cubren fallos de conexión, no fallos de aplicación.
- **Compatibilidad:** con los valores por defecto el gateway sigue aceptando
  todo el tráfico mientras el upstream responda. `CIRCUIT_BREAKER_ENABLED=false`
  restaura el comportamiento previo sin cambiar rutas ni contratos.

## Criterios de aceptación

- [x] El circuito se abre tras N fallos de transporte consecutivos y rechaza
      sin tocar el upstream con `503` y `Retry-After`.
- [x] Tras el enfriamiento se permite una sonda; el éxito cierra el circuito y
      el fallo lo reabre.
- [x] El estado está aislado por destino y el gauge `{destino}` refleja
      cerrado/abierto/semiabierto.
- [x] Solo se reintentan métodos idempotentes ante errores de conexión; un
      timeout o un `POST` no se reintentan.
- [x] `PROXY_UPSTREAM_TIMEOUTS_MS` aplica el timeout por destino y falla al
      arrancar ante configuración inválida.
- [x] `CIRCUIT_BREAKER_ENABLED=false` desactiva el breaker y conserva el resto
      del comportamiento.
- [x] README, plantillas de entorno y backlog documentan las variables y el
      contrato de error.
- [x] Tests unitarios del estado y de integración con un upstream TCP real
      cubren apertura, recuperación, reintento y no reintento.
