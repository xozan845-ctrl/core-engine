//! Estado compartido del gateway.

use crate::circuit_breaker::CircuitBreakers;
use crate::config::Config;
use crate::metrics::Metrics;
use crate::proxy::{destinos, Destino};
use crate::rate_limit::RateLimit;
use crate::readiness::EstadoReadiness;
use crate::shared_store::SharedStore;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub metrics: Arc<Metrics>,
    pub rate: Arc<RateLimit>,
    pub circuito: Arc<CircuitBreakers>,
    pub shared: Option<SharedStore>,
    pub http: reqwest::Client,
    pub destinos: Arc<Vec<Destino>>,
    pub ready_cache: Arc<Mutex<Option<(Instant, EstadoReadiness)>>>,
    /// Serializa la evaluación de readiness para que varias peticiones
    /// concurrentes compartan un único fan-out (single-flight).
    pub ready_lock: Arc<tokio::sync::Mutex<()>>,
}

impl AppState {
    pub fn nueva(config: Config, metrics: Metrics) -> Self {
        let destinos = Arc::new(destinos(&config));
        let metrics = Arc::new(metrics);
        let circuito = Arc::new(CircuitBreakers::nueva(
            config.circuito_habilitado,
            config.circuito_umbral_fallos,
            Duration::from_millis(config.circuito_enfriamiento_ms),
            metrics.clone(),
        ));
        for destino in destinos.iter() {
            circuito.inicializar(destino.nombre);
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap_or_default();
        Self {
            config: Arc::new(config),
            metrics,
            rate: Arc::new(RateLimit::nueva()),
            circuito,
            shared: None,
            http,
            destinos,
            ready_cache: Arc::new(Mutex::new(None)),
            ready_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub fn con_shared(mut self, shared: SharedStore) -> Self {
        self.shared = Some(shared);
        self
    }
}
