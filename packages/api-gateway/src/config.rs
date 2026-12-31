//! Configuración del gateway (puerto, secreto JWT, destinos y diagnóstico).

use crate::jwt_keys::ClavesJwt;
use std::collections::HashMap;
use std::env;

pub const NOMBRE_SERVICIO: &str = "api-gateway";
pub const PUERTO_GATEWAY: u16 = 3000;

/// Nombres válidos en `PROXY_UPSTREAM_TIMEOUTS_MS`. El test de `proxy.rs`
/// comprueba que coincidan con los destinos reales para que un typo falle al
/// arrancar en vez de ignorarse en silencio.
pub const DESTINOS_CONOCIDOS: [&str; 14] = [
    "orders",
    "identity",
    "storage",
    "inventory",
    "pricing",
    "item",
    "stores",
    "logistics",
    "commissions",
    "finance",
    "field",
    "intelligence",
    "notifications",
    "analytics",
];

/// Clave HMAC de firma de identidad por destino (R-GW-3, R-DS-5).
pub const IDENTITY_SIGNING_VARS: [(&str, &str); 14] = [
    ("orders", "IDENTITY_SIGNING_KEY_ORDERS"),
    ("identity", "IDENTITY_SIGNING_KEY_IDENTITY"),
    ("storage", "IDENTITY_SIGNING_KEY_STORAGE"),
    ("inventory", "IDENTITY_SIGNING_KEY_INVENTORY"),
    ("pricing", "IDENTITY_SIGNING_KEY_PRICING"),
    ("item", "IDENTITY_SIGNING_KEY_ITEM"),
    ("stores", "IDENTITY_SIGNING_KEY_STORES"),
    ("logistics", "IDENTITY_SIGNING_KEY_LOGISTICS"),
    ("commissions", "IDENTITY_SIGNING_KEY_COMMISSIONS"),
    ("finance", "IDENTITY_SIGNING_KEY_FINANCE"),
    ("field", "IDENTITY_SIGNING_KEY_FIELD"),
    ("intelligence", "IDENTITY_SIGNING_KEY_INTELLIGENCE"),
    ("notifications", "IDENTITY_SIGNING_KEY_NOTIFICATIONS"),
    ("analytics", "IDENTITY_SIGNING_KEY_ANALYTICS"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub puerto: u16,
    pub servicio: String,
    /// Versión de la imagen, inyectada como `APP_VERSION` en el build del
    /// release. En local cae a la versión del crate.
    pub version: String,
    pub jwt_secret: String,
    pub jwt_claves: ClavesJwt,
    pub identity_signing_keys: HashMap<String, String>,
    pub internal_api_key: Option<String>,
    pub cors_origins: Vec<String>,
    pub diagnosticos_publicos: bool,
    pub ready_publico: bool,
    pub entorno: String,
    pub proxy_timeout_ms: u64,
    /// Overrides de timeout por destino; el resto usa `proxy_timeout_ms`.
    pub proxy_timeouts_ms: HashMap<String, u64>,
    /// Reintentos para métodos idempotentes ante fallo de conexión.
    pub proxy_reintentos: u32,
    /// Timeout para leer el cuerpo de la petición antes de responder 408.
    pub body_timeout_ms: u64,
    /// Tamaño máximo del cuerpo materializado en memoria antes de responder 413.
    pub max_body_bytes: usize,
    pub circuito_habilitado: bool,
    pub circuito_umbral_fallos: u32,
    pub circuito_enfriamiento_ms: u64,
    pub rate_limit_window_sec: u64,
    pub rate_limit_global: u32,
    pub rate_limit_login: u32,
    pub rate_limit_onboarding: u32,
    pub rate_limit_ready: u32,
    pub rate_limit_registro: u32,
    pub rate_limit_restablecer: u32,
    pub rate_limit_restablecer_confirmar: u32,
    pub rate_limit_verificar_correo: u32,
    pub rate_limit_reenviar_verificacion: u32,
    pub rate_limit_usuario: u32,
    pub ready_cache_ms: u64,
    /// Timeout por sonda del fan-out de `/ready`.
    pub ready_probe_timeout_ms: u64,
    /// Número de réplicas del gateway; con más de una exige `REDIS_URL`.
    pub gateway_replicas: u32,
    /// Redis compartido para rate limit y circuit breaker entre réplicas.
    pub redis_url: Option<String>,
    /// Si el gateway está detrás de un proxy de confianza, usa
    /// `X-Forwarded-For` para resolver la IP del cliente. Si no, ignora esa
    /// cabecera para evitar spoofing.
    pub confiar_en_forwarded: bool,
    pub identity_url: String,
    pub storage_url: String,
    pub item_url: String,
    pub inventory_url: String,
    pub pricing_url: String,
    pub stores_url: String,
    pub logistics_url: String,
    pub orders_url: String,
    pub commissions_url: String,
    pub finance_url: String,
    pub field_url: String,
    pub intelligence_url: String,
    pub analytics_url: String,
    pub notifications_url: String,
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_pairs(env::vars())
    }

    pub fn from_pairs<I, K, V>(vars: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let mut map = HashMap::new();
        for (clave, valor) in vars {
            map.insert(clave.into(), valor.into());
        }
        let leer = |clave: &str| {
            map.get(clave)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let produccion = leer("NODE_ENV")
            .map(|valor| valor.eq_ignore_ascii_case("production"))
            .unwrap_or(false);
        let jwt_secret = match leer("JWT_SECRET") {
            Some(valor) => valor,
            None if produccion => return Err(ConfigError::Faltante("JWT_SECRET")),
            None => "dev_secret".to_string(),
        };
        let jwt_keys = leer("JWT_KEYS");
        let jwt_active_kid = leer("JWT_ACTIVE_KID");
        let jwt_claves =
            ClavesJwt::desde_json(&jwt_secret, jwt_keys.as_deref(), jwt_active_kid.as_deref())
                .map_err(|error| ConfigError::Invalida(error.variable(), error.to_string()))?;
        let mut identity_signing_keys = HashMap::new();
        for (destino, variable) in IDENTITY_SIGNING_VARS {
            match leer(variable) {
                Some(valor) => {
                    identity_signing_keys.insert(destino.to_string(), valor);
                }
                None if produccion => return Err(ConfigError::Faltante(variable)),
                None => {}
            }
        }
        let puerto = match leer("PORT") {
            Some(valor) => valor
                .parse::<u16>()
                .map_err(|_| ConfigError::Invalida("PORT", valor))?,
            None => PUERTO_GATEWAY,
        };
        let proxy_timeout_ms = entero_positivo(
            leer("PROXY_UPSTREAM_TIMEOUT_MS"),
            30_000,
            "PROXY_UPSTREAM_TIMEOUT_MS",
        )?;
        let proxy_timeouts_ms = timeouts_por_destino(leer("PROXY_UPSTREAM_TIMEOUTS_MS"))?;
        let proxy_reintentos =
            entero_en_rango(leer("PROXY_RETRIES"), 1, 0, 3, "PROXY_RETRIES")? as u32;
        let body_timeout_ms = entero_en_rango(
            leer("BODY_TIMEOUT_MS"),
            15_000,
            1,
            600_000,
            "BODY_TIMEOUT_MS",
        )?;
        let max_body_bytes = entero_en_rango(
            leer("MAX_BODY_BYTES"),
            2_097_152,
            1,
            104_857_600,
            "MAX_BODY_BYTES",
        )? as usize;
        let circuito_habilitado = booleano(
            leer("CIRCUIT_BREAKER_ENABLED"),
            true,
            "CIRCUIT_BREAKER_ENABLED",
        )?;
        let circuito_umbral_fallos = entero_en_rango(
            leer("CIRCUIT_BREAKER_FAILURES"),
            5,
            1,
            100,
            "CIRCUIT_BREAKER_FAILURES",
        )? as u32;
        let circuito_enfriamiento_ms = entero_positivo(
            leer("CIRCUIT_BREAKER_COOLDOWN_MS"),
            30_000,
            "CIRCUIT_BREAKER_COOLDOWN_MS",
        )?;
        let rate_limit_window_sec = entero_en_rango(
            leer("RATE_LIMIT_WINDOW_SEC"),
            60,
            1,
            86_400,
            "RATE_LIMIT_WINDOW_SEC",
        )?;
        let rate_limit_global = limite_rate_limit(&leer, "RATE_LIMIT_GLOBAL", 300)?;
        let rate_limit_login = limite_rate_limit(&leer, "RATE_LIMIT_LOGIN", 10)?;
        let rate_limit_onboarding = limite_rate_limit(&leer, "RATE_LIMIT_ONBOARDING", 10)?;
        let rate_limit_ready = limite_rate_limit(&leer, "RATE_LIMIT_READY", 10)?;
        let rate_limit_registro = limite_rate_limit(&leer, "RATE_LIMIT_REGISTRO", 5)?;
        let rate_limit_restablecer = limite_rate_limit(&leer, "RATE_LIMIT_RESTABLECER", 5)?;
        let rate_limit_restablecer_confirmar =
            limite_rate_limit(&leer, "RATE_LIMIT_RESTABLECER_CONFIRMAR", 5)?;
        let rate_limit_verificar_correo =
            limite_rate_limit(&leer, "RATE_LIMIT_VERIFICAR_CORREO", 5)?;
        let rate_limit_reenviar_verificacion =
            limite_rate_limit(&leer, "RATE_LIMIT_REENVIAR_VERIFICACION", 5)?;
        let rate_limit_usuario = limite_rate_limit(&leer, "RATE_LIMIT_USUARIO", 300)?;
        let ready_cache_ms = entero_positivo(leer("READY_CACHE_MS"), 5_000, "READY_CACHE_MS")?;
        let ready_probe_timeout_ms = entero_en_rango(
            leer("READY_PROBE_TIMEOUT_MS"),
            1_500,
            100,
            10_000,
            "READY_PROBE_TIMEOUT_MS",
        )?;
        let gateway_replicas =
            entero_en_rango(leer("GATEWAY_REPLICAS"), 1, 1, 1_000, "GATEWAY_REPLICAS")? as u32;
        let redis_url = leer("REDIS_URL");
        if gateway_replicas > 1 && redis_url.is_none() {
            return Err(ConfigError::Faltante("REDIS_URL"));
        }
        let confiar_en_forwarded = leer("TRUST_FORWARDED_FOR")
            .map(|valor| valor.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        Ok(Self {
            puerto,
            servicio: leer("SERVICIO").unwrap_or_else(|| NOMBRE_SERVICIO.to_string()),
            version: leer("APP_VERSION").unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
            jwt_secret,
            jwt_claves,
            identity_signing_keys,
            internal_api_key: leer("INTERNAL_API_KEY"),
            cors_origins: leer("CORS_ORIGINS")
                .map(|valor| {
                    valor
                        .split(',')
                        .map(|o| o.trim().to_string())
                        .filter(|o| !o.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            diagnosticos_publicos: leer("DIAGNOSTICOS_PUBLICOS")
                .map(|v| v.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            ready_publico: leer("READY_PUBLIC")
                .map(|v| v.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            entorno: leer("ENTORNO").unwrap_or_default(),
            proxy_timeout_ms,
            proxy_timeouts_ms,
            proxy_reintentos,
            body_timeout_ms,
            max_body_bytes,
            circuito_habilitado,
            circuito_umbral_fallos,
            circuito_enfriamiento_ms,
            rate_limit_window_sec,
            rate_limit_global,
            rate_limit_login,
            rate_limit_onboarding,
            rate_limit_ready,
            rate_limit_registro,
            rate_limit_restablecer,
            rate_limit_restablecer_confirmar,
            rate_limit_verificar_correo,
            rate_limit_reenviar_verificacion,
            rate_limit_usuario,
            ready_cache_ms,
            ready_probe_timeout_ms,
            gateway_replicas,
            redis_url,
            confiar_en_forwarded,
            identity_url: url_servicio(&leer, "IDENTITY_SERVICE_URL", "identity", 3001),
            storage_url: url_servicio(&leer, "STORAGE_SERVICE_URL", "storage", 3010),
            item_url: url_servicio(&leer, "ITEM_SERVICE_URL", "item", 3015),
            inventory_url: url_servicio(&leer, "INVENTORY_SERVICE_URL", "inventory", 3013),
            pricing_url: url_servicio(&leer, "PRICING_SERVICE_URL", "pricing", 3014),
            stores_url: url_servicio(&leer, "STORES_SERVICE_URL", "stores", 3003),
            logistics_url: url_servicio(&leer, "LOGISTICS_SERVICE_URL", "logistics", 3005),
            orders_url: url_servicio(&leer, "ORDERS_SERVICE_URL", "orders", 3004),
            commissions_url: url_servicio(&leer, "COMMISSIONS_SERVICE_URL", "commissions", 3006),
            finance_url: url_servicio(&leer, "FINANCE_SERVICE_URL", "finance", 3007),
            field_url: url_servicio(&leer, "FIELD_SERVICE_URL", "field", 3008),
            intelligence_url: url_servicio(
                &leer,
                "INTELLIGENCE_SERVICE_URL",
                "market-intelligence",
                3009,
            ),
            notifications_url: url_servicio(
                &leer,
                "NOTIFICATIONS_SERVICE_URL",
                "notifications",
                3012,
            ),
            analytics_url: url_servicio(&leer, "ANALYTICS_SERVICE_URL", "analytics", 3016),
        })
    }

    pub fn timeout_para(&self, destino: &str) -> u64 {
        self.proxy_timeouts_ms
            .get(destino)
            .copied()
            .unwrap_or(self.proxy_timeout_ms)
    }

    pub fn clave_firma_identidad(&self, destino: &str) -> Option<&str> {
        self.identity_signing_keys.get(destino).map(String::as_str)
    }
}

fn url_servicio(
    leer: &impl Fn(&str) -> Option<String>,
    variable: &str,
    nombre: &str,
    puerto: u16,
) -> String {
    leer(variable)
        .unwrap_or_else(|| format!("http://{nombre}-service:{puerto}"))
        .trim_end_matches('/')
        .to_string()
}

fn entero_positivo(
    valor: Option<String>,
    por_defecto: u64,
    variable: &'static str,
) -> Result<u64, ConfigError> {
    entero_en_rango(valor, por_defecto, 1, u64::MAX, variable)
}

fn limite_rate_limit(
    leer: &impl Fn(&str) -> Option<String>,
    variable: &'static str,
    por_defecto: u64,
) -> Result<u32, ConfigError> {
    Ok(entero_en_rango(leer(variable), por_defecto, 1, 1_000_000, variable)? as u32)
}

fn entero_en_rango(
    valor: Option<String>,
    por_defecto: u64,
    minimo: u64,
    maximo: u64,
    variable: &'static str,
) -> Result<u64, ConfigError> {
    match valor {
        Some(valor) => valor
            .parse::<u64>()
            .ok()
            .filter(|numero| (minimo..=maximo).contains(numero))
            .ok_or(ConfigError::Invalida(variable, valor)),
        None => Ok(por_defecto),
    }
}

fn booleano(
    valor: Option<String>,
    por_defecto: bool,
    variable: &'static str,
) -> Result<bool, ConfigError> {
    let Some(valor) = valor else {
        return Ok(por_defecto);
    };
    let normalizado = valor.to_ascii_lowercase();
    match normalizado.as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(ConfigError::Invalida(variable, valor)),
    }
}

fn timeouts_por_destino(valor: Option<String>) -> Result<HashMap<String, u64>, ConfigError> {
    let Some(valor) = valor else {
        return Ok(HashMap::new());
    };
    let mapa: HashMap<String, u64> = serde_json::from_str(&valor)
        .map_err(|_| ConfigError::Invalida("PROXY_UPSTREAM_TIMEOUTS_MS", valor.clone()))?;
    for (destino, ms) in &mapa {
        if *ms == 0 {
            return Err(ConfigError::Invalida(
                "PROXY_UPSTREAM_TIMEOUTS_MS",
                format!("{destino}=0"),
            ));
        }
        if !DESTINOS_CONOCIDOS.contains(&destino.as_str()) {
            return Err(ConfigError::Invalida(
                "PROXY_UPSTREAM_TIMEOUTS_MS",
                format!("destino desconocido: {destino}"),
            ));
        }
    }
    Ok(mapa)
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("{0} es obligatoria en produccion.")]
    Faltante(&'static str),
    #[error("{0} tiene un valor invalido: {1}")]
    Invalida(&'static str, String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_usar_defaults_de_desarrollo() {
        let config = Config::from_pairs(Vec::<(&str, &str)>::new()).expect("config");
        assert_eq!(config.puerto, PUERTO_GATEWAY);
        assert_eq!(config.jwt_secret, "dev_secret");
        assert_eq!(config.version, env!("CARGO_PKG_VERSION"));
        assert_eq!(config.jwt_claves.firma_activa(), (None, "dev_secret"));
        assert_eq!(config.identity_url, "http://identity-service:3001");
        assert_eq!(config.analytics_url, "http://analytics-service:3016");
        assert_eq!(config.proxy_timeout_ms, 30_000);
        assert!(config.proxy_timeouts_ms.is_empty());
        assert_eq!(config.proxy_reintentos, 1);
        assert_eq!(config.body_timeout_ms, 15_000);
        assert_eq!(config.max_body_bytes, 2_097_152);
        assert!(config.circuito_habilitado);
        assert_eq!(config.circuito_umbral_fallos, 5);
        assert_eq!(config.circuito_enfriamiento_ms, 30_000);
        assert_eq!(config.timeout_para("orders"), 30_000);
        assert_eq!(config.ready_cache_ms, 5_000);
        assert_eq!(config.ready_probe_timeout_ms, 1_500);
        assert_eq!(config.gateway_replicas, 1);
        assert!(config.redis_url.is_none());
        assert_eq!(config.rate_limit_window_sec, 60);
        assert_eq!(config.rate_limit_global, 300);
        assert_eq!(config.rate_limit_login, 10);
        assert_eq!(config.rate_limit_onboarding, 10);
        assert_eq!(config.rate_limit_ready, 10);
        assert_eq!(config.rate_limit_registro, 5);
        assert_eq!(config.rate_limit_restablecer, 5);
        assert_eq!(config.rate_limit_restablecer_confirmar, 5);
        assert_eq!(config.rate_limit_verificar_correo, 5);
        assert_eq!(config.rate_limit_reenviar_verificacion, 5);
        assert_eq!(config.rate_limit_usuario, 300);
    }

    #[test]
    fn debe_leer_la_version_inyectada_en_la_imagen() {
        let config = Config::from_pairs([("APP_VERSION", "v1.16.2")]).expect("config con version");
        assert_eq!(config.version, "v1.16.2");
    }

    #[test]
    fn debe_exigir_jwt_en_produccion() {
        assert_eq!(
            Config::from_pairs([("NODE_ENV", "production")]).expect_err("jwt"),
            ConfigError::Faltante("JWT_SECRET")
        );
    }

    #[test]
    fn debe_exigir_claves_de_firma_de_identidad_en_produccion() {
        assert_eq!(
            Config::from_pairs([("NODE_ENV", "production"), ("JWT_SECRET", "secreto"),])
                .expect_err("firma"),
            ConfigError::Faltante("IDENTITY_SIGNING_KEY_ORDERS")
        );
        let mut vars = vec![("NODE_ENV", "production"), ("JWT_SECRET", "secreto")];
        for (_, variable) in IDENTITY_SIGNING_VARS {
            vars.push((variable, "clave"));
        }
        let config = Config::from_pairs(vars).expect("config");
        assert_eq!(config.clave_firma_identidad("identity"), Some("clave"));
    }

    #[test]
    fn debe_parsear_el_llavero_jwt_con_kid() {
        let config = Config::from_pairs([
            ("JWT_SECRET", "legado"),
            ("JWT_KEYS", r#"{"vieja":"s-vieja","nueva":"s-nueva"}"#),
            ("JWT_ACTIVE_KID", "nueva"),
        ])
        .expect("config");
        assert_eq!(config.jwt_claves.firma_activa(), (Some("nueva"), "s-nueva"));
    }

    #[test]
    fn debe_rechazar_un_llavero_jwt_invalido() {
        let error = Config::from_pairs([("JWT_KEYS", r#"{"k":"s"}"#)]).expect_err("activa");
        assert!(matches!(error, ConfigError::Invalida("JWT_ACTIVE_KID", _)));
    }

    #[test]
    fn debe_leer_urls_y_cors() {
        let config = Config::from_pairs([
            ("CORS_ORIGINS", "https://a.test, https://b.test"),
            ("IDENTITY_SERVICE_URL", "http://identity:4001/"),
            ("ENTORNO", "stage"),
        ])
        .expect("config");
        assert_eq!(
            config.cors_origins,
            vec!["https://a.test", "https://b.test"]
        );
        assert_eq!(config.identity_url, "http://identity:4001");
        assert_eq!(config.entorno, "stage");
    }

    #[test]
    fn debe_parsear_la_resiliencia_del_proxy() {
        let config = Config::from_pairs([
            ("PROXY_UPSTREAM_TIMEOUT_MS", "2000"),
            (
                "PROXY_UPSTREAM_TIMEOUTS_MS",
                r#"{"identity":500,"orders":8000}"#,
            ),
            ("PROXY_RETRIES", "2"),
            ("CIRCUIT_BREAKER_ENABLED", "false"),
            ("CIRCUIT_BREAKER_FAILURES", "3"),
            ("CIRCUIT_BREAKER_COOLDOWN_MS", "1500"),
        ])
        .expect("config");
        assert_eq!(config.proxy_timeout_ms, 2_000);
        assert_eq!(config.timeout_para("identity"), 500);
        assert_eq!(config.timeout_para("orders"), 8_000);
        assert_eq!(config.timeout_para("storage"), 2_000);
        assert_eq!(config.proxy_reintentos, 2);
        assert!(!config.circuito_habilitado);
        assert_eq!(config.circuito_umbral_fallos, 3);
        assert_eq!(config.circuito_enfriamiento_ms, 1_500);
    }

    #[test]
    fn debe_rechazar_timeouts_por_destino_invalidos() {
        for valor in ["no-json", r#"{"orders":0}"#, r#"{"otro":1000}"#] {
            let error = Config::from_pairs([("PROXY_UPSTREAM_TIMEOUTS_MS", valor)])
                .expect_err("timeout invalido");
            assert!(matches!(
                error,
                ConfigError::Invalida("PROXY_UPSTREAM_TIMEOUTS_MS", _)
            ));
        }
    }

    #[test]
    fn debe_rechazar_reintentos_fuera_de_rango() {
        for valor in ["-1", "4", "muchos"] {
            let error = Config::from_pairs([("PROXY_RETRIES", valor)]).expect_err("reintentos");
            assert!(matches!(error, ConfigError::Invalida("PROXY_RETRIES", _)));
        }
    }

    #[test]
    fn debe_rechazar_el_booleano_del_circuito_invalido() {
        let error = Config::from_pairs([("CIRCUIT_BREAKER_ENABLED", "si")]).expect_err("booleano");
        assert!(matches!(
            error,
            ConfigError::Invalida("CIRCUIT_BREAKER_ENABLED", _)
        ));
    }

    #[test]
    fn debe_exigir_redis_con_multiples_replicas_y_parsear_ready_timeout() {
        assert_eq!(
            Config::from_pairs([("GATEWAY_REPLICAS", "2")]).expect_err("redis"),
            ConfigError::Faltante("REDIS_URL")
        );
        let config = Config::from_pairs([
            ("GATEWAY_REPLICAS", "2"),
            ("REDIS_URL", "redis://redis:6379/0"),
            ("READY_PROBE_TIMEOUT_MS", "900"),
        ])
        .expect("config");
        assert_eq!(config.gateway_replicas, 2);
        assert_eq!(config.redis_url.as_deref(), Some("redis://redis:6379/0"));
        assert_eq!(config.ready_probe_timeout_ms, 900);
        for valor in ["0", "99", "10001", "lento"] {
            let error = Config::from_pairs([("READY_PROBE_TIMEOUT_MS", valor)])
                .expect_err("timeout invalido");
            assert!(matches!(
                error,
                ConfigError::Invalida("READY_PROBE_TIMEOUT_MS", _)
            ));
        }
    }

    #[test]
    fn debe_parsear_limites_y_ventana_de_rate_limit() {
        let config = Config::from_pairs([
            ("RATE_LIMIT_WINDOW_SEC", "30"),
            ("RATE_LIMIT_GLOBAL", "120"),
            ("RATE_LIMIT_LOGIN", "7"),
            ("RATE_LIMIT_ONBOARDING", "4"),
            ("RATE_LIMIT_READY", "8"),
            ("RATE_LIMIT_REGISTRO", "3"),
            ("RATE_LIMIT_RESTABLECER", "6"),
            ("RATE_LIMIT_RESTABLECER_CONFIRMAR", "2"),
            ("RATE_LIMIT_VERIFICAR_CORREO", "9"),
            ("RATE_LIMIT_REENVIAR_VERIFICACION", "1"),
            ("RATE_LIMIT_USUARIO", "90"),
        ])
        .expect("config");
        assert_eq!(config.rate_limit_window_sec, 30);
        assert_eq!(config.rate_limit_global, 120);
        assert_eq!(config.rate_limit_login, 7);
        assert_eq!(config.rate_limit_onboarding, 4);
        assert_eq!(config.rate_limit_ready, 8);
        assert_eq!(config.rate_limit_registro, 3);
        assert_eq!(config.rate_limit_restablecer, 6);
        assert_eq!(config.rate_limit_restablecer_confirmar, 2);
        assert_eq!(config.rate_limit_verificar_correo, 9);
        assert_eq!(config.rate_limit_reenviar_verificacion, 1);
        assert_eq!(config.rate_limit_usuario, 90);
    }

    #[test]
    fn debe_parsear_timeout_y_limite_de_cuerpo() {
        let config =
            Config::from_pairs([("BODY_TIMEOUT_MS", "2500"), ("MAX_BODY_BYTES", "1048576")])
                .expect("config");
        assert_eq!(config.body_timeout_ms, 2_500);
        assert_eq!(config.max_body_bytes, 1_048_576);
    }

    #[test]
    fn debe_rechazar_timeout_y_limite_de_cuerpo_invalidos() {
        for (variable, valor) in [
            ("BODY_TIMEOUT_MS", "0"),
            ("BODY_TIMEOUT_MS", "600001"),
            ("BODY_TIMEOUT_MS", "pronto"),
            ("MAX_BODY_BYTES", "0"),
            ("MAX_BODY_BYTES", "104857601"),
            ("MAX_BODY_BYTES", "mucho"),
        ] {
            let error = Config::from_pairs([(variable, valor)]).expect_err("cuerpo invalido");
            match &error {
                ConfigError::Invalida(nombre, _) if *nombre == variable => {}
                otro => panic!("{variable}={valor}: {otro:?}"),
            }
        }
    }

    #[test]
    fn debe_rechazar_limites_de_rate_limit_invalidos() {
        for (variable, valor) in [
            ("RATE_LIMIT_WINDOW_SEC", "0"),
            ("RATE_LIMIT_WINDOW_SEC", "86401"),
            ("RATE_LIMIT_WINDOW_SEC", "pronto"),
            ("RATE_LIMIT_GLOBAL", "0"),
            ("RATE_LIMIT_GLOBAL", "1000001"),
            ("RATE_LIMIT_LOGIN", "-1"),
            ("RATE_LIMIT_ONBOARDING", "abc"),
            ("RATE_LIMIT_READY", "0"),
            ("RATE_LIMIT_REGISTRO", "0"),
            ("RATE_LIMIT_RESTABLECER", "0"),
            ("RATE_LIMIT_RESTABLECER_CONFIRMAR", "mucho"),
            ("RATE_LIMIT_VERIFICAR_CORREO", "0"),
            ("RATE_LIMIT_REENVIAR_VERIFICACION", "0"),
            ("RATE_LIMIT_USUARIO", "0"),
        ] {
            let error = Config::from_pairs([(variable, valor)]).expect_err("rate limit invalido");
            match &error {
                ConfigError::Invalida(nombre, _) if *nombre == variable => {}
                otro => panic!("{variable}={valor}: {otro:?}"),
            }
        }
    }

    #[test]
    fn debe_rechazar_umbral_y_enfriamiento_invalidos() {
        let umbral = Config::from_pairs([("CIRCUIT_BREAKER_FAILURES", "0")]).expect_err("umbral");
        assert!(matches!(
            umbral,
            ConfigError::Invalida("CIRCUIT_BREAKER_FAILURES", _)
        ));
        let enfriamiento =
            Config::from_pairs([("CIRCUIT_BREAKER_COOLDOWN_MS", "0")]).expect_err("enfriamiento");
        assert!(matches!(
            enfriamiento,
            ConfigError::Invalida("CIRCUIT_BREAKER_COOLDOWN_MS", _)
        ));
    }
}
