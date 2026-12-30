//! Contexto de usuario inyectado por el API Gateway y guardas de acceso.
//!
//! Réplica de `usuarioDesdeHeaders` + `RolesGuard` + `CapabilityGuard`: el
//! servicio confía en las cabeceras `x-user-*` y `x-tenant`; la autorización
//! fina por fila la aplica RLS en PostgreSQL.

use crate::errors::ApiError;
use async_trait::async_trait;
use axum::http::HeaderMap;
use serde::Deserialize;
use std::time::Duration;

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
pub const CAPACIDAD_CATALOGO_ITEMS: &str = "catalogo_items";

pub const ROLES_VENDEDOR: &[&str] = &["vendedor", "empresario"];
pub const ROLES_EMPRESARIO: &[&str] = &["empresario"];
pub const ROLES_TIENDAS_EMPRESA: &[&str] = &[
    "empresario",
    "vendedor",
    "coordinador",
    "supervisor",
    "operativo",
];

/// El empresario siempre puede listar las tiendas de su empresa; el personal
/// delegado con permisos de personal/tiendas también, para elegir tiendas al
/// gestionar asignaciones e invitaciones desde el workspace de empresa.
pub fn puede_listar_tiendas_empresa(usuario: &UsuarioContexto) -> bool {
    if usuario.rol == "empresario" {
        return true;
    }
    ROLES_TIENDAS_EMPRESA.contains(&usuario.rol.as_str())
        && usuario.permisos.iter().any(|permiso| {
            matches!(
                permiso.as_str(),
                "personal.leer" | "personal.gestionar" | "tiendas.leer"
            )
        })
}
pub const ROLES_TIENDA_GESTION: &[&str] =
    &["super_admin", "platform_admin", "vendedor", "empresario"];
