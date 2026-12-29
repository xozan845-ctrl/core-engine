//! Estado compartido del servicio (equivalente a la DI de NestJS, R-MS-3).

use crate::auth::{Capacidades, CapacidadesNoDisponible, UsuarioContexto};
use crate::config::Config;
use crate::db::Db;
use crate::errors::ApiError;
use crate::inteligencia::{InteligenciaNoDisponible, InteligenciaPort};
use crate::metrics::Metrics;
use crate::rabbit::Rabbit;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub metrics: Arc<Metrics>,
    pub rabbit: Option<Arc<Rabbit>>,
    pub inteligencia: Arc<dyn InteligenciaPort>,
    pub capacidades: Arc<dyn Capacidades>,
    pub db: Option<Arc<Db>>,
    pub inicio: Instant,
}

impl AppState {
    pub fn nueva(config: Config, metrics: Metrics) -> Self {
        Self {
            config: Arc::new(config),
            metrics: Arc::new(metrics),
            inteligencia: Arc::new(InteligenciaNoDisponible),
            capacidades: Arc::new(CapacidadesNoDisponible),
            db: None,
            rabbit: None,
            inicio: Instant::now(),
        }
    }

    pub fn con_dependencias(
        config: Config,
        metrics: Arc<Metrics>,
        inteligencia: Arc<dyn InteligenciaPort>,
        capacidades: Arc<dyn Capacidades>,
    ) -> Self {
        Self {
            config: Arc::new(config),
            metrics,
            inteligencia,
            capacidades,
            db: None,
            rabbit: None,
            inicio: Instant::now(),
        }
    }

    pub fn con_db(mut self, db: Arc<Db>) -> Self {
        self.db = Some(db);
        self
    }

    pub fn con_rabbit(mut self, rabbit: Arc<Rabbit>) -> Self {
        self.rabbit = Some(rabbit);
        self
    }

    pub fn rabbit(&self) -> Result<&Arc<Rabbit>, ApiError> {
        self.rabbit.as_ref().ok_or_else(ApiError::interno)
    }

    pub fn db(&self) -> Result<&Arc<Db>, ApiError> {
        self.db.as_ref().ok_or_else(ApiError::interno)
    }

    /// Equivalente a `CapabilityGuard`: admin global pasa; el resto exige
    /// tenant y consulta identity con fallo cerrado.
    pub async fn exigir_capacidades(
        &self,
        usuario: &UsuarioContexto,
        requeridas: &[&str],
    ) -> Result<(), ApiError> {
        if requeridas.is_empty() || usuario.es_admin_global() {
            return Ok(());
        }
        let tenant = usuario.tenant()?;
        let capacidades = self
            .capacidades
            .activas_en(tenant, usuario.negocio_id.as_deref(), requeridas)
            .await
            .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
        let activas: Vec<&str> = capacidades
            .iter()
            .filter(|fila| fila.activo && fila.empresa_id == tenant)
            .map(|fila| fila.capacidad_codigo.as_str())
            .collect();
        let faltantes: Vec<&str> = requeridas
            .iter()
            .copied()
            .filter(|capacidad| !activas.contains(capacidad))
            .collect();
        if !faltantes.is_empty() {
            return Err(ApiError::capacidad_no_activa(&faltantes, tenant));
        }
        Ok(())
    }
}
