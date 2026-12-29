//! Estado compartido del servicio (equivalente a la DI de NestJS, R-MS-3).

use crate::config::Config;
use crate::db::Db;
use crate::metrics::Metrics;
use crate::plantillas_db::Plantillas;
use crate::rabbit::Rabbit;
use crate::webhooks::Webhooks;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub metrics: Arc<Metrics>,
    pub rabbit: Option<Arc<Rabbit>>,
    pub db: Option<Arc<Db>>,
    pub plantillas: Option<Arc<Plantillas>>,
    pub webhooks: Option<Arc<Webhooks>>,
}

impl AppState {
    pub fn nueva(config: Config, metrics: Metrics) -> Self {
        Self {
            config: Arc::new(config),
            metrics: Arc::new(metrics),
            db: None,
            plantillas: None,
            webhooks: None,
            rabbit: None,
        }
    }

    pub fn con_rabbit(mut self, rabbit: Arc<Rabbit>) -> Self {
        self.rabbit = Some(rabbit);
        self
    }

    pub fn rabbit(&self) -> Result<&Arc<Rabbit>, axum::http::StatusCode> {
        self.rabbit
            .as_ref()
            .ok_or(axum::http::StatusCode::SERVICE_UNAVAILABLE)
    }

    pub fn db(&self) -> Result<&Arc<Db>, axum::http::StatusCode> {
        self.db
            .as_ref()
            .ok_or(axum::http::StatusCode::SERVICE_UNAVAILABLE)
    }

    pub fn plantillas(&self) -> Result<&Arc<Plantillas>, axum::http::StatusCode> {
        self.plantillas
            .as_ref()
            .ok_or(axum::http::StatusCode::SERVICE_UNAVAILABLE)
    }

    pub fn webhooks(&self) -> Result<&Arc<Webhooks>, axum::http::StatusCode> {
        self.webhooks
            .as_ref()
            .ok_or(axum::http::StatusCode::SERVICE_UNAVAILABLE)
    }
}
