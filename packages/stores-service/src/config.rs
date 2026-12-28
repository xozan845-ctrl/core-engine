//! Configuración de runtime del servicio.
//!
//! Réplica de `@core/shared` (`PUERTOS`, `NOMBRE_SERVICIOS`) y de las reglas
//! R-MS-5: las variables críticas se validan al arrancar y el proceso falla
//! rápido si faltan.

use std::collections::HashMap;
use std::env;

/// Destinos cuyas claves internas usa este servicio (R-DS-5).
pub const INTERNAL_KEY_VARS: [(&str, &str); 7] = [
    ("identity", "INTERNAL_API_KEY_IDENTITY"),
    ("inventory", "INTERNAL_API_KEY_INVENTORY"),
    ("item", "INTERNAL_API_KEY_ITEM"),
    ("orders", "INTERNAL_API_KEY_ORDERS"),
    ("pricing", "INTERNAL_API_KEY_PRICING"),
    ("storage", "INTERNAL_API_KEY_STORAGE"),
    ("stores", "INTERNAL_API_KEY_STORES"),
];

pub const NOMBRE_SERVICIO: &str = "stores-service";
pub const PUERTO_STORES: u16 = 3003;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub puerto: u16,
    pub servicio: String,
    pub database_url: Option<String>,
    pub rabbitmq_url: Option<String>,
    pub internal_api_key: Option<String>,
    pub claves_internas: HashMap<String, String>,
    pub identity_signing_key: Option<String>,
    pub identidad_firma_obligatoria: bool,
    pub identity_service_url: String,
    pub storage_service_url: String,
    pub item_service_url: String,
    pub pricing_service_url: String,
    pub inventory_service_url: String,
    pub orders_service_url: String,
    pub platform_tenant_id: Option<String>,
    pub tema_herencia_ttl_ms: u64,
    pub internal_request_timeout_ms: u64,
}

