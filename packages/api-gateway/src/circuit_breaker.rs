//! Circuit breaker por servicio de destino (ADR-0056).
//!
//! El estado vive en memoria y es por réplica, igual que el rate limit. Un
//! upstream que deja de aceptar conexiones se abre tras N fallos consecutivos;
//! pasada la ventana de enfriamiento se permite una única sonda (semiabierto)
//! y, si responde, el circuito se cierra. Los fallos son de transporte o
//! timeout: una respuesta HTTP, incluso 5xx, demuestra que el servicio está
//! alcanzable y no abre el circuito.

use crate::logs;
use crate::metrics::Metrics;
use crate::shared_store::SharedStore;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const GAUGE_ESTADO: &str = "core_engine_gateway_circuit_breaker_state";
const CONTADOR_ABIERTO: &str = "core_engine_gateway_circuit_breaker_open_total";
const CONTADOR_RECHAZADO: &str = "core_engine_gateway_circuit_breaker_rejected_total";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EstadoCircuito {
    Cerrado,
    Abierto,
    Semiabierto,
}

impl EstadoCircuito {
    fn valor(self) -> f64 {
        match self {
            Self::Cerrado => 0.0,
            Self::Abierto => 1.0,
            Self::Semiabierto => 2.0,
        }
    }

    fn nombre(self) -> &'static str {
        match self {
            Self::Cerrado => "cerrado",
            Self::Abierto => "abierto",
            Self::Semiabierto => "semiabierto",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permiso {
    Permitido,
    Rechazado { reintento_en_seg: u64 },
}

#[derive(Debug, Clone)]
struct Circuito {
    estado: EstadoCircuito,
    fallos: u32,
    abierto_hasta: Option<Instant>,
    sonda_iniciada: Option<Instant>,
}

impl Default for Circuito {
    fn default() -> Self {
        Self {
            estado: EstadoCircuito::Cerrado,
            fallos: 0,
            abierto_hasta: None,
            sonda_iniciada: None,
        }
    }
}

pub struct CircuitBreakers {
    habilitado: bool,
    umbral_fallos: u32,
    enfriamiento: Duration,
    circuitos: Mutex<HashMap<&'static str, Circuito>>,
    metrics: Arc<Metrics>,
}

impl CircuitBreakers {
    pub fn nueva(
        habilitado: bool,
        umbral_fallos: u32,
        enfriamiento: Duration,
        metrics: Arc<Metrics>,
    ) -> Self {
        Self {
            habilitado,
            umbral_fallos: umbral_fallos.max(1),
            enfriamiento,
            circuitos: Mutex::new(HashMap::new()),
            metrics,
        }
    }

    /// Registra el destino en estado cerrado para que el gauge exista desde el
    /// arranque, antes de la primera petición.
    pub fn inicializar(&self, destino: &'static str) {
        let mut circuitos = self.circuitos.lock().expect("circuito");
        let circuito = circuitos.entry(destino).or_default();
        self.registrar_gauge(destino, circuito.estado);
    }

    pub fn permitir(&self, destino: &'static str) -> Permiso {
        if !self.habilitado {
            return Permiso::Permitido;
        }
        let mut circuitos = self.circuitos.lock().expect("circuito");
        let ahora = Instant::now();
        let circuito = circuitos.entry(destino).or_default();
        match circuito.estado {
            EstadoCircuito::Cerrado => Permiso::Permitido,
            EstadoCircuito::Abierto => {
                let hasta = circuito.abierto_hasta.unwrap_or(ahora);
                if ahora >= hasta {
                    self.cambiar_estado(destino, circuito, EstadoCircuito::Semiabierto);
                    circuito.sonda_iniciada = Some(ahora);
                    Permiso::Permitido
                } else {
                    self.metrics.incrementar_contador(CONTADOR_RECHAZADO);
                    Permiso::Rechazado {
                        reintento_en_seg: segundos_hasta(hasta, ahora),
                    }
                }
            }
            EstadoCircuito::Semiabierto => {
                // Una sonda cancelada (cliente que se desconecta) no puede
                // dejar el circuito bloqueado para siempre: al vencer el
                // enfriamiento se permite otra.
                let vencida = circuito
                    .sonda_iniciada
                    .map(|inicio| ahora.duration_since(inicio) >= self.enfriamiento)
                    .unwrap_or(true);
                if vencida {
                    circuito.sonda_iniciada = Some(ahora);
                    Permiso::Permitido
                } else {
                    self.metrics.incrementar_contador(CONTADOR_RECHAZADO);
                    let hasta = circuito
                        .sonda_iniciada
                        .map(|inicio| inicio + self.enfriamiento)
                        .unwrap_or(ahora);
                    Permiso::Rechazado {
                        reintento_en_seg: segundos_hasta(hasta, ahora),
                    }
                }
            }
        }
    }

    pub fn registrar_exito(&self, destino: &'static str) {
        if !self.habilitado {
            return;
        }
        let mut circuitos = self.circuitos.lock().expect("circuito");
        let circuito = circuitos.entry(destino).or_default();
        circuito.fallos = 0;
        circuito.abierto_hasta = None;
        circuito.sonda_iniciada = None;
        self.cambiar_estado(destino, circuito, EstadoCircuito::Cerrado);
    }

    pub fn registrar_fallo(&self, destino: &'static str) {
        if !self.habilitado {
            return;
        }
        let mut circuitos = self.circuitos.lock().expect("circuito");
        let ahora = Instant::now();
        let circuito = circuitos.entry(destino).or_default();
        match circuito.estado {
            EstadoCircuito::Cerrado => {
                circuito.fallos = circuito.fallos.saturating_add(1);
                if circuito.fallos >= self.umbral_fallos {
                    circuito.fallos = 0;
                    circuito.abierto_hasta = Some(ahora + self.enfriamiento);
                    circuito.sonda_iniciada = None;
                    self.cambiar_estado(destino, circuito, EstadoCircuito::Abierto);
                    self.metrics.incrementar_contador(CONTADOR_ABIERTO);
                }
            }
            EstadoCircuito::Semiabierto => {
                circuito.fallos = 0;
                circuito.abierto_hasta = Some(ahora + self.enfriamiento);
                circuito.sonda_iniciada = None;
                self.cambiar_estado(destino, circuito, EstadoCircuito::Abierto);
                self.metrics.incrementar_contador(CONTADOR_ABIERTO);
            }
            EstadoCircuito::Abierto => {
                // Fallo tardío de una petición admitida antes de abrir: no se
                // extiende la ventana ni se cuenta dos veces.
            }
        }
    }

    pub fn estado(&self, destino: &str) -> EstadoCircuito {
        self.circuitos
            .lock()
            .expect("circuito")
            .get(destino)
            .map(|circuito| circuito.estado)
            .unwrap_or(EstadoCircuito::Cerrado)
    }

    /// Evalúa el circuito en Redis cuando hay almacén compartido; ante un
    /// fallo de Redis degrada al estado local de la réplica.
    pub async fn permitir_con(
        &self,
        shared: Option<&SharedStore>,
        destino: &'static str,
    ) -> Permiso {
        if !self.habilitado {
            return Permiso::Permitido;
        }
        let Some(store) = shared else {
            return self.permitir(destino);
        };
        match store.circuit_permitir(destino, self.enfriamiento).await {
            Ok(resultado) => {
                let estado = estado_desde_valor(resultado.estado);
                if resultado.cambio_estado {
                    self.registrar_gauge(destino, estado);
                    self.registrar_log_cambio(destino, estado_anterior(resultado.estado), estado);
                }
                if resultado.permitido {
                    Permiso::Permitido
                } else {
                    self.metrics.incrementar_contador(CONTADOR_RECHAZADO);
                    Permiso::Rechazado {
                        reintento_en_seg: resultado.reintento_seg,
                    }
                }
            }
            Err(error) => {
                logs::warn(
                    crate::config::NOMBRE_SERVICIO,
                    crate::campos! {
                        "msg": "Fallo el circuit breaker compartido; se usa memoria local",
                        "destino": destino,
                        "err": error,
                    },
                );
                self.permitir(destino)
            }
        }
    }

    pub async fn registrar_exito_con(&self, shared: Option<&SharedStore>, destino: &'static str) {
        if !self.habilitado {
            return;
        }
        let Some(store) = shared else {
            self.registrar_exito(destino);
            return;
        };
        match store.circuit_exito(destino).await {
            Ok(anterior) => {
                self.registrar_gauge(destino, EstadoCircuito::Cerrado);
                if anterior != 0 {
                    self.registrar_log_cambio(
                        destino,
                        estado_desde_valor(anterior),
                        EstadoCircuito::Cerrado,
                    );
                }
            }
            Err(error) => {
                logs::warn(
                    crate::config::NOMBRE_SERVICIO,
                    crate::campos! {
                        "msg": "Fallo el circuit breaker compartido; se usa memoria local",
                        "destino": destino,
                        "err": error,
                    },
                );
                self.registrar_exito(destino);
            }
        }
    }

    pub async fn registrar_fallo_con(&self, shared: Option<&SharedStore>, destino: &'static str) {
        if !self.habilitado {
            return;
        }
        let Some(store) = shared else {
            self.registrar_fallo(destino);
            return;
        };
        match store
            .circuit_fallo(destino, self.umbral_fallos, self.enfriamiento)
            .await
        {
            Ok((anterior, nuevo, abierto)) => {
                let estado_anterior = estado_desde_valor(anterior);
                let estado_nuevo = estado_desde_valor(nuevo);
                self.registrar_gauge(destino, estado_nuevo);
                if abierto {
                    self.metrics.incrementar_contador(CONTADOR_ABIERTO);
                    self.registrar_log_cambio(destino, estado_anterior, estado_nuevo);
                }
            }
            Err(error) => {
                logs::warn(
                    crate::config::NOMBRE_SERVICIO,
                    crate::campos! {
                        "msg": "Fallo el circuit breaker compartido; se usa memoria local",
                        "destino": destino,
                        "err": error,
                    },
                );
                self.registrar_fallo(destino);
            }
        }
    }

    fn registrar_log_cambio(
        &self,
        destino: &'static str,
        anterior: EstadoCircuito,
        nuevo: EstadoCircuito,
    ) {
        if anterior == nuevo {
            return;
        }
        let campos = crate::campos! {
            "msg": "circuit breaker cambio de estado",
            "evento": "CIRCUIT_BREAKER",
            "destino": destino,
            "estado_anterior": anterior.nombre(),
            "estado": nuevo.nombre(),
        };
        if nuevo == EstadoCircuito::Abierto {
            logs::warn(crate::config::NOMBRE_SERVICIO, campos);
        } else {
            logs::info(crate::config::NOMBRE_SERVICIO, campos);
        }
    }

    fn cambiar_estado(
        &self,
        destino: &'static str,
        circuito: &mut Circuito,
        nuevo: EstadoCircuito,
    ) {
        if circuito.estado == nuevo {
            return;
        }
        let anterior = circuito.estado.nombre();
        circuito.estado = nuevo;
        self.registrar_gauge(destino, nuevo);
        let campos = crate::campos! {
            "msg": "circuit breaker cambio de estado",
            "evento": "CIRCUIT_BREAKER",
            "destino": destino,
            "estado_anterior": anterior,
            "estado": nuevo.nombre(),
        };
        if nuevo == EstadoCircuito::Abierto {
            logs::warn(crate::config::NOMBRE_SERVICIO, campos);
        } else {
            logs::info(crate::config::NOMBRE_SERVICIO, campos);
        }
    }

    fn registrar_gauge(&self, destino: &str, estado: EstadoCircuito) {
        self.metrics.registrar_gauge_etiquetado(
            GAUGE_ESTADO,
            &[("destino", destino)],
            estado.valor(),
        );
    }
}

fn estado_desde_valor(valor: u8) -> EstadoCircuito {
    match valor {
        1 => EstadoCircuito::Abierto,
        2 => EstadoCircuito::Semiabierto,
        _ => EstadoCircuito::Cerrado,
    }
}

// `permitir_con` solo informa el estado nuevo; para el log inferimos el
// anterior a partir del cambio permitido (abierto -> semiabierto) o del fallo
// reportado por el script (semiabierto/cerrado -> abierto).
fn estado_anterior(nuevo: u8) -> EstadoCircuito {
    match nuevo {
        2 => EstadoCircuito::Abierto,
        1 => EstadoCircuito::Semiabierto,
        _ => EstadoCircuito::Cerrado,
    }
}

fn segundos_hasta(hasta: Instant, ahora: Instant) -> u64 {
    let restante = hasta.saturating_duration_since(ahora);
    restante.as_millis().div_ceil(1000).max(1) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn breaker(umbral: u32, enfriamiento_ms: u64) -> (CircuitBreakers, Arc<Metrics>) {
        let metrics = Arc::new(Metrics::nueva("api-gateway"));
        let breaker = CircuitBreakers::nueva(
            true,
            umbral,
            Duration::from_millis(enfriamiento_ms),
            metrics.clone(),
        );
        (breaker, metrics)
    }

    #[test]
    fn debe_abrir_el_circuito_tras_los_fallos_consecutivos() {
        let (breaker, metrics) = breaker(2, 1_000);
        breaker.inicializar("orders");

        assert_eq!(breaker.permitir("orders"), Permiso::Permitido);
        breaker.registrar_fallo("orders");
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Cerrado);

        assert_eq!(breaker.permitir("orders"), Permiso::Permitido);
        breaker.registrar_fallo("orders");
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Abierto);

        assert!(matches!(
            breaker.permitir("orders"),
            Permiso::Rechazado { reintento_en_seg } if reintento_en_seg >= 1
        ));
        let texto = metrics.texto();
        assert!(texto.contains("core_engine_gateway_circuit_breaker_state{destino=\"orders\"} 1"));
        assert!(texto.contains("core_engine_gateway_circuit_breaker_open_total 1"));
        assert!(texto.contains("core_engine_gateway_circuit_breaker_rejected_total 1"));
    }

