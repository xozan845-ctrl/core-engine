//! Contexto mínimo de usuario inyectado por el gateway.

use axum::http::{HeaderMap, StatusCode};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsuarioContexto {
    pub user_id: String,
    pub rol: String,
    pub tenant_id: Option<String>,
}

impl UsuarioContexto {
    pub fn desde_headers(headers: &HeaderMap) -> Result<Self, StatusCode> {
        let valor = |clave: &str| {
            headers
                .get(clave)
                .and_then(|valor| valor.to_str().ok())
                .map(str::trim)
                .filter(|valor| !valor.is_empty())
                .map(str::to_string)
        };
        let user_id = valor("x-user-id").ok_or(StatusCode::UNAUTHORIZED)?;
        let rol = valor("x-user-rol").ok_or(StatusCode::UNAUTHORIZED)?;
        Ok(Self {
            user_id,
            rol,
            tenant_id: valor("x-tenant"),
        })
    }

    pub fn exigir_roles(&self, roles: &[&str]) -> Result<(), StatusCode> {
        if roles.contains(&self.rol.as_str()) {
            Ok(())
        } else {
            Err(StatusCode::FORBIDDEN)
        }
    }

    pub fn es_admin_global(&self) -> bool {
        self.rol == "super_admin" || self.rol == "platform_admin"
    }
}

pub const IDENTITY_SIGNATURE_HEADER: &str = "x-identity-signature";
pub const IDENTITY_TIMESTAMP_HEADER: &str = "x-identity-timestamp";
pub const IDENTITY_SIGNATURE_TTL_SECS: i64 = 300;

pub fn tiene_contexto_identidad(headers: &HeaderMap) -> bool {
    headers.contains_key("x-user-id") || headers.contains_key("x-user-rol")
}

fn carga_firma_identidad(
    headers: &HeaderMap,
    metodo: &str,
    ruta_query: &str,
    timestamp: &str,
) -> String {
    let mut identidad: Vec<(String, String)> = headers
        .iter()
        .filter_map(|(nombre, valor)| {
            let nombre = nombre.as_str();
            if nombre.starts_with("x-user-") || nombre == "x-tenant" || nombre == "x-negocio" {
                valor
                    .to_str()
                    .ok()
                    .map(|valor| (nombre.to_string(), valor.to_string()))
            } else {
                None
            }
        })
        .collect();
    identidad.sort_by(|a, b| a.0.cmp(&b.0));
    let mut carga = format!(
        "{metodo}\n{ruta_query}\n{timestamp}\n{}\n",
        headers
            .get("x-request-id")
            .and_then(|valor| valor.to_str().ok())
            .unwrap_or("")
    );
    for (nombre, valor) in identidad {
        carga.push_str(&nombre);
        carga.push(':');
        carga.push_str(&valor);
        carga.push('\n');
    }
    carga
}

fn iguales_firma(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diferencia = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diferencia |= x ^ y;
    }
    diferencia == 0
}

/// Verifica la firma HMAC-SHA256 de las cabeceras de identidad emitidas por el gateway.
pub fn firma_identidad_valida(
    headers: &HeaderMap,
    clave: &str,
    metodo: &str,
    ruta_query: &str,
    ahora: i64,
) -> bool {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;

    let Some(timestamp) = headers
        .get(IDENTITY_TIMESTAMP_HEADER)
        .and_then(|valor| valor.to_str().ok())
        .and_then(|valor| valor.trim().parse::<i64>().ok())
    else {
        return false;
    };
    if (ahora - timestamp).abs() > IDENTITY_SIGNATURE_TTL_SECS {
        return false;
    }
    let Some(firma) = headers
        .get(IDENTITY_SIGNATURE_HEADER)
        .and_then(|valor| valor.to_str().ok())
    else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(clave.as_bytes()) else {
        return false;
    };
    let carga = carga_firma_identidad(headers, metodo, ruta_query, &timestamp.to_string());
    mac.update(carga.as_bytes());
    let esperada = hex::encode(mac.finalize().into_bytes());
    iguales_firma(firma, &esperada)
}