impl Config {
    /// Carga la configuración del entorno. `DATABASE_URL` y `RABBITMQ_URL` son
    /// obligatorias en el arranque real; se exponen como `Option` para que los
    /// tests puedan construir la configuración sin infraestructura.
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_pairs(env::vars())
    }

    pub fn from_pairs<I, K, V>(vars: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let mut map = std::collections::HashMap::new();
        for (clave, valor) in vars {
            map.insert(clave.into(), valor.into());
        }
        let leer = |clave: &str| {
            map.get(clave)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let entero = |clave: &str, por_defecto: u64| match leer(clave) {
            Some(valor) => match valor.parse::<u64>() {
                Ok(numero) if numero > 0 => numero,
                _ => por_defecto,
            },
            None => por_defecto,
        };

        let puerto = match leer("PORT") {
            Some(valor) => valor
                .parse::<u16>()
                .map_err(|_| ConfigError::Invalida("PORT", valor))?,
            None => PUERTO_STORES,
        };

        let identidad_firma_obligatoria = leer("NODE_ENV")
            .map(|valor| valor.eq_ignore_ascii_case("production"))
            .unwrap_or(false);
        let identity_signing_key = leer("IDENTITY_SIGNING_KEY");
        if identidad_firma_obligatoria && identity_signing_key.is_none() {
            return Err(ConfigError::Faltante("IDENTITY_SIGNING_KEY"));
        }

        let produccion_interna = leer("NODE_ENV")
            .map(|valor| valor.eq_ignore_ascii_case("production"))
            .unwrap_or(false);
        let mut claves_internas = HashMap::new();
        for (destino, variable) in INTERNAL_KEY_VARS {
            match leer(variable) {
                Some(valor) => {
                    claves_internas.insert(destino.to_string(), valor);
                }
                None if produccion_interna => return Err(ConfigError::Faltante(variable)),
                None => {}
            }
        }
        let internal_api_key = claves_internas.get("stores").cloned();

        Ok(Self {
            puerto,
            servicio: leer("SERVICIO").unwrap_or_else(|| NOMBRE_SERVICIO.to_string()),
            database_url: leer("DATABASE_URL"),
            rabbitmq_url: leer("RABBITMQ_URL"),
            internal_api_key,
            claves_internas,
            identity_signing_key,
            identidad_firma_obligatoria,
            identity_service_url: leer("IDENTITY_SERVICE_URL")
                .unwrap_or_else(|| "http://identity-service:3001".to_string())
                .trim_end_matches('/')
                .to_string(),
            storage_service_url: leer("STORAGE_SERVICE_URL")
                .unwrap_or_else(|| "http://storage-service:3010".to_string())
                .trim_end_matches('/')
                .to_string(),
            item_service_url: leer("ITEM_SERVICE_URL")
                .unwrap_or_else(|| "http://item-service:3015".to_string())
                .trim_end_matches('/')
                .to_string(),
            pricing_service_url: leer("PRICING_SERVICE_URL")
                .unwrap_or_else(|| "http://pricing-service:3014".to_string())
                .trim_end_matches('/')
                .to_string(),
            inventory_service_url: leer("INVENTORY_SERVICE_URL")
                .unwrap_or_else(|| "http://inventory-service:3013".to_string())
                .trim_end_matches('/')
                .to_string(),
            orders_service_url: leer("ORDERS_SERVICE_URL")
                .unwrap_or_else(|| "http://orders-service:3004".to_string())
                .trim_end_matches('/')
                .to_string(),
            platform_tenant_id: leer("PLATFORM_TENANT_ID"),
            tema_herencia_ttl_ms: entero("TEMA_HERENCIA_TTL_MS", 60_000),
            internal_request_timeout_ms: entero("INTERNAL_REQUEST_TIMEOUT_MS", 3_000),
        })
    }

    /// Clave interna del destino (`INTERNAL_API_KEY_<DESTINO>`).
    pub fn clave_interna(&self, destino: &str) -> Option<String> {
        self.claves_internas.get(destino).cloned()
    }

    /// Verificación de arranque: sin dependencias críticas el servicio no se
    /// levanta, igual que `PgService` y `RabbitService`.
    pub fn validar_arranque(&self) -> Result<(), ConfigError> {
        if self.database_url.is_none() {
            return Err(ConfigError::Faltante("DATABASE_URL"));
        }
        if self.rabbitmq_url.is_none() {
            return Err(ConfigError::Faltante("RABBITMQ_URL"));
        }
        Ok(())
    }
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("{0} es obligatoria para arrancar el servicio.")]
    Faltante(&'static str),
    #[error("{0} tiene un valor invalido: {1}")]
    Invalida(&'static str, String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_usar_defaults_cuando_faltan_variables_opcionales() {
        let config = Config::from_pairs(Vec::<(&str, &str)>::new()).expect("config");
        assert_eq!(config.puerto, PUERTO_STORES);
        assert_eq!(config.servicio, NOMBRE_SERVICIO);
        assert_eq!(config.identity_service_url, "http://identity-service:3001");
        assert_eq!(config.storage_service_url, "http://storage-service:3010");
        assert_eq!(config.item_service_url, "http://item-service:3015");
        assert_eq!(config.pricing_service_url, "http://pricing-service:3014");
        assert_eq!(
            config.inventory_service_url,
            "http://inventory-service:3013"
        );
        assert_eq!(config.tema_herencia_ttl_ms, 60_000);
        assert_eq!(config.internal_request_timeout_ms, 3000);
        assert_eq!(config.database_url, None);
        assert_eq!(config.rabbitmq_url, None);
    }

    #[test]
    fn debe_leer_y_limpiar_las_variables_de_entorno() {
        let config = Config::from_pairs([
            ("PORT", "4003"),
            ("SERVICIO", " stores-service "),
            ("DATABASE_URL", "postgres://localhost/core"),
            ("RABBITMQ_URL", "amqp://localhost"),
            ("IDENTITY_SERVICE_URL", "http://identity:3001/"),
            ("STORAGE_SERVICE_URL", "http://storage:3010/"),
            ("ITEM_SERVICE_URL", "http://item:3015/"),
            ("PRICING_SERVICE_URL", "http://pricing:3014/"),
            ("INVENTORY_SERVICE_URL", "http://inventory:3013/"),
            ("PLATFORM_TENANT_ID", "t-plataforma"),
            ("TEMA_HERENCIA_TTL_MS", "1500"),
            ("INTERNAL_REQUEST_TIMEOUT_MS", "2500"),
        ])
        .expect("config");
        assert_eq!(config.puerto, 4003);
        assert_eq!(config.servicio, "stores-service");
        assert_eq!(
            config.database_url.as_deref(),
            Some("postgres://localhost/core")
        );
        assert_eq!(config.rabbitmq_url.as_deref(), Some("amqp://localhost"));
        assert_eq!(config.identity_service_url, "http://identity:3001");
        assert_eq!(config.storage_service_url, "http://storage:3010");
        assert_eq!(config.item_service_url, "http://item:3015");
        assert_eq!(config.pricing_service_url, "http://pricing:3014");
        assert_eq!(config.inventory_service_url, "http://inventory:3013");
        assert_eq!(config.platform_tenant_id.as_deref(), Some("t-plataforma"));
        assert_eq!(config.tema_herencia_ttl_ms, 1500);
        assert_eq!(config.internal_request_timeout_ms, 2500);
    }

    #[test]
    fn debe_rechazar_un_puerto_invalido() {
        let error = Config::from_pairs([("PORT", "abc")]).expect_err("puerto invalido");
        assert_eq!(error, ConfigError::Invalida("PORT", "abc".to_string()));
    }

    #[test]
    fn debe_fallar_el_arranque_sin_dependencias_criticas() {
        let config = Config::from_pairs(Vec::<(&str, &str)>::new()).expect("config");
        assert_eq!(
            config.validar_arranque(),
            Err(ConfigError::Faltante("DATABASE_URL"))
        );
        let config =
            Config::from_pairs([("DATABASE_URL", "postgres://localhost/core")]).expect("config");
        assert_eq!(
            config.validar_arranque(),
            Err(ConfigError::Faltante("RABBITMQ_URL"))
        );
    }

    #[test]
    fn debe_aceptar_el_arranque_con_las_dos_urls() {
        let config = Config::from_pairs([
            ("DATABASE_URL", "postgres://localhost/core"),
            ("RABBITMQ_URL", "amqp://localhost"),
        ])
        .expect("config");
        assert!(config.validar_arranque().is_ok());
    }
    #[test]
    fn debe_leer_claves_internas_por_destino() {
        let (destino, variable) = INTERNAL_KEY_VARS[0];
        let config = Config::from_pairs([(variable, "clave-destino")]).expect("config");
        assert_eq!(
            config.clave_interna(destino).as_deref(),
            Some("clave-destino")
        );
    }

    #[test]
    fn debe_exigir_claves_internas_por_destino_en_produccion() {
        let error = Config::from_pairs([
            ("NODE_ENV", "production"),
            ("JWT_SECRET", "secreto"),
            ("IDENTITY_SIGNING_KEY", "clave"),
        ])
        .expect_err("clave interna");
        assert_eq!(error, ConfigError::Faltante(INTERNAL_KEY_VARS[0].1));
    }
}