    #[test]
    fn debe_cerrar_tras_una_sonda_exitosa() {
        let (breaker, metrics) = breaker(1, 20);
        breaker.registrar_fallo("orders");
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Abierto);

        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(breaker.permitir("orders"), Permiso::Permitido);
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Semiabierto);
        assert!(matches!(
            breaker.permitir("orders"),
            Permiso::Rechazado { .. }
        ));

        breaker.registrar_exito("orders");
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Cerrado);
        assert_eq!(breaker.permitir("orders"), Permiso::Permitido);
        assert!(metrics
            .texto()
            .contains("core_engine_gateway_circuit_breaker_state{destino=\"orders\"} 0"));
    }

    #[test]
    fn debe_reabrir_si_la_sonda_falla() {
        let (breaker, _) = breaker(1, 20);
        breaker.registrar_fallo("orders");
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(breaker.permitir("orders"), Permiso::Permitido);

        breaker.registrar_fallo("orders");
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Abierto);
        assert!(matches!(
            breaker.permitir("orders"),
            Permiso::Rechazado { .. }
        ));

        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(breaker.permitir("orders"), Permiso::Permitido);
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Semiabierto);
    }

    #[test]
    fn debe_aislar_el_estado_por_destino() {
        let (breaker, _) = breaker(1, 1_000);
        breaker.registrar_fallo("orders");
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Abierto);
        assert_eq!(breaker.estado("identity"), EstadoCircuito::Cerrado);
        assert_eq!(breaker.permitir("identity"), Permiso::Permitido);
    }

    #[test]
    fn debe_resetear_los_fallos_tras_un_exito() {
        let (breaker, _) = breaker(3, 1_000);
        breaker.registrar_fallo("orders");
        breaker.registrar_fallo("orders");
        breaker.registrar_exito("orders");
        breaker.registrar_fallo("orders");
        breaker.registrar_fallo("orders");
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Cerrado);

        breaker.registrar_fallo("orders");
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Abierto);
    }

    #[test]
    fn debe_permitir_siempre_si_esta_deshabilitado() {
        let metrics = Arc::new(Metrics::nueva("api-gateway"));
        let breaker = CircuitBreakers::nueva(false, 1, Duration::from_millis(10), metrics);
        for _ in 0..5 {
            assert_eq!(breaker.permitir("orders"), Permiso::Permitido);
            breaker.registrar_fallo("orders");
        }
        assert_eq!(breaker.estado("orders"), EstadoCircuito::Cerrado);
    }

    #[test]
    fn debe_redondear_el_reintento_hacia_arriba() {
        let (breaker, _) = breaker(1, 1_500);
        breaker.registrar_fallo("orders");
        assert!(matches!(
            breaker.permitir("orders"),
            Permiso::Rechazado {
                reintento_en_seg: 2
            }
        ));
    }
}
