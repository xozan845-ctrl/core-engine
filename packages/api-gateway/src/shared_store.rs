//! Estado compartido del gateway entre réplicas (R-DS-6 / ADR-0082).
//!
//! Rate limit y circuit breaker usan Redis cuando `REDIS_URL` está
//! configurado. Sin `REDIS_URL` (una sola réplica o tests) se conserva el
//! estado en memoria. Para `GATEWAY_REPLICAS > 1` la configuración exige
//! `REDIS_URL` para que los límites y circuitos no se multipliquen por réplica.

use crate::rate_limit::ResultadoLimite;
use redis::aio::ConnectionManager;
use redis::Script;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CLAVE_RATE: &str = r#"
local ventana = math.floor(tonumber(ARGV[1]) / tonumber(ARGV[2]))
local clave = KEYS[1] .. ':' .. ventana
local actual = redis.call('INCR', clave)
if actual == 1 then
  redis.call('EXPIRE', clave, tonumber(ARGV[2]))
end
local ttl = redis.call('TTL', clave)
return {actual, ttl}
"#;

const CLAVE_CB_PERMITIR: &str = r#"
local estado = tonumber(redis.call('HGET', KEYS[1], 'estado') or '0')
local abierto_hasta = tonumber(redis.call('HGET', KEYS[1], 'abierto_hasta') or '0')
local sonda = tonumber(redis.call('HGET', KEYS[1], 'sonda_iniciada') or '0')
local ahora = tonumber(ARGV[1])
local cooldown = tonumber(ARGV[2])
local permitido = 0
local reintento = 0
local cambio = 0
if estado == 0 then
  permitido = 1
elseif estado == 1 then
  if ahora >= abierto_hasta then
    estado = 2
    sonda = ahora
    cambio = 1
    permitido = 1
    redis.call('HSET', KEYS[1], 'estado', estado, 'sonda_iniciada', sonda)
  else
    reintento = math.max(1, math.ceil((abierto_hasta - ahora) / 1000))
  end
else
  if sonda == 0 or (ahora - sonda) >= cooldown then
    sonda = ahora
    cambio = 1
    permitido = 1
    redis.call('HSET', KEYS[1], 'sonda_iniciada', sonda)
  else
    reintento = math.max(1, math.ceil((sonda + cooldown - ahora) / 1000))
  end
end
redis.call('PEXPIRE', KEYS[1], math.max(cooldown * 10, 3600000))
return {permitido, reintento, estado, cambio}
"#;

const CLAVE_CB_EXITO: &str = r#"
local anterior = tonumber(redis.call('HGET', KEYS[1], 'estado') or '0')
redis.call('HSET', KEYS[1], 'estado', 0, 'fallos', 0, 'abierto_hasta', 0, 'sonda_iniciada', 0)
redis.call('PEXPIRE', KEYS[1], 3600000)
return anterior
"#;

const CLAVE_CB_FALLO: &str = r#"
local estado = tonumber(redis.call('HGET', KEYS[1], 'estado') or '0')
local fallos = tonumber(redis.call('HGET', KEYS[1], 'fallos') or '0')
local abierto_hasta = tonumber(redis.call('HGET', KEYS[1], 'abierto_hasta') or '0')
local sonda = tonumber(redis.call('HGET', KEYS[1], 'sonda_iniciada') or '0')
local ahora = tonumber(ARGV[1])
local cooldown = tonumber(ARGV[2])
local umbral = tonumber(ARGV[3])
local anterior = estado
local abierto = 0
if estado == 0 then
  fallos = fallos + 1
  if fallos >= umbral then
    fallos = 0
    estado = 1
    abierto_hasta = ahora + cooldown
    sonda = 0
    abierto = 1
  end
elseif estado == 2 then
  fallos = 0
  estado = 1
  abierto_hasta = ahora + cooldown
  sonda = 0
  abierto = 1
end
redis.call('HSET', KEYS[1], 'estado', estado, 'fallos', fallos, 'abierto_hasta', abierto_hasta, 'sonda_iniciada', sonda)
redis.call('PEXPIRE', KEYS[1], math.max(cooldown * 10, 3600000))
return {anterior, estado, abierto}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermisoCircuito {
    pub permitido: bool,
    pub reintento_seg: u64,
    pub estado: u8,
    pub cambio_estado: bool,
}

#[derive(Clone)]
pub struct SharedStore {
    conn: ConnectionManager,
}

