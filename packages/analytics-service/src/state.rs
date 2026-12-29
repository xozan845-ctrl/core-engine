//! Estado compartido del servicio.

use crate::auth::{Capacidades, CapacidadesNoDisponible};
use crate::config::Config;
use crate::db::Db;
use crate::errors::ApiError;
use crate::metrics::Metrics;
use crate::rabbit::Rabbit;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub metrics: Arc<Metrics>,
    pub rabbit: Option<Arc<Rabbit>>,
    pub capacidades: Arc<dyn Capacidades>,
    pub db: Option<Arc<Db>>,
    pub inicio: Instant,
}

impl AppState {
    pub fn nueva(config: Config, metrics: Metrics) -> Self {
        Self {
            config: Arc::new(config),
            metrics: Arc::new(metrics),
            capacidades: Arc::new(CapacidadesNoDisponible),
            db: None,
            rabbit: None,
            inicio: Instant::now(),
        }
    }

    pub fn con_dependencias(
        config: Config,
        metrics: Arc<Metrics>,
        capacidades: Arc<dyn Capacidades>,
        db: Arc<Db>,
    ) -> Self {
        Self {
            config: Arc::new(config),
            metrics,
            capacidades,
            db: Some(db),
            rabbit: None,
            inicio: Instant::now(),
        }
    }

    pub fn con_rabbit(mut self, rabbit: Arc<Rabbit>) -> Self {
        self.rabbit = Some(rabbit);
        self
    }

    pub fn rabbit(&self) -> Result<&Arc<Rabbit>, ApiError> {
        self.rabbit.as_ref().ok_or_else(ApiError::interno)
    }

    pub fn db(&self) -> Result<&Arc<Db>, ApiError> {
        self.db
            .as_ref()
            .ok_or_else(|| ApiError::servicio_no_disponible("base de datos no configurada"))
    }
}