pub const ROLES_SOLO_VENDEDOR: &[&str] = &["vendedor"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsuarioContexto {
    pub user_id: String,
    pub email: String,
    pub rol: String,
    pub nombre: Option<String>,
    pub tenant_id: Option<String>,
    pub personal_id: Option<String>,
    pub rol_empresa_id: Option<String>,
    pub negocio_id: Option<String>,
    pub permisos: Vec<String>,
}

impl UsuarioContexto {
    /// Devuelve `None` si falta `x-user-id` o si el rol no es conocido, igual
    /// que `usuarioDesdeHeaders`.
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
            rol_empresa_id: leer("x-user-rol-empresa"),
            negocio_id: leer("x-negocio"),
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

    /// Equivalente a `RolesGuard`: exige contexto y rol permitido salvo que el
    /// usuario tenga un rol configurable con `@Permisos` declarados.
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

    /// Tenant activo obligatorio; mensaje del controlador original.
    pub fn tenant(&self) -> Result<&str, ApiError> {
        self.tenant_id.as_deref().ok_or_else(|| {
            ApiError::dominio(
                "TENANT_REQUERIDO",
                "El contexto no tiene tenant (x-tenant).",
            )
        })
    }

    pub fn es_administrador_global(&self) -> bool {
        matches!(self.rol.as_str(), "super_admin" | "platform_admin")
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct CapacidadActiva {
    pub empresa_id: String,
    pub capacidad_codigo: String,
    pub activo: bool,
}

/// Consulta de capacidades a identity (R-AR-5): lectura idempotente por la
/// superficie interna, con timeout y fallo cerrado.
#[async_trait]
pub trait Capacidades: Send + Sync {
    async fn activas(
        &self,
        empresa_id: &str,
        requeridas: &[&str],
    ) -> Result<Vec<CapacidadActiva>, ()>;

    /// Variante con negocio. Por defecto conserva el contrato anterior para
    /// mocks y servicios que aun no propagan `x-negocio`.
    async fn activas_en(
        &self,
        empresa_id: &str,
        negocio_id: Option<&str>,
        requeridas: &[&str],
    ) -> Result<Vec<CapacidadActiva>, ()> {
        let _ = negocio_id;
        self.activas(empresa_id, requeridas).await
    }
}

pub struct CapacidadesHttp {
    url: String,
    clave: String,
    timeout: Duration,
}

impl CapacidadesHttp {
    pub fn nueva(url: String, clave: Option<String>, timeout_ms: u64) -> Self {
        Self {
            url,
            clave: clave.unwrap_or_default(),
            timeout: Duration::from_millis(timeout_ms),
        }
    }
}

#[derive(Deserialize)]
struct RespuestaCapacidades {
    #[serde(default)]
    capacidades: Vec<CapacidadActiva>,
}

#[async_trait]
impl Capacidades for CapacidadesHttp {
    async fn activas(
        &self,
        empresa_id: &str,
        requeridas: &[&str],
    ) -> Result<Vec<CapacidadActiva>, ()> {
        self.activas_en(empresa_id, None, requeridas).await
    }

    async fn activas_en(
        &self,
        empresa_id: &str,
        negocio_id: Option<&str>,
        requeridas: &[&str],
    ) -> Result<Vec<CapacidadActiva>, ()> {
        if requeridas.is_empty() {
            return Ok(Vec::new());
        }
        let cliente = reqwest::Client::builder()
            .timeout(self.timeout)
            .build()
            .map_err(|_| ())?;
        let respuesta = cliente
            .post(format!("{}/internal/empresas/capacidades", self.url))
            .header("content-type", "application/json")
            .header("x-internal-key", &self.clave)
            .json(&serde_json::json!({
                "empresa_ids": [empresa_id],
                "capacidades": requeridas,
                "negocio_id": negocio_id,
            }))
            .send()
            .await
            .map_err(|_| ())?;
        if !respuesta.status().is_success() {
            return Err(());
        }
        respuesta
            .json::<RespuestaCapacidades>()
            .await
            .map(|cuerpo| cuerpo.capacidades)
            .map_err(|_| ())
    }
}

pub struct CapacidadesNoDisponible;

#[async_trait]
impl Capacidades for CapacidadesNoDisponible {
    async fn activas(
        &self,
        _empresa_id: &str,
        _requeridas: &[&str],
    ) -> Result<Vec<CapacidadActiva>, ()> {
        Err(())
    }
}

/// Implementación para tests: capacidades fijas.
pub struct CapacidadesFijas(pub Vec<CapacidadActiva>);

#[async_trait]
impl Capacidades for CapacidadesFijas {
    async fn activas(
        &self,
        _empresa_id: &str,
        _requeridas: &[&str],
    ) -> Result<Vec<CapacidadActiva>, ()> {
        Ok(self.0.clone())
    }
}

/// Aplica el orden real de Nest: `RolesGuard` primero y `CapabilityGuard`
/// después. `capacidades_extra` son las declaradas a nivel de método; el
/// guard combina método + clase (método primero), tal como `getAllAndMerge`.
pub async fn autorizar(
    usuario: &UsuarioContexto,
    roles: &[&str],
    permisos: &[&str],
    capacidades_extra: &[&str],
    capacidades: &dyn Capacidades,
) -> Result<(), ApiError> {
    usuario.exigir_roles(roles, permisos)?;
    if capacidades_extra.is_empty() || usuario.es_administrador_global() {
        return Ok(());
    }
    let tenant = usuario.tenant_id.as_deref().ok_or_else(|| {
        ApiError::dominio(
            "TENANT_REQUERIDO",
            "La operacion requiere un tenant activo.",
        )
    })?;

    let filas = capacidades
        .activas_en(tenant, usuario.negocio_id.as_deref(), capacidades_extra)
        .await
        .map_err(|_| ApiError::servicio_no_disponible("identity-service"))?;
    let activas = filas
        .iter()
        .filter(|fila| fila.activo && fila.empresa_id == tenant)
        .map(|fila| fila.capacidad_codigo.as_str())
        .collect::<std::collections::HashSet<_>>();
    let faltantes = capacidades_extra
        .iter()
        .filter(|capacidad| !activas.contains(**capacidad))
        .map(|capacidad| capacidad.to_string())
        .collect::<Vec<_>>();
    if !faltantes.is_empty() {
        return Err(ApiError::capacidad_no_activa(&faltantes, tenant));
    }
    Ok(())
}

/// `ClaveInternaGuard`: la superficie interna exige la clave del servicio destino.
pub fn clave_interna_valida(headers: &HeaderMap, esperada: Option<&str>) -> bool {
    let recibida = headers
        .get("x-internal-key")
        .and_then(|valor| valor.to_str().ok());
    match (recibida, esperada) {
        (Some(recibida), Some(esperada)) => recibida == esperada,
        _ => false,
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
            ("x-user-rol", "vendedor"),
            ("x-tenant", "t-1"),
            ("x-user-rol-empresa", "r-1"),
        ]))
        .expect("contexto");
        assert_eq!(usuario.user_id, "u-1");
        assert_eq!(usuario.rol, "vendedor");
        assert_eq!(usuario.tenant_id.as_deref(), Some("t-1"));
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
    fn debe_denegar_un_rol_que_no_gestiona_tiendas() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "comprador".into(),
            ..Default::default()
        };
        let error = usuario
            .exigir_roles(&["vendedor", "empresario"], &["tiendas.ofertas.leer"])
            .expect_err("403");
        assert_eq!(error.status, axum::http::StatusCode::FORBIDDEN);
        assert_eq!(error.codigo, "ACCESO_DENEGADO");
    }

    #[test]
    fn debe_permitir_el_rol_configurable_solo_con_permisos_declarados() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "comprador".into(),
            rol_empresa_id: Some("r-1".into()),
            permisos: vec!["tiendas.ofertas.gestionar".into()],
            ..Default::default()
        };
        assert!(usuario
            .exigir_roles(&["vendedor"], &["tiendas.ofertas.gestionar"])
            .is_ok());
        assert!(usuario.exigir_roles(&["vendedor"], &[]).is_err());
    }

    #[test]
    fn debe_exigir_tenant_con_el_mensaje_del_guard() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "empresario".into(),
            ..Default::default()
        };
        let error = usuario.tenant().expect_err("tenant");
        assert_eq!(error.codigo, "TENANT_REQUERIDO");
        assert_eq!(error.mensaje, "El contexto no tiene tenant (x-tenant).");
    }

    #[tokio::test]
    async fn debe_bloquear_si_falta_la_capacidad_de_catalogo() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "vendedor".into(),
            tenant_id: Some("t-1".into()),
            ..Default::default()
        };
        let capacidades = CapacidadesFijas(vec![CapacidadActiva {
            empresa_id: "t-1".into(),
            capacidad_codigo: "inventario_stock".into(),
            activo: true,
        }]);
        let error = autorizar(
            &usuario,
            &["vendedor"],
            &[],
            &[CAPACIDAD_CATALOGO_ITEMS],
            &capacidades,
        )
        .await
        .expect_err("capacidad");
        assert_eq!(error.codigo, "CAPACIDAD_NO_ACTIVA");
        assert_eq!(
            error.cuerpo()["detalles"]["capacidades"],
            serde_json::json!(["catalogo_items"])
        );
    }

    #[tokio::test]
    async fn debe_permitir_cuando_la_capacidad_esta_activa() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "vendedor".into(),
            tenant_id: Some("t-1".into()),
            ..Default::default()
        };
        let capacidades = CapacidadesFijas(vec![CapacidadActiva {
            empresa_id: "t-1".into(),
            capacidad_codigo: CAPACIDAD_CATALOGO_ITEMS.into(),
            activo: true,
        }]);
        assert!(autorizar(
            &usuario,
            &["vendedor"],
            &[],
            &[CAPACIDAD_CATALOGO_ITEMS],
            &capacidades
        )
        .await
        .is_ok());
    }

    #[tokio::test]
    async fn debe_dejar_pasar_al_administrador_global_sin_consultar_identity() {
        let usuario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "platform_admin".into(),
            ..Default::default()
        };
        assert!(autorizar(
            &usuario,
            &["platform_admin"],
            &[],
            &[],
            &CapacidadesNoDisponible
        )
        .await
        .is_ok());
    }

    #[test]
    fn debe_comparar_la_clave_interna() {
        let map = headers(&[("x-internal-key", "secreta")]);
        assert!(clave_interna_valida(&map, Some("secreta")));
        assert!(!clave_interna_valida(&map, Some("otra")));
        assert!(!clave_interna_valida(&map, None));
        assert!(!clave_interna_valida(&HeaderMap::new(), Some("secreta")));
    }
    #[test]
    fn debe_autorizar_listado_de_tiendas_de_empresa_solo_a_empresario_o_personal_delegado() {
        let empresario = UsuarioContexto {
            user_id: "u-1".into(),
            rol: "empresario".into(),
            ..Default::default()
        };
        assert!(puede_listar_tiendas_empresa(&empresario));

        let delegado = UsuarioContexto {
            user_id: "u-2".into(),
            rol: "operativo".into(),
            rol_empresa_id: Some("r-1".into()),
            permisos: vec!["personal.leer".into()],
            ..Default::default()
        };
        assert!(puede_listar_tiendas_empresa(&delegado));

        let vendedor_con_permiso = UsuarioContexto {
            user_id: "u-3".into(),
            rol: "vendedor".into(),
            permisos: vec!["tiendas.leer".into()],
            ..Default::default()
        };
        assert!(puede_listar_tiendas_empresa(&vendedor_con_permiso));

        let operativo_sin_permiso = UsuarioContexto {
            user_id: "u-4".into(),
            rol: "operativo".into(),
            ..Default::default()
        };
        assert!(!puede_listar_tiendas_empresa(&operativo_sin_permiso));

        let comprador_con_permiso = UsuarioContexto {
            user_id: "u-5".into(),
            rol: "comprador".into(),
            permisos: vec!["personal.leer".into()],
            ..Default::default()
        };
        assert!(!puede_listar_tiendas_empresa(&comprador_con_permiso));
    }
}
