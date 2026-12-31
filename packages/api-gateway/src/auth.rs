//! Verificación JWT HS256 y aplicación de la política de acceso en el borde.

use crate::errors::ApiError;
use crate::jwt_keys::ClavesJwt;
use crate::policy::{Politica, ROLES};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use jsonwebtoken::{decode, Algorithm, DecodingKey, Validation};
use serde::Deserialize;
use std::collections::HashMap;

pub const TENANT_HEADER: &str = "x-tenant";
pub const PERSONAL_HEADER: &str = "x-user-personal";
pub const ROL_EMPRESA_HEADER: &str = "x-user-rol-empresa";
pub const NEGOCIO_HEADER: &str = "x-negocio";
pub const TIENDA_HEADER: &str = "x-user-tienda";
pub const LOGISTICS_COMPANY_HEADER: &str = "x-user-logistica";
pub const PERMISOS_HEADER: &str = "x-user-permisos";

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct TokenPayload {
    pub sub: String,
    pub email: String,
    pub rol: String,
    pub tipo: String,
    pub nombre: Option<String>,
    pub tenant_id: Option<String>,
    pub personal_id: Option<String>,
    pub rol_empresa_id: Option<String>,
    pub negocio_id: Option<String>,
    #[serde(default)]
    pub tienda_id: Option<String>,
    #[serde(default)]
    pub logistics_company_id: Option<String>,
    #[serde(default)]
    pub permisos: Vec<String>,
    /// Scopes de una API key (ADR-0083). Vacio en tokens de usuario.
    #[serde(default)]
    pub scopes: Vec<String>,
}

pub fn verificar_token(token: &str, claves: &ClavesJwt) -> Result<TokenPayload, ApiError> {
    let secreto = claves
        .secreto_para(token)
        .ok_or_else(|| ApiError::no_autorizado("Token invalido o expirado."))?;
    let mut validacion = Validation::new(Algorithm::HS256);
    validacion.validate_exp = true;
    let clave = DecodingKey::from_secret(secreto.as_bytes())
        .map_err(|_| ApiError::no_autorizado("Token invalido o expirado."))?;
    decode::<TokenPayload>(token, &clave, &validacion)
        .map(|datos| datos.claims)
        .map_err(|_| ApiError::no_autorizado("Token invalido o expirado."))
}

/// Aplica autenticación y roles. Devuelve las cabeceras de identidad que el
/// gateway debe inyectar al servicio destino.
pub fn aplicar_auth(
    headers: &HeaderMap,
    metodo: &str,
    ruta: &str,
    politica: Option<&Politica>,
    claves: &ClavesJwt,
) -> Result<HashMap<String, String>, ApiError> {
    let autorizacion = headers
        .get("authorization")
        .and_then(|valor| valor.to_str().ok())
        .unwrap_or("");
    let tiene_token = autorizacion.starts_with("Bearer ");
    let necesita_token = politica.map(|p| p.roles.is_some()).unwrap_or(true);
    if !tiene_token {
        if necesita_token {
            return Err(ApiError::no_autorizado("Se requiere un token JWT valido."));
        }
        return Ok(HashMap::new());
    }
    let token = &autorizacion[7..];
    let payload = verificar_token(token, claves)?;
    if payload.tipo != "access" {
        return Err(ApiError::no_autorizado(
            "Token de refresco no es valido para acceso.",
        ));
    }
    if let Some(roles) = politica.and_then(|p| p.roles.as_ref()) {
        if !roles.contains(&payload.rol.as_str()) {
            return Err(ApiError::acceso_denegado(format!(
                "Rol \"{}\" no tiene acceso a este recurso.",
                payload.rol
            )));
        }
    }
    if !payload.scopes.is_empty() {
        match api_scopes::scope_requerido(metodo, ruta) {
            Some(requerido) if api_scopes::permite_scope(&payload.scopes, requerido) => {}
            Some(requerido) => {
                return Err(ApiError::nueva(
                    "SCOPE_INSUFICIENTE",
                    format!("La API key no tiene el scope requerido: {requerido}."),
                    StatusCode::FORBIDDEN,
                )
                .con_detalles(serde_json::json!({
                    "scope_requerido": requerido,
                    "scopes": payload.scopes,
                })));
            }
            None if necesita_token => {
                return Err(ApiError::nueva(
                    "SCOPE_INSUFICIENTE",
                    "La ruta no tiene un scope definido para API keys.",
                    StatusCode::FORBIDDEN,
                )
                .con_detalles(serde_json::json!({
                    "scope_requerido": null,
                    "scopes": payload.scopes,
                })));
            }
            None => {}
        }
    }
    let mut salida = HashMap::new();
    salida.insert("x-user-id".to_string(), payload.sub);
    salida.insert("x-user-email".to_string(), payload.email);
    salida.insert("x-user-rol".to_string(), payload.rol);
    if let Some(nombre) = payload.nombre {
        salida.insert("x-user-nombre".to_string(), nombre);
    }
    if let Some(tenant) = payload.tenant_id {
        salida.insert(TENANT_HEADER.to_string(), tenant);
    }
    if let Some(personal) = payload.personal_id {
        salida.insert(PERSONAL_HEADER.to_string(), personal);
    }
    if let Some(rol_empresa) = payload.rol_empresa_id {
        salida.insert(ROL_EMPRESA_HEADER.to_string(), rol_empresa);
    }
    if let Some(negocio) = payload.negocio_id {
        salida.insert(NEGOCIO_HEADER.to_string(), negocio);
    }
    if let Some(tienda) = payload.tienda_id {
        salida.insert(TIENDA_HEADER.to_string(), tienda);
    }
    if let Some(logistica) = payload.logistics_company_id {
        salida.insert(LOGISTICS_COMPANY_HEADER.to_string(), logistica);
    }
    if !payload.permisos.is_empty() {
        salida.insert(PERMISOS_HEADER.to_string(), payload.permisos.join(","));
    }
    if !payload.scopes.is_empty() {
        salida.insert(
            api_scopes::SCOPES_HEADER.to_string(),
            payload.scopes.join(","),
        );
    }
    Ok(salida)
}

