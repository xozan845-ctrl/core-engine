//! Rate limit en memoria por sujeto, cubo y ventana fija.

use crate::config::Config;
use crate::errors::ApiError;
use crate::logs;
use crate::shared_store::SharedStore;
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Cota dura de claves para que una cabecera manipulada no agote la memoria.
const MAX_VENTANAS: usize = 10_000;

pub struct RateLimit {
    ventanas: Mutex<HashMap<String, (Instant, u32)>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResultadoLimite {
    Permitido { restantes: u32 },
    Excedido { reintento_seg: u64, limite: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cubo {
    Global,
    Login,
    Onboarding,
    Ready,
    Registro,
    Restablecer,
    RestablecerConfirmar,
    VerificarCorreo,
    ReenviarVerificacion,
    Usuario,
}

impl Cubo {
    pub fn nombre(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Login => "login",
            Self::Onboarding => "onboarding",
            Self::Ready => "ready",
            Self::Registro => "registro",
            Self::Restablecer => "restablecer",
            Self::RestablecerConfirmar => "restablecer-confirmar",
            Self::VerificarCorreo => "verificar-correo",
            Self::ReenviarVerificacion => "reenviar-verificacion",
            Self::Usuario => "usuario",
        }
    }

    pub fn limite(self, config: &Config) -> u32 {
        match self {
            Self::Global => config.rate_limit_global,
            Self::Login => config.rate_limit_login,
            Self::Onboarding => config.rate_limit_onboarding,
            Self::Ready => config.rate_limit_ready,
            Self::Registro => config.rate_limit_registro,
            Self::Restablecer => config.rate_limit_restablecer,
            Self::RestablecerConfirmar => config.rate_limit_restablecer_confirmar,
            Self::VerificarCorreo => config.rate_limit_verificar_correo,
            Self::ReenviarVerificacion => config.rate_limit_reenviar_verificacion,
            Self::Usuario => config.rate_limit_usuario,
        }
    }
}

/// Clasifica una petición no-media en el cubo de rate limit pre-auth que le
/// corresponde. La ruta y el método se comparan de forma exacta.
pub fn clasificar_cubo(metodo: &str, ruta: &str) -> Cubo {
    if ruta == "/ready" {
        return Cubo::Ready;
    }
    if es_login(metodo, ruta) {
        return Cubo::Login;
    }
    if es_onboarding(metodo, ruta) {
        return Cubo::Onboarding;
    }
    if metodo == "POST" {
        match ruta {
            "/api/v2/auth/registro" => return Cubo::Registro,
            "/api/v2/auth/restablecer-contrasena" => return Cubo::Restablecer,
            "/api/v2/auth/restablecer-contrasena/confirmar" => return Cubo::RestablecerConfirmar,
            "/api/v2/auth/verificar-correo" => return Cubo::VerificarCorreo,
            "/api/v2/auth/reenviar-verificacion" => return Cubo::ReenviarVerificacion,
            _ => {}
        }
    }
    Cubo::Global
}

/// Respuesta 429 común al rate limit pre-auth y post-auth.
pub fn respuesta_excedida(limite: u32, ventana_seg: u64, reintento_seg: u64) -> Response {
    let mut response = ApiError::nueva(
        "DEMASIADAS_PETICIONES",
        "Se excedio el limite de peticiones; intente de nuevo en unos segundos.",
        axum::http::StatusCode::TOO_MANY_REQUESTS,
    )
    .con_detalles(json!({
        "limite": limite,
        "ventana_seg": ventana_seg,
        "reintente_en_seg": reintento_seg,
    }))
    .into_response();
    response.headers_mut().insert(
        header::RETRY_AFTER,
        HeaderValue::from_str(&reintento_seg.to_string())
            .unwrap_or_else(|_| HeaderValue::from_static("1")),
    );
    if let Ok(valor) = HeaderValue::from_str(&limite.to_string()) {
        response.headers_mut().insert("x-ratelimit-limit", valor);
    }
    response
        .headers_mut()
        .insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
    response
}

impl RateLimit {
    pub fn nueva() -> Self {
        Self {
            ventanas: Mutex::new(HashMap::new()),
        }
    }

    /// Consume el límite en el almacén compartido cuando está configurado;
    /// si Redis falla se degrada al contador local para no perder protección.
    pub async fn consumir_compartido(
        &self,
        shared: Option<&SharedStore>,
        sujeto: &str,
        cubo: &str,
        limite: u32,
        ttl: Duration,
    ) -> ResultadoLimite {
        if let Some(store) = shared {
            match store.consumir_rate_limit(cubo, sujeto, limite, ttl).await {
                Ok(resultado) => return resultado,
                Err(error) => logs::warn(
                    crate::config::NOMBRE_SERVICIO,
                    crate::campos! {
                        "msg": "Fallo el rate limit compartido; se usa memoria local",
                        "err": error,
                    },
                ),
            }
        }
        self.consumir(sujeto, cubo, limite, ttl)
    }

    pub fn consumir(
        &self,
        sujeto: &str,
        cubo: &str,
        limite: u32,
        ttl: Duration,
    ) -> ResultadoLimite {
        let mut ventanas = self.ventanas.lock().expect("rate limit");
        let ahora = Instant::now();
        let indice = format!("{cubo}:{sujeto}");
        // Cota de memoria: sin proxy de confianza la clave es fija, pero con
        // proxy una cabecera manipulada podria crear claves sin fin. Se purgan
        // las ventanas vencidas y, si aun esta lleno, se expulsa solo la mas
        // antigua para no resetear las ventanas vigentes.
        if !ventanas.contains_key(&indice) && ventanas.len() >= MAX_VENTANAS {
            ventanas.retain(|_, (inicio, _)| ahora.duration_since(*inicio) < ttl);
            while ventanas.len() >= MAX_VENTANAS {
                let Some(clave_mas_antigua) = ventanas
                    .iter()
                    .min_by_key(|(_, (inicio, _))| *inicio)
                    .map(|(clave, _)| clave.clone())
                else {
                    break;
                };
                ventanas.remove(&clave_mas_antigua);
            }
        }
        let entrada = ventanas.entry(indice).or_insert((ahora, 0));
        if ahora.duration_since(entrada.0) >= ttl {
            *entrada = (ahora, 1);
        } else {
            entrada.1 += 1;
        }
        if entrada.1 > limite {
            let restante = ttl.saturating_sub(ahora.duration_since(entrada.0));
            ResultadoLimite::Excedido {
                reintento_seg: restante.as_secs().max(1),
                limite,
            }
        } else {
            ResultadoLimite::Permitido {
                restantes: limite - entrada.1,
            }
        }
    }
}

pub fn ip_de(headers: &HeaderMap, confiar_en_forwarded: bool) -> String {
    // Sin un proxy de confianza declarado, cualquier cabecera es spoofeable:
    // se usa un cubo único para el tráfico directo (dev) en vez de confiar en
    // X-Forwarded-For/X-Real-IP.
    if !confiar_en_forwarded {
        return "directo".to_string();
    }
    headers
        .get("x-real-ip")
        .and_then(|valor| valor.to_str().ok())
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .or_else(|| {
            headers
                .get("x-forwarded-for")
                .and_then(|valor| valor.to_str().ok())
                .and_then(|valor| valor.split(',').next())
                .map(str::trim)
                .filter(|valor| !valor.is_empty())
        })
        .map(str::to_string)
        .unwrap_or_else(|| "desconocida".to_string())
}

/// IP del cliente para auditoría de sesión. Solo confía en `X-Forwarded-For`
/// cuando el despliegue declara un proxy de confianza (`TRUST_FORWARDED_FOR`).
pub fn ip_cliente(headers: &HeaderMap, confiar_en_forwarded: bool) -> Option<String> {
    if !confiar_en_forwarded {
        return None;
    }
    headers
        .get("x-real-ip")
        .and_then(|valor| valor.to_str().ok())
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .map(str::to_string)
        .or_else(|| {
            headers
                .get("x-forwarded-for")
                .and_then(|valor| valor.to_str().ok())
                .and_then(|valor| valor.split(',').next())
                .map(str::trim)
                .filter(|valor| !valor.is_empty())
                .map(str::to_string)
        })
}

pub fn es_media_publica(metodo: &str, ruta: &str) -> bool {
    const PREFIJO: &str = "/api/v2/storage/public/objetos/";
    matches!(metodo, "GET" | "HEAD")
        && ruta
            .strip_prefix(PREFIJO)
            .map(|resto| !resto.is_empty() && !resto.contains('/'))
            .unwrap_or(false)
}

pub fn es_login(metodo: &str, ruta: &str) -> bool {
    metodo == "POST" && matches!(ruta, "/api/v2/auth/login" | "/api/v2/auth/token")
}

/// El onboarding crea una empresa; se limita más que el tráfico global.
pub fn es_onboarding(metodo: &str, ruta: &str) -> bool {
    metodo == "POST" && ruta == "/api/v2/onboarding"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_permitir_y_luego_exceder_el_limite() {
        let rate = RateLimit::nueva();
        let ttl = Duration::from_secs(60);
        assert!(matches!(
            rate.consumir("1.1.1.1", "global", 2, ttl),
            ResultadoLimite::Permitido { restantes: 1 }
        ));
        assert!(matches!(
            rate.consumir("1.1.1.1", "global", 2, ttl),
            ResultadoLimite::Permitido { restantes: 0 }
        ));
        assert!(matches!(
            rate.consumir("1.1.1.1", "global", 2, ttl),
            ResultadoLimite::Excedido { .. }
        ));
        assert!(matches!(
            rate.consumir("2.2.2.2", "global", 2, ttl),
            ResultadoLimite::Permitido { .. }
        ));
    }

    #[test]
    fn debe_ignorar_forwarded_sin_proxy_confiable() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "1.2.3.4, 10.0.0.1".parse().unwrap());
        assert_eq!(ip_cliente(&headers, false), None);
        assert_eq!(ip_de(&headers, false), "directo");
        assert_eq!(ip_cliente(&headers, true).as_deref(), Some("1.2.3.4"));
        assert_eq!(ip_de(&headers, true), "1.2.3.4");
        headers.insert("x-real-ip", "9.9.9.9".parse().unwrap());
        assert_eq!(ip_cliente(&headers, true).as_deref(), Some("9.9.9.9"));
        assert_eq!(ip_de(&headers, true), "9.9.9.9");
    }

