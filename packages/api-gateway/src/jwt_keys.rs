//! Llavero JWT con `kid` y ventana de rotación (R-GW-3, R-DS-1).
//!
//! `JWT_SECRET` sigue siendo la clave heredada para tokens sin `kid`.
//! `JWT_KEYS` define un mapa `{kid: secreto}` y `JWT_ACTIVE_KID` elige la clave
//! con la que se firma. Los tokens con un `kid` desconocido se rechazan.

use jsonwebtoken::decode_header;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClavesJwt {
    activa_kid: Option<String>,
    activa_secreto: String,
    claves: HashMap<String, String>,
    legado: String,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ClavesError {
    #[error("JWT_KEYS debe ser un objeto JSON de secretos no vacios.")]
    Formato,
    #[error("JWT_ACTIVE_KID es obligatorio cuando se define JWT_KEYS.")]
    ActivaFaltante,
    #[error("JWT_ACTIVE_KID no existe en JWT_KEYS.")]
    ActivaDesconocida,
    #[error("JWT_ACTIVE_KID requiere JWT_KEYS.")]
    ActivaSinClaves,
}

impl ClavesError {
    pub fn variable(&self) -> &'static str {
        match self {
            Self::Formato => "JWT_KEYS",
            Self::ActivaFaltante | Self::ActivaDesconocida | Self::ActivaSinClaves => {
                "JWT_ACTIVE_KID"
            }
        }
    }
}

impl ClavesJwt {
    /// Configuración heredada: firma y verifica con `JWT_SECRET` sin `kid`.
    pub fn solo_legado(legado: impl Into<String>) -> Self {
        let legado = legado.into();
        Self {
            activa_kid: None,
            activa_secreto: legado.clone(),
            claves: HashMap::new(),
            legado,
        }
    }

    /// Construye el llavero desde `JWT_SECRET`, `JWT_KEYS` y `JWT_ACTIVE_KID`.
    pub fn desde_json(
        legado: impl Into<String>,
        claves_json: Option<&str>,
        activa: Option<&str>,
    ) -> Result<Self, ClavesError> {
        let legado = legado.into();
        let claves: HashMap<String, String> = match claves_json {
            Some(texto) => serde_json::from_str(texto).map_err(|_| ClavesError::Formato)?,
            None => HashMap::new(),
        };
        if claves_json.is_some() && claves.is_empty() {
            return Err(ClavesError::Formato);
        }
        if claves
            .iter()
            .any(|(kid, secreto)| kid.trim().is_empty() || secreto.trim().is_empty())
        {
            return Err(ClavesError::Formato);
        }
        let activa = activa.map(str::trim).filter(|valor| !valor.is_empty());
        match (claves.is_empty(), activa) {
            (true, Some(_)) => return Err(ClavesError::ActivaSinClaves),
            (false, None) => return Err(ClavesError::ActivaFaltante),
            _ => {}
        }
        let (activa_kid, activa_secreto) = match activa {
            Some(kid) => {
                let secreto = claves
                    .get(kid)
                    .ok_or(ClavesError::ActivaDesconocida)?
                    .clone();
                (Some(kid.to_string()), secreto)
            }
            None => (None, legado.clone()),
        };
        Ok(Self {
            activa_kid,
            activa_secreto,
            claves,
            legado,
        })
    }

    /// `(kid, secreto)` con el que se firman los tokens nuevos.
    pub fn firma_activa(&self) -> (Option<&str>, &str) {
        (self.activa_kid.as_deref(), &self.activa_secreto)
    }

    /// Secreto para verificar un token: por `kid` si lo trae, o el heredado.
    pub fn secreto_para(&self, token: &str) -> Option<&str> {
        let header = decode_header(token).ok()?;
        match header.kid.as_deref() {
            Some(kid) => self.claves.get(kid).map(String::as_str),
            None => Some(self.legado.as_str()),
        }
    }

    pub fn kid_activo(&self) -> Option<&str> {
        self.activa_kid.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};

    fn token(kid: Option<&str>, secreto: &str) -> String {
        let mut header = Header::new(Algorithm::HS256);
        header.kid = kid.map(str::to_string);
        encode(
            &header,
            &serde_json::json!({ "sub": "u-1" }),
            &EncodingKey::from_secret(secreto.as_bytes()).expect("clave"),
        )
        .expect("token")
    }

    #[test]
    fn debe_firmar_con_la_clave_activa_y_resolver_por_kid() {
        let claves = ClavesJwt::desde_json(
            "legado",
            Some(r#"{"vieja":"secreto-viejo","nueva":"secreto-nuevo"}"#),
            Some("nueva"),
        )
        .expect("claves");
        assert_eq!(claves.firma_activa(), (Some("nueva"), "secreto-nuevo"));
        assert_eq!(claves.kid_activo(), Some("nueva"));
        assert_eq!(
            claves.secreto_para(&token(Some("vieja"), "secreto-viejo")),
            Some("secreto-viejo")
        );
        assert_eq!(claves.secreto_para(&token(None, "legado")), Some("legado"));
    }

    #[test]
    fn debe_rechazar_kid_desconocido_y_tokens_mal_formados() {
        let claves = ClavesJwt::desde_json(
            "legado",
            Some(r#"{"nueva":"secreto-nuevo"}"#),
            Some("nueva"),
        )
        .expect("claves");
        assert_eq!(claves.secreto_para(&token(Some("otra"), "x")), None);
        assert_eq!(claves.secreto_para("no-es-un-jwt"), None);
    }

    #[test]
    fn debe_validar_la_configuracion_del_llavero() {
        assert_eq!(
            ClavesJwt::desde_json("legado", Some("{}"), None).expect_err("vacio"),
            ClavesError::Formato
        );
        assert_eq!(
            ClavesJwt::desde_json("legado", Some("no-json"), None).expect_err("json"),
            ClavesError::Formato
        );
        assert_eq!(
            ClavesJwt::desde_json("legado", Some(r#"{"k":" "}"#), Some("k")).expect_err("vacio"),
            ClavesError::Formato
        );
        assert_eq!(
            ClavesJwt::desde_json("legado", Some(r#"{"k":"s"}"#), None).expect_err("activa"),
            ClavesError::ActivaFaltante
        );
        assert_eq!(
            ClavesJwt::desde_json("legado", None, Some("k")).expect_err("sin claves"),
            ClavesError::ActivaSinClaves
        );
        assert_eq!(
            ClavesJwt::desde_json("legado", Some(r#"{"k":"s"}"#), Some("otra"))
                .expect_err("desconocida"),
            ClavesError::ActivaDesconocida
        );
    }

    #[test]
    fn debe_exponer_la_variable_invalida() {
        assert_eq!(ClavesError::Formato.variable(), "JWT_KEYS");
        assert_eq!(ClavesError::ActivaFaltante.variable(), "JWT_ACTIVE_KID");
        assert_eq!(ClavesError::ActivaDesconocida.variable(), "JWT_ACTIVE_KID");
        assert_eq!(ClavesError::ActivaSinClaves.variable(), "JWT_ACTIVE_KID");
    }

    #[test]
    fn debe_mantener_el_modo_heredado_sin_kid() {
        let claves = ClavesJwt::solo_legado("legado");
        assert_eq!(claves.firma_activa(), (None, "legado"));
        assert_eq!(claves.kid_activo(), None);
        assert_eq!(claves.secreto_para(&token(None, "legado")), Some("legado"));
        assert_eq!(claves.secreto_para(&token(Some("k"), "legado")), None);
    }
}