/// Política de admisión de cabeceras de identidad para peticiones HTTP.
/// En producción (o si el servicio declara clave) exige firma válida y reciente.
pub fn firma_identidad_valida_request(
    headers: &HeaderMap,
    clave: Option<&str>,
    obligatoria: bool,
    metodo: &str,
    ruta_query: &str,
) -> bool {
    if !tiene_contexto_identidad(headers) {
        return true;
    }
    let Some(clave) = clave else {
        return !obligatoria;
    };
    let ahora = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duracion| duracion.as_secs() as i64)
        .unwrap_or(0);
    firma_identidad_valida(headers, clave, metodo, ruta_query, ahora)
}

#[cfg(test)]
mod firma_identidad_tests {
    use super::*;
    use axum::http::HeaderMap;

    fn cabeceras() -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("x-request-id", "req-1".parse().expect("header"));
        headers.insert("x-tenant", "t-1".parse().expect("header"));
        headers.insert("x-user-id", "u-1".parse().expect("header"));
        headers.insert("x-user-rol", "empresario".parse().expect("header"));
        headers.insert(
            IDENTITY_TIMESTAMP_HEADER,
            "1700000000".parse().expect("header"),
        );
        headers.insert(
            IDENTITY_SIGNATURE_HEADER,
            "806b2f320fa92e12167bdfbe07394d78b6837abbc1da664d6866aa1f2d39af0a"
                .parse()
                .expect("header"),
        );
        headers
    }

    #[test]
    fn debe_validar_firma_identidad_del_gateway() {
        let headers = cabeceras();
        assert!(firma_identidad_valida(
            &headers,
            "clave-de-prueba",
            "GET",
            "/api/v2/auth/me?x=1",
            1_700_000_000
        ));
    }

    #[test]
    fn debe_rechazar_firma_alterada_o_expirada() {
        let headers = cabeceras();
        assert!(!firma_identidad_valida(
            &headers,
            "clave-de-prueba",
            "GET",
            "/api/v2/otra",
            1_700_000_000
        ));
        assert!(!firma_identidad_valida(
            &headers,
            "clave-de-prueba",
            "GET",
            "/api/v2/auth/me?x=1",
            1_700_000_301
        ));
        assert!(!firma_identidad_valida(
            &headers,
            "otra-clave",
            "GET",
            "/api/v2/auth/me?x=1",
            1_700_000_000
        ));
        let mut alteradas = cabeceras();
        alteradas.insert("x-user-id", "u-2".parse().expect("header"));
        assert!(!firma_identidad_valida(
            &alteradas,
            "clave-de-prueba",
            "GET",
            "/api/v2/auth/me?x=1",
            1_700_000_000
        ));
    }

    #[test]
    fn debe_exigir_firma_cuando_es_obligatoria() {
        let headers = cabeceras();
        assert!(firma_identidad_valida_request(
            &HeaderMap::new(),
            None,
            true,
            "GET",
            "/api/v2/auth/me?x=1"
        ));
        assert!(!firma_identidad_valida_request(
            &headers,
            None,
            true,
            "GET",
            "/api/v2/auth/me?x=1"
        ));
        assert!(firma_identidad_valida_request(
            &headers,
            None,
            false,
            "GET",
            "/api/v2/auth/me?x=1"
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pares: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (clave, valor) in pares {
            map.insert(*clave, valor.parse().expect("header"));
        }
        map
    }

    #[test]
    fn debe_exigir_contexto_y_rol() {
        assert_eq!(
            UsuarioContexto::desde_headers(&HeaderMap::new()),
            Err(StatusCode::UNAUTHORIZED)
        );
        let actor = UsuarioContexto::desde_headers(&headers(&[
            ("x-user-id", "u-1"),
            ("x-user-rol", "platform_admin"),
            ("x-tenant", "t-1"),
        ]))
        .expect("actor");
        assert!(actor.exigir_roles(&["platform_admin"]).is_ok());
        assert_eq!(
            actor.exigir_roles(&["empresario"]),
            Err(StatusCode::FORBIDDEN)
        );
    }
}
