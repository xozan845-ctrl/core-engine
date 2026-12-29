//! Primitivas de autenticación: JWT HS256 compatible con Supabase, bcrypt y
//! contexto de usuario inyectado por el gateway.
//!
//! Réplica de `packages/shared/src/auth/jwt.utils.ts` y del contrato de
//! `identity.sesiones` (R-GW-4): el refresh lleva `jti` para poder revocarlo.

use crate::errors::ApiError;
use crate::jwt_keys::ClavesJwt;
use axum::http::HeaderMap;
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};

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

pub const ROLES_REGISTRABLES: [&str; 2] = ["empresario", "comprador"];

pub const ROLES_LOGISTICA: [&str; 6] = [
    "empresario",
    "platform_admin",
    "logistica",
    "coordinador",
    "supervisor",
    "operativo",
];

pub const BCRYPT_COST: u32 = 10;
const CONTRASENA_MIN: usize = 12;
const CONTRASENA_MAX: usize = 128;
const CONTRASENAS_PROHIBIDAS: [&str; 9] = [
    "password",
    "contrasena",
    "contraseña",
    "123456",
    "qwerty",
    "letmein",
    "bienvenido",
    "welcome",
    "coreengine",
];

/// Política de contraseñas del servicio. Se aplica en registro, alta de
/// usuarios, cambio de contraseña y restablecimiento.
pub fn validar_contrasena(contrasena: &str, correo: &str, nombre: &str) -> Result<(), ApiError> {
    let longitud = contrasena.chars().count();
    if !(CONTRASENA_MIN..=CONTRASENA_MAX).contains(&longitud) {
        return Err(ApiError::dominio(
            "CONTRASENA_DEBIL",
            format!(
                "La contrasena debe tener entre {CONTRASENA_MIN} y {CONTRASENA_MAX} caracteres."
            ),
        ));
    }
    let tiene_mayuscula = contrasena.chars().any(char::is_uppercase);
    let tiene_minuscula = contrasena.chars().any(char::is_lowercase);
    let tiene_digito = contrasena.chars().any(|c| c.is_ascii_digit());
    let tiene_simbolo = contrasena
        .chars()
        .any(|c| !c.is_ascii_alphanumeric() && !c.is_whitespace());
    if !(tiene_mayuscula && tiene_minuscula && tiene_digito && tiene_simbolo) {
        return Err(ApiError::dominio(
            "CONTRASENA_DEBIL",
            "La contrasena debe incluir mayuscula, minuscula, numero y simbolo.",
        ));
    }
    let minuscula = contrasena.to_lowercase();
    let correo = correo.trim().to_lowercase();
    let local = correo.split('@').next().unwrap_or("");
    if local.chars().count() >= 3 && minuscula.contains(local) {
        return Err(ApiError::dominio(
            "CONTRASENA_DEBIL",
            "La contrasena no puede contener tu correo.",
        ));
    }
    let nombre = nombre.trim().to_lowercase();
    if nombre.chars().count() >= 3 && minuscula.contains(&nombre) {
        return Err(ApiError::dominio(
            "CONTRASENA_DEBIL",
            "La contrasena no puede contener tu nombre.",
        ));
    }
    if CONTRASENAS_PROHIBIDAS
        .iter()
        .any(|prohibida| minuscula.contains(prohibida))
    {
        return Err(ApiError::dominio(
            "CONTRASENA_DEBIL",
            "Esa contrasena es demasiado comun.",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TokenPayload {
    pub sub: String,
    pub email: String,
    pub rol: String,
    pub tipo: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nombre: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub participacion_porcentaje: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rol_empresa_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negocio_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tienda_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logistics_company_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permisos: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jti: Option<String>,
    #[serde(default)]
    pub iat: i64,
    #[serde(default)]
    pub exp: i64,
}

/// Contexto mínimo del usuario autenticado para emitir tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsuarioToken {
    pub id: String,
    pub email: String,
    pub rol: String,
    pub nombre: String,
    pub tenant_id: Option<String>,
    pub personal_id: Option<String>,
    pub participacion_porcentaje: Option<i64>,
    pub rol_empresa_id: Option<String>,
    pub negocio_id: Option<String>,
    pub tienda_id: Option<String>,
    pub logistics_company_id: Option<String>,
    pub permisos: Vec<String>,
}

impl UsuarioToken {
    pub fn nuevo(id: impl Into<String>, email: impl Into<String>, rol: impl Into<String>) -> Self {
        let email = email.into();
        Self {
            id: id.into(),
            nombre: email.clone(),
            email,
            rol: rol.into(),
            tenant_id: None,
            personal_id: None,
            participacion_porcentaje: None,
            rol_empresa_id: None,
            negocio_id: None,
            tienda_id: None,
            logistics_company_id: None,
            permisos: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct UsuarioSesion {
    pub id: String,
    pub nombre: String,
    pub correo: String,
    pub rol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub personal_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub participacion_porcentaje: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rol_empresa_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negocio_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tienda_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logistics_company_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permisos: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_objeto_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Sesion {
    pub access_token: String,
    pub refresh_token: String,
    pub expira_en: u64,
    pub usuario: UsuarioSesion,
}

fn base_payload(usuario: &UsuarioToken, tipo: &str, ttl_segundos: u64) -> TokenPayload {
    let ahora = chrono::Utc::now().timestamp();
    TokenPayload {
        sub: usuario.id.clone(),
        email: usuario.email.clone(),
        rol: usuario.rol.clone(),
        tipo: tipo.to_string(),
        nombre: Some(usuario.nombre.clone()),
        tenant_id: usuario.tenant_id.clone(),
        personal_id: usuario.personal_id.clone(),
        participacion_porcentaje: usuario.participacion_porcentaje,
        rol_empresa_id: usuario.rol_empresa_id.clone(),
        negocio_id: usuario.negocio_id.clone(),
        tienda_id: usuario.tienda_id.clone(),
        logistics_company_id: usuario.logistics_company_id.clone(),
        permisos: usuario.permisos.clone(),
        jti: None,
        iat: ahora,
        exp: ahora + ttl_segundos as i64,
    }
}

pub fn crear_access_token(
    usuario: &UsuarioToken,
    claves: &ClavesJwt,
    ttl_segundos: u64,
) -> Result<String, ApiError> {
    let payload = base_payload(usuario, "access", ttl_segundos);
    let (kid, secreto) = claves.firma_activa();
    let mut header = Header::new(Algorithm::HS256);
    header.kid = kid.map(str::to_string);
    let clave = EncodingKey::from_secret(secreto.as_bytes()).map_err(|_| ApiError::interno())?;
    encode(&header, &payload, &clave).map_err(|_| ApiError::interno())
}

pub fn crear_refresh_token(
    usuario: &UsuarioToken,
    claves: &ClavesJwt,
    ttl_segundos: u64,
    jti: &str,
) -> Result<String, ApiError> {
    let mut payload = base_payload(usuario, "refresh", ttl_segundos);
    payload.jti = Some(jti.to_string());
    let (kid, secreto) = claves.firma_activa();
    let mut header = Header::new(Algorithm::HS256);
    header.kid = kid.map(str::to_string);
    let clave = EncodingKey::from_secret(secreto.as_bytes()).map_err(|_| ApiError::interno())?;
    encode(&header, &payload, &clave).map_err(|_| ApiError::interno())
}

pub fn verificar_token(token: &str, claves: &ClavesJwt) -> Result<TokenPayload, ApiError> {
    let secreto = claves
        .secreto_para(token)
        .ok_or_else(|| ApiError::no_autorizado("El token es invalido o expiro."))?;
    let mut validacion = Validation::new(Algorithm::HS256);
    validacion.validate_exp = true;
    let clave = DecodingKey::from_secret(secreto.as_bytes())
        .map_err(|_| ApiError::no_autorizado("El token es invalido o expiro."))?;
    decode::<TokenPayload>(token, &clave, &validacion)
        .map(|datos| datos.claims)
        .map_err(|_| ApiError::no_autorizado("El token es invalido o expiro."))
}

/// Crea una sesión completa. `expira_en` es el TTL del access token en
/// segundos (el contrato TS devuelve 900, no un timestamp).
pub fn crear_sesion(
    usuario: &UsuarioToken,
    claves: &ClavesJwt,
    access_ttl: u64,
    refresh_ttl: u64,
    jti: &str,
) -> Result<Sesion, ApiError> {
    Ok(Sesion {
        access_token: crear_access_token(usuario, claves, access_ttl)?,
        refresh_token: crear_refresh_token(usuario, claves, refresh_ttl, jti)?,
        expira_en: access_ttl,
        usuario: UsuarioSesion {
            id: usuario.id.clone(),
            nombre: usuario.nombre.clone(),
            correo: usuario.email.clone(),
            rol: usuario.rol.clone(),
            tenant_id: usuario.tenant_id.clone(),
            personal_id: usuario.personal_id.clone(),
            participacion_porcentaje: usuario.participacion_porcentaje,
            rol_empresa_id: usuario.rol_empresa_id.clone(),
            negocio_id: usuario.negocio_id.clone(),
            tienda_id: usuario.tienda_id.clone(),
            logistics_company_id: usuario.logistics_company_id.clone(),
            permisos: usuario.permisos.clone(),
            avatar_objeto_id: None,
            avatar_url: None,
        },
    })
}

pub fn hash_contrasena(contrasena: &str) -> Result<String, ApiError> {
    bcrypt::hash(contrasena, BCRYPT_COST).map_err(|_| ApiError::interno())
}

pub fn verificar_contrasena(contrasena: &str, hash: &str) -> bool {
    bcrypt::verify(contrasena, hash).unwrap_or(false)
}

/// Contexto que el gateway inyecta en `x-user-*` (R-GW-3).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct UsuarioContexto {
    pub user_id: String,
    pub email: String,
    pub rol: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nombre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub personal_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub participacion_porcentaje: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rol_empresa_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub negocio_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tienda_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub logistics_company_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permisos: Vec<String>,
}

impl UsuarioContexto {
    pub fn desde_headers(headers: &HeaderMap) -> Option<Self> {
        let leer = |clave: &str| {
            headers
                .get(clave)
                .and_then(|valor| valor.to_str().ok())
                .map(str::trim)
                .filter(|valor| !valor.is_empty())
                .map(str::to_string)
        };
        let user_id = leer("x-user-id")?;
        let rol = leer("x-user-rol")?;
        if !es_rol(&rol) {
            return None;
        }
        Some(Self {
            user_id,
            email: leer("x-user-email").unwrap_or_default(),
            rol,
            nombre: leer("x-user-nombre"),
            tenant_id: leer("x-tenant"),
            personal_id: leer("x-user-personal"),
            participacion_porcentaje: leer("x-user-participacion")
                .and_then(|valor| valor.parse::<i64>().ok()),
            rol_empresa_id: leer("x-user-rol-empresa"),
            negocio_id: leer("x-negocio"),
            tienda_id: leer("x-user-tienda"),
            logistics_company_id: leer("x-user-logistica"),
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
            .ok_or_else(|| ApiError::no_autorizado("Token invalido o ausente."))
    }

    /// Equivalente a `RolesGuard`: exige rol permitido salvo que el usuario
    /// tenga un rol configurable con permisos declarados.
    pub fn exigir_roles(&self, roles: &[&str], permisos: &[&str]) -> Result<(), ApiError> {
        if roles.contains(&self.rol.as_str()) {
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
        matches!(self.rol.as_str(), "super_admin" | "platform_admin")
    }

    pub fn tenant(&self) -> Result<&str, ApiError> {
        self.tenant_id
            .as_deref()
            .ok_or_else(|| ApiError::dominio("TENANT_REQUERIDO", "Se requiere una empresa activa."))
    }
}

pub fn es_rol(valor: &str) -> bool {
    ROLES.contains(&valor)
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
pub(crate) fn firmar_identidad_prueba(
    headers: &mut HeaderMap,
    clave: &str,
    metodo: &str,
    ruta_query: &str,
    timestamp: i64,
) {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;
    let timestamp = timestamp.to_string();
    let carga = carga_firma_identidad(headers, metodo, ruta_query, &timestamp);
    let mut mac = HmacSha256::new_from_slice(clave.as_bytes()).expect("clave");
    mac.update(carga.as_bytes());
    let firma = hex::encode(mac.finalize().into_bytes());
    headers.insert(
        IDENTITY_TIMESTAMP_HEADER,
        timestamp.parse().expect("timestamp"),
    );
    headers.insert(IDENTITY_SIGNATURE_HEADER, firma.parse().expect("firma"));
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

    const SECRETO: &str = "secreto-de-prueba";

    fn claves() -> ClavesJwt {
        ClavesJwt::solo_legado(SECRETO)
    }

    fn usuario() -> UsuarioToken {
        UsuarioToken {
            id: "11111111-1111-4111-8111-111111111111".into(),
            email: "u@test.dev".into(),
            rol: "empresario".into(),
            nombre: "Usuario".into(),
            tenant_id: Some("22222222-2222-4222-8222-222222222222".into()),
            personal_id: None,
            participacion_porcentaje: Some(40),
            rol_empresa_id: None,
            negocio_id: Some("33333333-3333-4333-8333-333333333333".into()),
            tienda_id: Some("44444444-4444-4444-8444-444444444444".into()),
            logistics_company_id: Some("55555555-5555-4555-8555-555555555555".into()),
            permisos: vec!["ordenes.leer".into()],
        }
    }

    #[test]
    fn debe_firmar_y_verificar_un_access_token() {
        let token = crear_access_token(&usuario(), &claves(), 900).expect("token");
        let payload = verificar_token(&token, &claves()).expect("payload");
        assert_eq!(payload.sub, usuario().id);
        assert_eq!(payload.tipo, "access");
        assert_eq!(
            payload.tenant_id.as_deref(),
            Some("22222222-2222-4222-8222-222222222222")
        );
        assert_eq!(payload.participacion_porcentaje, Some(40));
        assert_eq!(
            payload.negocio_id.as_deref(),
            Some("33333333-3333-4333-8333-333333333333")
        );
        assert_eq!(
            payload.tienda_id.as_deref(),
            Some("44444444-4444-4444-8444-444444444444")
        );
        assert_eq!(payload.permisos, vec!["ordenes.leer".to_string()]);
        assert!(payload.exp > payload.iat);
        assert!(payload.jti.is_none());
    }

    #[test]
    fn debe_incluir_jti_solo_en_el_refresh() {
        let token = crear_refresh_token(&usuario(), &claves(), 604_800, "sesion-1").expect("token");
        let payload = verificar_token(&token, &claves()).expect("payload");
        assert_eq!(payload.tipo, "refresh");
        assert_eq!(payload.jti.as_deref(), Some("sesion-1"));
    }

    #[test]
    fn debe_firmar_con_la_clave_activa_e_incluir_kid() {
        let claves = ClavesJwt::desde_json(
            SECRETO,
            Some(r#"{"vieja":"secreto-viejo","nueva":"secreto-nuevo"}"#),
            Some("nueva"),
        )
        .expect("claves");
        let token = crear_access_token(&usuario(), &claves, 900).expect("token");
        let header = jsonwebtoken::decode_header(&token).expect("header");
        assert_eq!(header.kid.as_deref(), Some("nueva"));
        let payload = verificar_token(&token, &claves).expect("payload");
        assert_eq!(payload.tipo, "access");

        let heredado = crear_access_token(&usuario(), &ClavesJwt::solo_legado(SECRETO), 900)
            .expect("token legado");
        assert!(jsonwebtoken::decode_header(&heredado)
            .expect("header")
            .kid
            .is_none());
    }

    #[test]
    fn debe_rechazar_un_token_con_otro_secreto() {
        let token = crear_access_token(&usuario(), &claves(), 900).expect("token");
        let error = verificar_token(&token, &ClavesJwt::solo_legado("otro")).expect_err("invalido");
        assert_eq!(error.codigo, "NO_AUTORIZADO");
    }

    #[test]
    fn debe_rechazar_contrasenas_debiles_o_comunes() {
        assert!(validar_contrasena("Corta1!", "ana@test.dev", "Ana").is_err());
        assert!(validar_contrasena("password1234!A", "ana@test.dev", "Ana").is_err());
        assert!(validar_contrasena("AnaClave2026!", "ana@test.dev", "Ana").is_err());
        assert!(validar_contrasena("Claveana2026!", "ana@test.dev", "Otra").is_err());
        assert!(validar_contrasena("ClaveSegura2026!", "ana@test.dev", "Ana").is_ok());
    }

    #[test]
    fn debe_hashear_y_verificar_contrasenas() {
        let hash = hash_contrasena("Fuego-Laguna-2026!").expect("hash");
        assert!(hash.starts_with("$2"));
        assert!(verificar_contrasena("Fuego-Laguna-2026!", &hash));
        assert!(!verificar_contrasena("otra", &hash));
    }

    #[test]
    fn debe_leer_el_contexto_del_gateway() {
        let mut headers = HeaderMap::new();
        headers.insert("x-user-id", "u-1".parse().expect("header"));
        headers.insert("x-user-rol", "empresario".parse().expect("header"));
        headers.insert("x-tenant", "t-1".parse().expect("header"));
        headers.insert("x-user-participacion", "25".parse().expect("header"));
        let contexto = UsuarioContexto::desde_headers(&headers).expect("contexto");
        assert_eq!(contexto.user_id, "u-1");
        assert_eq!(contexto.tenant_id.as_deref(), Some("t-1"));
        assert_eq!(contexto.participacion_porcentaje, Some(25));
    }

    #[test]
    fn debe_ignorar_un_contexto_sin_usuario_o_rol() {
        let mut headers = HeaderMap::new();
        headers.insert("x-user-id", "u-1".parse().expect("header"));
        assert!(UsuarioContexto::desde_headers(&headers).is_none());
        assert!(es_rol("empresario"));
        assert!(!es_rol("inventado"));
    }
}