    #[test]
    fn debe_clasificar_rutas() {
        assert!(es_media_publica("GET", "/api/v2/storage/public/objetos/x"));
        assert!(!es_media_publica(
            "POST",
            "/api/v2/storage/public/objetos/x"
        ));
        assert!(!es_media_publica(
            "GET",
            "/api/v2/storage/public/objetos/x/y"
        ));
        assert!(es_login("POST", "/api/v2/auth/login"));
        assert!(!es_login("POST", "/api/v2/auth/logout"));
        assert!(es_onboarding("POST", "/api/v2/onboarding"));
        assert!(!es_onboarding("GET", "/api/v2/onboarding"));
        assert_eq!(clasificar_cubo("POST", "/api/v2/auth/login"), Cubo::Login);
        assert_eq!(clasificar_cubo("POST", "/api/v2/auth/token"), Cubo::Login);
        assert_eq!(
            clasificar_cubo("POST", "/api/v2/onboarding"),
            Cubo::Onboarding
        );
        assert_eq!(clasificar_cubo("GET", "/ready"), Cubo::Ready);
        assert_eq!(
            clasificar_cubo("POST", "/api/v2/auth/registro"),
            Cubo::Registro
        );
        assert_eq!(
            clasificar_cubo("POST", "/api/v2/auth/restablecer-contrasena"),
            Cubo::Restablecer
        );
        assert_eq!(
            clasificar_cubo("POST", "/api/v2/auth/restablecer-contrasena/confirmar"),
            Cubo::RestablecerConfirmar
        );
        assert_eq!(
            clasificar_cubo("POST", "/api/v2/auth/verificar-correo"),
            Cubo::VerificarCorreo
        );
        assert_eq!(
            clasificar_cubo("POST", "/api/v2/auth/reenviar-verificacion"),
            Cubo::ReenviarVerificacion
        );
        assert_eq!(
            clasificar_cubo("GET", "/api/v2/auth/registro"),
            Cubo::Global
        );
        assert_eq!(clasificar_cubo("POST", "/api/v2/auth/logout"), Cubo::Global);
        assert_eq!(clasificar_cubo("GET", "/api/v2/orders"), Cubo::Global);
    }