pub fn roles_validos() -> &'static [&'static str] {
    &ROLES
}

pub const IDENTITY_SIGNATURE_HEADER: &str = "x-identity-signature";
pub const IDENTITY_TIMESTAMP_HEADER: &str = "x-identity-timestamp";

/// Carga canónica compartida con los microservicios para verificar la firma.
/// Incluye método, ruta+query, timestamp, x-request-id y las cabeceras de
/// identidad ordenadas por nombre.
pub fn carga_firma_identidad(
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

/// Firma las cabeceras de identidad que el gateway inyecta al destino.
pub fn firmar_identidad(
    headers: &mut HeaderMap,
    clave: &str,
    metodo: &str,
    ruta_query: &str,
    timestamp: i64,
) -> Result<(), ApiError> {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    type HmacSha256 = Hmac<Sha256>;

    let timestamp = timestamp.to_string();
    let carga = carga_firma_identidad(headers, metodo, ruta_query, &timestamp);
    let mut mac = HmacSha256::new_from_slice(clave.as_bytes()).map_err(|_| ApiError::interno())?;
    mac.update(carga.as_bytes());
    let firma = hex::encode(mac.finalize().into_bytes());
    headers.insert(
        IDENTITY_TIMESTAMP_HEADER,
        HeaderValue::from_str(&timestamp).map_err(|_| ApiError::interno())?,
    );
    headers.insert(
        IDENTITY_SIGNATURE_HEADER,
        HeaderValue::from_str(&firma).map_err(|_| ApiError::interno())?,
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::encontrar_politica;
    use jsonwebtoken::{encode, EncodingKey, Header};

    fn token(secret: &str, rol: &str, tipo: &str) -> String {
        let payload = serde_json::json!({
            "sub": "u-1",
            "email": "u@test.dev",
            "rol": rol,
            "tipo": tipo,
            "tenant_id": "11111111-1111-4111-8111-111111111111",
            "negocio_id": "22222222-2222-4222-8222-222222222222",
            "tienda_id": "33333333-3333-4333-8333-333333333333",
            "permisos": ["ordenes.leer", "catalogo.leer"],
            "exp": chrono::Utc::now().timestamp() + 3600,
        });
        encode(
            &Header::new(Algorithm::HS256),
            &payload,
            &EncodingKey::from_secret(secret.as_bytes()).expect("secret key"),
        )
        .expect("token")
    }

    fn token_con_kid(kid: &str, secret: &str, rol: &str) -> String {
        let payload = serde_json::json!({
            "sub": "u-1",
            "email": "u@test.dev",
            "rol": rol,
            "tipo": "access",
            "exp": chrono::Utc::now().timestamp() + 3600,
        });
        let mut header = Header::new(Algorithm::HS256);
        header.kid = Some(kid.to_string());
        encode(
            &header,
            &payload,
            &EncodingKey::from_secret(secret.as_bytes()).expect("secret key"),
        )
        .expect("token")
    }

    fn claves() -> ClavesJwt {
        ClavesJwt::solo_legado("secreto")
    }

    #[test]
    fn debe_verificar_y_propagar_el_contexto() {
        let token = token("secreto", "empresario", "access");
        let politica = encontrar_politica("/api/v2/catalog/items", "GET").expect("politica");
        let headers = aplicar_auth(
            &HeaderMap::new(),
            "GET",
            "/api/v2/catalog/items",
            Some(politica),
            &claves(),
        )
        .expect_err("sin token");
        assert_eq!(headers.codigo, "NO_AUTORIZADO");

        let mut map = HeaderMap::new();
        map.insert(
            "authorization",
            format!("Bearer {token}").parse().expect("header"),
        );
        let inyectadas = aplicar_auth(
            &map,
            "GET",
            "/api/v2/catalog/items",
            Some(politica),
            &claves(),
        )
        .expect("auth");
        assert_eq!(inyectadas.get("x-user-id").map(String::as_str), Some("u-1"));
        assert_eq!(
            inyectadas.get("x-user-rol").map(String::as_str),
            Some("empresario")
        );
        assert_eq!(
            inyectadas.get("x-negocio").map(String::as_str),
            Some("22222222-2222-4222-8222-222222222222")
        );
        assert_eq!(
            inyectadas.get("x-user-permisos").map(String::as_str),
            Some("ordenes.leer,catalogo.leer")
        );
        assert_eq!(
            inyectadas.get("x-user-tienda").map(String::as_str),
            Some("33333333-3333-4333-8333-333333333333")
        );
    }

    #[test]
    fn debe_firmar_identidad_con_hmac_por_destino() {
        let mut headers = HeaderMap::new();
        headers.insert("x-request-id", HeaderValue::from_static("req-1"));
        headers.insert("x-tenant", HeaderValue::from_static("t-1"));
        headers.insert("x-user-id", HeaderValue::from_static("u-1"));
        headers.insert("x-user-rol", HeaderValue::from_static("empresario"));
        firmar_identidad(
            &mut headers,
            "clave-de-prueba",
            "GET",
            "/api/v2/auth/me?x=1",
            1_700_000_000,
        )
        .expect("firma");
        assert_eq!(
            headers
                .get(IDENTITY_SIGNATURE_HEADER)
                .and_then(|valor| valor.to_str().ok()),
            Some("806b2f320fa92e12167bdfbe07394d78b6837abbc1da664d6866aa1f2d39af0a")
        );
        assert_eq!(
            headers
                .get(IDENTITY_TIMESTAMP_HEADER)
                .and_then(|valor| valor.to_str().ok()),
            Some("1700000000")
        );
    }

    fn token_con_scopes(secret: &str, rol: &str, scopes: &[&str]) -> String {
        let payload = serde_json::json!({
            "sub": "api-key:11111111-1111-4111-8111-111111111111",
            "email": "api-key+deadbeef@core-engine.local",
            "rol": rol,
            "tipo": "access",
            "tenant_id": "11111111-1111-4111-8111-111111111111",
            "scopes": scopes,
            "exp": chrono::Utc::now().timestamp() + 3600,
        });
        encode(
            &Header::new(Algorithm::HS256),
            &payload,
            &EncodingKey::from_secret(secret.as_bytes()).expect("secret key"),
        )
        .expect("token")
    }

    #[test]
    fn debe_exigir_scopes_en_api_keys_y_propagar_la_cabecera() {
        let politica_catalogo =
            encontrar_politica("/api/v2/catalog/items", "GET").expect("politica");
        let mut map = HeaderMap::new();
        map.insert(
            "authorization",
            format!(
                "Bearer {}",
                token_con_scopes("secreto", "empresario", &["catalogo:leer"])
            )
            .parse()
            .expect("header"),
        );
        let inyectadas = aplicar_auth(
            &map,
            "GET",
            "/api/v2/catalog/items",
            Some(politica_catalogo),
            &claves(),
        )
        .expect("scope permitido");
        assert_eq!(
            inyectadas
                .get(api_scopes::SCOPES_HEADER)
                .map(String::as_str),
            Some("catalogo:leer")
        );

        let error = aplicar_auth(
            &map,
            "POST",
            "/api/v2/catalog/items",
            Some(politica_catalogo),
            &claves(),
        )
        .expect_err("falta catalogo:escribir");
        assert_eq!(error.codigo, "SCOPE_INSUFICIENTE");
        assert_eq!(error.status, StatusCode::FORBIDDEN);

        let politica_finanzas =
            encontrar_politica("/api/v2/finanzas/kpis", "GET").expect("politica");
        let error = aplicar_auth(
            &map,
            "GET",
            "/api/v2/finanzas/kpis",
            Some(politica_finanzas),
            &claves(),
        )
        .expect_err("falta finanzas:leer");
        assert_eq!(error.codigo, "SCOPE_INSUFICIENTE");

        let politica_me = encontrar_politica("/api/v2/auth/me", "GET").expect("politica");
        let error = aplicar_auth(&map, "GET", "/api/v2/auth/me", Some(politica_me), &claves())
            .expect_err("falta cuenta:administrar");
        assert_eq!(error.codigo, "SCOPE_INSUFICIENTE");

        let mut sin_scopes = HeaderMap::new();
        sin_scopes.insert(
            "authorization",
            format!("Bearer {}", token("secreto", "empresario", "access"))
                .parse()
                .expect("header"),
        );
        assert!(aplicar_auth(
            &sin_scopes,
            "GET",
            "/api/v2/finanzas/kpis",
            Some(politica_finanzas),
            &claves()
        )
        .is_ok());
        assert!(aplicar_auth(
            &sin_scopes,
            "GET",
            "/api/v2/auth/me",
            Some(politica_me),
            &claves()
        )
        .is_ok());
    }

    #[test]
    fn debe_rechazar_rol_insuficiente_y_refresh() {
        let politica = encontrar_politica("/api/v2/finanzas/resumen", "GET").expect("politica");
        let mut map = HeaderMap::new();
        map.insert(
            "authorization",
            format!("Bearer {}", token("secreto", "vendedor", "access"))
                .parse()
                .expect("header"),
        );
        assert_eq!(
            aplicar_auth(
                &map,
                "GET",
                "/api/v2/finanzas/resumen",
                Some(politica),
                &claves()
            )
            .expect_err("rol")
            .codigo,
            "ACCESO_DENEGADO"
        );

        let mut refresh = HeaderMap::new();
        refresh.insert(
            "authorization",
            format!("Bearer {}", token("secreto", "platform_admin", "refresh"))
                .parse()
                .expect("header"),
        );
        assert!(aplicar_auth(
            &refresh,
            "GET",
            "/api/v2/finanzas/resumen",
            Some(politica),
            &claves()
        )
        .is_err());
    }

    #[test]
    fn debe_verificar_tokens_con_kid_y_rechazar_kid_desconocido() {
        let claves = ClavesJwt::desde_json(
            "legado",
            Some(r#"{"vieja":"secreto-viejo","nueva":"secreto-nuevo"}"#),
            Some("nueva"),
        )
        .expect("claves");
        let politica = encontrar_politica("/api/v2/catalog/items", "GET").expect("politica");
        let mut map = HeaderMap::new();
        map.insert(
            "authorization",
            format!(
                "Bearer {}",
                token_con_kid("vieja", "secreto-viejo", "empresario")
            )
            .parse()
            .expect("header"),
        );
        let inyectadas = aplicar_auth(
            &map,
            "GET",
            "/api/v2/catalog/items",
            Some(politica),
            &claves,
        )
        .expect("auth con kid");
        assert_eq!(
            inyectadas.get("x-user-rol").map(String::as_str),
            Some("empresario")
        );

        let mut desconocido = HeaderMap::new();
        desconocido.insert(
            "authorization",
            format!(
                "Bearer {}",
                token_con_kid("otra", "secreto-viejo", "empresario")
            )
            .parse()
            .expect("header"),
        );
        let error = aplicar_auth(
            &desconocido,
            "GET",
            "/api/v2/catalog/items",
            Some(politica),
            &claves,
        )
        .expect_err("kid desconocido");
        assert_eq!(error.codigo, "NO_AUTORIZADO");
    }
}
