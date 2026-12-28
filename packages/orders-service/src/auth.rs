//! Contexto de usuario inyectado por el API Gateway y guardas de autorización.
//!
//! Réplica de `usuarioDesdeHeaders`, `RolesGuard` y `ClaveInternaGuard`: el
//! servicio confía en las cabeceras `x-user-*` y `x-tenant`; la autorización
//! fina por fila la aplica RLS en PostgreSQL.

use crate::errors::ApiError;
use axum::http::HeaderMap;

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
    pub negocio_id: Option<String>,
    pub tienda_id: Option<String>,
    pub permisos: Vec<String>,
}

impl UsuarioContexto {
    /// Devuelve `None` si falta `x-user-id` o si el rol no es conocido.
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
            negocio_id: leer("x-negocio"),
            tienda_id: leer("x-user-tienda"),
            permisos: leer("x-user-permisos")
                .map(|valor| {
                    valor
                        .split(',')
                        .map(str::trim)
                        .filter(|permiso| !permiso.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
        })
    }

    pub fn desde_headers_o_error(headers: &HeaderMap) -> Result<Self, ApiError> {
        Self::desde_headers(headers)
            .ok_or_else(|| ApiError::no_autorizado("Se requiere un token valido."))
    }

    /// Equivalente a `RolesGuard`: exige contexto y rol permitido, salvo que el
    /// usuario tenga rol configurable con permisos declarados.
    pub fn exigir_roles(&self, roles: &[&str], permisos: &[&str]) -> Result<(), ApiError> {
        if roles.is_empty() || roles.contains(&self.rol.as_str()) {
            return Ok(());
        }
        if !permisos.is_empty()
            && permisos
                .iter()
                .all(|permiso| self.permisos.iter().any(|actual| actual == permiso))
        {
            return Ok(());
        }
        Err(ApiError::acceso_denegado(format!(
            "Rol \"{}\" no tiene acceso a este recurso.",
            self.rol
        )))
    }

    pub fn es_admin_global(&self) -> bool {
        self.rol == "super_admin" || self.rol == "platform_admin"
    }

    pub fn es_empresario_o_rol_configurable(&self) -> bool {
        self.rol == "empresario" || self.rol_empresa_id.is_some()
    }

    pub fn tenant(&self) -> Result<&str, ApiError> {
        self.tenant_id
            .as_deref()
            .ok_or_else(|| ApiError::dominio("TENANT_REQUERIDO", "Se requiere una empresa activa."))
    }

    /// Empresa sobre la que opera el actor. El empresario y los roles
    /// configurables solo pueden operar su tenant; el admin global indica
    /// `empresa_id` explícitamente.
    pub fn empresa_de(&self, solicitada: Option<&str>) -> Result<String, ApiError> {
        if self.es_empresario_o_rol_configurable() {
            let tenant = self
                .tenant_id
                .as_deref()
                .ok_or_else(|| ApiError::dominio("EMPRESA_REQUERIDA", "No hay empresa activa."))?;
            if let Some(pedida) = solicitada.filter(|valor| !valor.is_empty()) {
                if pedida != tenant {
                    return Err(ApiError::dominio(
                        "EMPRESA_NO_AUTORIZADA",
                        "No puedes operar otra empresa.",
                    ));
                }
            }
            return Ok(tenant.to_string());
        }
        solicitada
            .filter(|valor| !valor.is_empty())
            .map(ToString::to_string)
            .ok_or_else(|| ApiError::dominio("EMPRESA_REQUERIDA", "Indica empresa_id."))
    }

    /// Ejecuta una lectura interna con el contexto de servicio confiable.
    pub fn servicio_interno() -> Self {
        Self {
            user_id: "00000000-0000-0000-0000-000000000000".to_string(),
            email: String::new(),
            rol: "super_admin".to_string(),
            ..Default::default()
        }
    }
}

/// Equivalente a `ClaveInternaGuard`. La clave configurada es obligatoria.
pub fn exigir_clave_interna(headers: &HeaderMap, esperada: Option<&str>) -> Result<(), ApiError> {
    let recibida = headers
        .get("x-internal-key")
        .and_then(|valor| valor.to_str().ok())
        .unwrap_or("");
    let esperada = esperada.unwrap_or("");
    if esperada.is_empty() || recibida != esperada {
        return Err(ApiError::acceso_denegado("Clave interna invalida."));
    }
    Ok(())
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
    use axum::http::HeaderValue;

    fn headers(pares: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (clave, valor) in pares {
            map.insert(*clave, HeaderValue::from_static(valor));
        }
        map
    }

    #[test]
    fn debe_leer_el_contexto_inyectado_por_el_gateway() {
        let usuario = UsuarioContexto::desde_headers(&headers(&[
            ("x-user-id", "u-1"),
            ("x-user-email", "ana@test.dev"),
            ("x-user-rol", "comprador"),
            ("x-tenant", "t-1"),
            ("x-user-participacion", "25"),
            ("x-user-rol-empresa", "r-1"),
        ]))
        .expect("contexto");
        assert_eq!(usuario.user_id, "u-1");
        assert_eq!(usuario.rol, "comprador");
        assert_eq!(usuario.tenant_id.as_deref(), Some("t-1"));
        assert_eq!(usuario.participacion_porcentaje, Some(25));
        assert_eq!(usuario.rol_empresa_id.as_deref(), Some("r-1"));
    }

    #[test]
    fn debe_rechazar_roles_desconocidos_o_sin_user_id() {
        assert!(UsuarioContexto::desde_headers(&headers(&[
            ("x-user-id", "u-1"),
            ("x-user-rol", "hacker"),
        ]))
        .is_none());
        assert!(
            UsuarioContexto::desde_headers(&headers(&[("x-user-rol", "platform_admin")])).is_none()
        );
    }

    #[test]
    fn debe_denegar_un_rol_fuera_del_conjunto() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "comprador".into(),
            ..Default::default()
        };
        let error = usuario
            .exigir_roles(&["vendedor"], &["ordenes.leer"])
            .expect_err("403");
        assert_eq!(error.status, axum::http::StatusCode::FORBIDDEN);
        assert_eq!(error.codigo, "ACCESO_DENEGADO");
    }

    #[test]
    fn debe_permitir_un_rol_configurable_con_permisos_declarados() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "operativo".into(),
            rol_empresa_id: Some("r-1".into()),
            permisos: vec!["ordenes.leer".into()],
            ..Default::default()
        };
        assert!(usuario
            .exigir_roles(&["vendedor"], &["ordenes.leer"])
            .is_ok());
    }

    #[test]
    fn debe_resolver_la_empresa_del_actor() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "empresario".into(),
            tenant_id: Some("e-1".into()),
            ..Default::default()
        };
        assert_eq!(usuario.empresa_de(None).expect("empresa"), "e-1");
        assert_eq!(usuario.empresa_de(Some("e-1")).expect("empresa"), "e-1");
        assert_eq!(
            usuario.empresa_de(Some("e-2")).expect_err("otra").codigo,
            "EMPRESA_NO_AUTORIZADA"
        );
    }

    #[test]
    fn debe_exigir_la_clave_interna_configurada() {
        assert!(
            exigir_clave_interna(&headers(&[("x-internal-key", "secreto")]), Some("secreto"))
                .is_ok()
        );
        assert!(exigir_clave_interna(&headers(&[]), Some("secreto")).is_err());
        assert!(
            exigir_clave_interna(&headers(&[("x-internal-key", "otra")]), Some("secreto")).is_err()
        );
        assert!(exigir_clave_interna(&headers(&[("x-internal-key", "secreto")]), None).is_err());
    }
}