    #[test]
    fn debe_exponer_nombre_y_limite_configurado_de_cada_cubo() {
        let config = Config::from_pairs([
            ("RATE_LIMIT_GLOBAL", "101"),
            ("RATE_LIMIT_LOGIN", "102"),
            ("RATE_LIMIT_ONBOARDING", "103"),
            ("RATE_LIMIT_READY", "104"),
            ("RATE_LIMIT_REGISTRO", "105"),
            ("RATE_LIMIT_RESTABLECER", "106"),
            ("RATE_LIMIT_RESTABLECER_CONFIRMAR", "107"),
            ("RATE_LIMIT_VERIFICAR_CORREO", "108"),
            ("RATE_LIMIT_REENVIAR_VERIFICACION", "109"),
            ("RATE_LIMIT_USUARIO", "110"),
        ])
        .expect("config");
        let cubos = [
            (Cubo::Global, "global", 101),
            (Cubo::Login, "login", 102),
            (Cubo::Onboarding, "onboarding", 103),
            (Cubo::Ready, "ready", 104),
            (Cubo::Registro, "registro", 105),
            (Cubo::Restablecer, "restablecer", 106),
            (Cubo::RestablecerConfirmar, "restablecer-confirmar", 107),
            (Cubo::VerificarCorreo, "verificar-correo", 108),
            (Cubo::ReenviarVerificacion, "reenviar-verificacion", 109),
            (Cubo::Usuario, "usuario", 110),
        ];
        for (cubo, nombre, limite) in cubos {
            assert_eq!(cubo.nombre(), nombre);
            assert_eq!(cubo.limite(&config), limite);
        }
    }

