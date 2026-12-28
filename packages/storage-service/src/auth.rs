//! Contexto de usuario inyectado por el API Gateway.
//!
//! El servicio confía en las cabeceras `x-user-*` y `x-tenant`; la autorización
//! fina por fila la aplica RLS en PostgreSQL. `requerir_tenant` replica el
//! contrato de `tenant.ts` (bucket por organización, ADR-24).

use crate::errors::ApiError;
use axum::http::{HeaderMap, HeaderValue};

pub const ROLES: [&str; 9] = [
    "super_admin",
    "platform_admin",
    "empresario",
    "vendedor",
    "comprador",
    "logistica",
    "coordinador",
    "supervisor",
    "operativo",
];

pub const TENANT_HEADER: &str = "x-tenant";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsuarioContexto {
    pub user_id: String,
    pub email: String,
    pub rol: String,
    pub nombre: Option<String>,
    pub tenant_id: Option<String>,
    pub personal_id: Option<String>,
    pub participacion_porcentaje: Option<i64>,
    pub rol_empresa_id: Option<String>,
}

impl UsuarioContexto {
    pub fn desde_headers(headers: &HeaderMap) -> Option<Self> {
        let leer = |clave: &str| {
            headers
                .get(clave)
                .and_then(|valor| valor.to_str().ok())
                .map(|valor| valor.trim().to_string())
                .filter(|valor| !valor.is_empty())
        };
        let user_id = leer("x-user-id")?;
        let rol = leer("x-user-rol")?;
        if !ROLES.contains(&rol.as_str()) {
            return None;
        }
        Some(Self {
            user_id,
            email: leer("x-user-email").unwrap_or_default(),
            rol,
            nombre: leer("x-user-nombre"),
            tenant_id: leer(TENANT_HEADER),
            personal_id: leer("x-user-personal"),
            participacion_porcentaje: leer("x-user-participacion")
                .and_then(|valor| valor.parse().ok()),
            rol_empresa_id: leer("x-user-rol-empresa"),
        })
    }

    pub fn desde_headers_o_error(headers: &HeaderMap) -> Result<Self, ApiError> {
        Self::desde_headers(headers)
            .ok_or_else(|| ApiError::no_autorizado("Se requiere un token valido."))
    }

    pub fn exigir_roles(&self, roles: &[&str]) -> Result<(), ApiError> {
        if roles.contains(&self.rol.as_str()) || self.rol_empresa_id.is_some() {
            return Ok(());
        }
        Err(ApiError::acceso_denegado(format!(
            "Rol \"{}\" no tiene acceso a este recurso.",
            self.rol
        )))
    }

    pub fn tenant(&self) -> Result<&str, ApiError> {
        self.tenant_id
            .as_deref()
            .ok_or_else(|| ApiError::dominio("TENANT_REQUERIDO", "Se requiere una empresa activa."))
    }
}

/// Tenant activo obligatorio. Los roles globales pueden usar el tenant de
/// plataforma configurado explícitamente; nunca se inventa un bucket.
pub fn requerir_tenant(
    usuario: &UsuarioContexto,
    platform_tenant_id: Option<&str>,
) -> Result<String, ApiError> {
    if let Some(tenant) = &usuario.tenant_id {
        return Ok(tenant.clone());
    }
    if matches!(usuario.rol.as_str(), "super_admin" | "platform_admin") {
        if let Some(tenant) = platform_tenant_id.filter(|valor| es_uuid(valor)) {
            return Ok(tenant.to_string());
        }
    }
    Err(ApiError::dominio(
        "TENANT_REQUERIDO",
        "El almacenamiento requiere un tenant (cabecera x-tenant del token).",
    ))
}

/// Guard de clave interna (servicio→servicio): `x-internal-key` debe coincidir.
pub fn exigir_clave_interna(headers: &HeaderMap, clave: &str) -> Result<(), ApiError> {
    let recibida = headers
        .get("x-internal-key")
        .and_then(|valor| valor.to_str().ok());
    if clave.is_empty() || recibida != Some(clave) {
        return Err(ApiError::acceso_denegado("Clave interna invalida."));
    }
    Ok(())
}

pub fn header_uuid(headers: &HeaderMap, clave: &str) -> Option<String> {
    headers
        .get(clave)
        .and_then(|valor| valor.to_str().ok())
        .map(|valor| valor.trim().to_string())
        .filter(|valor| es_uuid(valor))
}

pub fn es_uuid(valor: &str) -> bool {
    uuid::Uuid::parse_str(valor).is_ok()
}

pub fn header_value(valor: &str) -> Option<HeaderValue> {
    HeaderValue::from_str(valor).ok()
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
            map.insert(*clave, HeaderValue::from_static(valor));
        }
        map
    }

    #[test]
    fn debe_leer_el_contexto_inyectado() {
        let usuario = UsuarioContexto::desde_headers(&headers(&[
            ("x-user-id", "u-1"),
            ("x-user-rol", "empresario"),
            ("x-tenant", "11111111-1111-4111-8111-111111111111"),
        ]))
        .expect("usuario");
        assert_eq!(usuario.rol, "empresario");
        assert_eq!(usuario.tenant(), Ok("11111111-1111-4111-8111-111111111111"));
    }

    #[test]
    fn debe_rechazar_roles_desconocidos() {
        assert!(UsuarioContexto::desde_headers(&headers(&[
            ("x-user-id", "u-1"),
            ("x-user-rol", "hacker"),
        ]))
        .is_none());
    }

    #[test]
    fn debe_exigir_tenant_salvo_admin_con_tenant_de_plataforma() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "platform_admin".into(),
            ..Default::default()
        };
        assert_eq!(
            requerir_tenant(&usuario, Some("22222222-2222-4222-8222-222222222222")),
            Ok("22222222-2222-4222-8222-222222222222".into())
        );
        assert!(requerir_tenant(&usuario, None).is_err());
    }

    #[test]
    fn debe_validar_la_clave_interna() {
        assert!(exigir_clave_interna(&headers(&[("x-internal-key", "k")]), "k").is_ok());
        assert!(exigir_clave_interna(&headers(&[("x-internal-key", "otra")]), "k").is_err());
        assert!(exigir_clave_interna(&HeaderMap::new(), "").is_err());
    }

    #[test]
    fn debe_reconocer_uuid() {
        assert!(es_uuid("11111111-1111-4111-8111-111111111111"));
        assert!(!es_uuid("no-uuid"));
    }
}