impl SharedStore {
    pub async fn conectar(url: &str) -> Result<Self, String> {
        let cliente = redis::Client::open(url).map_err(|error| error.to_string())?;
        let mut conn =
            tokio::time::timeout(Duration::from_secs(3), cliente.get_connection_manager())
                .await
                .map_err(|_| "timeout conectando a Redis".to_string())?
                .map_err(|error| error.to_string())?;
        let pong: String = tokio::time::timeout(
            Duration::from_secs(3),
            redis::cmd("PING").query_async(&mut conn),
        )
        .await
        .map_err(|_| "timeout en PING a Redis".to_string())?
        .map_err(|error| error.to_string())?;
        if pong != "PONG" {
            return Err(format!("respuesta inesperada de Redis: {pong}"));
        }
        Ok(Self { conn })
    }

    pub async fn consumir_rate_limit(
        &self,
        cubo: &str,
        sujeto: &str,
        limite: u32,
        ttl: Duration,
    ) -> Result<ResultadoLimite, String> {
        let ttl_seg = ttl.as_secs().max(1);
        let ahora = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duracion| duracion.as_secs())
            .unwrap_or(0);
        let mut conn = self.conn.clone();
        let script = Script::new(CLAVE_RATE);
        let valores: Vec<i64> = script
            .key(format!("gw:rl:{cubo}:{sujeto}"))
            .arg(ahora)
            .arg(ttl_seg)
            .invoke_async(&mut conn)
            .await
            .map_err(|error| error.to_string())?;
        let actual = valores.first().copied().unwrap_or(1).max(0) as u32;
        let restante_ttl = valores.get(1).copied().unwrap_or(ttl_seg as i64).max(1) as u64;
        if actual > limite {
            Ok(ResultadoLimite::Excedido {
                reintento_seg: restante_ttl,
                limite,
            })
        } else {
            Ok(ResultadoLimite::Permitido {
                restantes: limite - actual,
            })
        }
    }

    pub async fn circuit_permitir(
        &self,
        destino: &str,
        cooldown: Duration,
    ) -> Result<PermisoCircuito, String> {
        let ahora_ms = ahora_ms();
        let cooldown_ms = cooldown.as_millis().max(1) as i64;
        let mut conn = self.conn.clone();
        let valores: Vec<i64> = Script::new(CLAVE_CB_PERMITIR)
            .key(format!("gw:cb:{destino}"))
            .arg(ahora_ms)
            .arg(cooldown_ms)
            .invoke_async(&mut conn)
            .await
            .map_err(|error| error.to_string())?;
        Ok(PermisoCircuito {
            permitido: valores.first().copied().unwrap_or(0) != 0,
            reintento_seg: valores.get(1).copied().unwrap_or(1).max(1) as u64,
            estado: valores.get(2).copied().unwrap_or(0).clamp(0, 2) as u8,
            cambio_estado: valores.get(3).copied().unwrap_or(0) != 0,
        })
    }

    pub async fn circuit_exito(&self, destino: &str) -> Result<u8, String> {
        let mut conn = self.conn.clone();
        let anterior: i64 = Script::new(CLAVE_CB_EXITO)
            .key(format!("gw:cb:{destino}"))
            .invoke_async(&mut conn)
            .await
            .map_err(|error| error.to_string())?;
        Ok(anterior.clamp(0, 2) as u8)
    }

    pub async fn circuit_fallo(
        &self,
        destino: &str,
        umbral: u32,
        cooldown: Duration,
    ) -> Result<(u8, u8, bool), String> {
        let ahora_ms = ahora_ms();
        let cooldown_ms = cooldown.as_millis().max(1) as i64;
        let mut conn = self.conn.clone();
        let valores: Vec<i64> = Script::new(CLAVE_CB_FALLO)
            .key(format!("gw:cb:{destino}"))
            .arg(ahora_ms)
            .arg(cooldown_ms)
            .arg(umbral.max(1) as i64)
            .invoke_async(&mut conn)
            .await
            .map_err(|error| error.to_string())?;
        Ok((
            valores.first().copied().unwrap_or(0).clamp(0, 2) as u8,
            valores.get(1).copied().unwrap_or(0).clamp(0, 2) as u8,
            valores.get(2).copied().unwrap_or(0) != 0,
        ))
    }

    pub async fn ping(&self) -> bool {
        let mut conn = self.conn.clone();
        let pong: Result<String, _> = redis::cmd("PING").query_async(&mut conn).await;
        matches!(pong, Ok(valor) if valor == "PONG")
    }
}

fn ahora_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duracion| duracion.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_rechazar_url_invalida() {
        let error = tokio::runtime::Runtime::new()
            .expect("runtime")
            .block_on(SharedStore::conectar("no-es-una-url"));
        assert!(error.is_err());
    }

    #[test]
    fn debe_exponer_scripts_con_operaciones_atomicas() {
        assert!(CLAVE_RATE.contains("INCR"));
        assert!(CLAVE_CB_PERMITIR.contains("HSET"));
        assert!(CLAVE_CB_FALLO.contains("abierto_hasta"));
    }
}