    #[test]
    fn debe_reiniciar_la_ventana_cuando_vence_el_ttl() {
        let rate = RateLimit::nueva();
        let ttl = Duration::from_millis(5);
        assert!(matches!(
            rate.consumir("1.1.1.1", "global", 2, ttl),
            ResultadoLimite::Permitido { restantes: 1 }
        ));
        assert!(matches!(
            rate.consumir("1.1.1.1", "global", 2, ttl),
            ResultadoLimite::Permitido { restantes: 0 }
        ));
        std::thread::sleep(Duration::from_millis(10));
        assert!(matches!(
            rate.consumir("1.1.1.1", "global", 2, ttl),
            ResultadoLimite::Permitido { restantes: 1 }
        ));
    }

    #[test]
    fn debe_separar_ventanas_por_sujeto() {
        let rate = RateLimit::nueva();
        let ttl = Duration::from_secs(60);
        assert!(matches!(
            rate.consumir("usuario-a", "usuario", 1, ttl),
            ResultadoLimite::Permitido { restantes: 0 }
        ));
        assert!(matches!(
            rate.consumir("usuario-b", "usuario", 1, ttl),
            ResultadoLimite::Permitido { restantes: 0 }
        ));
        assert!(matches!(
            rate.consumir("usuario-a", "usuario", 1, ttl),
            ResultadoLimite::Excedido { .. }
        ));
    }

    #[test]
    fn debe_expulsar_la_ventana_mas_antigua_sin_resetear_las_demas() {
        let rate = RateLimit::nueva();
        let ttl = Duration::from_secs(60);
        for indice in 0..(MAX_VENTANAS - 2) {
            assert!(matches!(
                rate.consumir(&format!("viejo-{indice}"), "global", 2, ttl),
                ResultadoLimite::Permitido { .. }
            ));
        }
        assert!(matches!(
            rate.consumir("reciente", "global", 2, ttl),
            ResultadoLimite::Permitido { restantes: 1 }
        ));
        assert!(matches!(
            rate.consumir("reciente", "global", 2, ttl),
            ResultadoLimite::Permitido { restantes: 0 }
        ));
        assert!(matches!(
            rate.consumir("ultimo", "global", 2, ttl),
            ResultadoLimite::Permitido { .. }
        ));
        assert!(matches!(
            rate.consumir("nueva", "global", 2, ttl),
            ResultadoLimite::Permitido { .. }
        ));
        assert!(
            matches!(
                rate.consumir("reciente", "global", 2, ttl),
                ResultadoLimite::Excedido { .. }
            ),
            "la ventana vigente no debe reiniciarse al expulsar la mas antigua"
        );
    }
}
