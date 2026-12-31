//! Catalogo unico de scopes de API keys y enforcement por ruta (ADR-0083,
//! R-GW-10).
//!
//! El gateway valida los scopes del JWT de una API key antes de reenviar la
//! peticion y propaga `x-user-scopes` firmado en las cabeceras de identidad.
//! Cada servicio vuelve a aplicar el mismo mapeo ruta+metodo como defensa en
//! profundidad: si el header existe y falta el scope requerido, responde `403
//! SCOPE_INSUFICIENTE`. Los JWT de usuarios normales no llevan scopes.

use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::collections::BTreeSet;

pub const SCOPES_HEADER: &str = "x-user-scopes";

/// Scopes soportados. Cada dominio tiene lectura (`:leer`) y mutacion
/// (`:escribir`); `api_keys:administrar` y `cuenta:administrar` cubren la
/// gestion de credenciales y la cuenta.
pub const SCOPES: [&str; 28] = [
    "catalogo:leer",
    "catalogo:escribir",
    "inventario:leer",
    "inventario:escribir",
    "pedidos:leer",
    "pedidos:escribir",
    "tiendas:leer",
    "tiendas:escribir",
    "finanzas:leer",
    "finanzas:escribir",
    "logistica:leer",
    "logistica:escribir",
    "campo:leer",
    "campo:escribir",
    "personal:leer",
    "personal:escribir",
    "empresa:leer",
    "empresa:escribir",
    "analitica:leer",
    "analitica:escribir",
    "inteligencia:leer",
    "inteligencia:escribir",
    "notificaciones:leer",
    "notificaciones:escribir",
    "storage:leer",
    "storage:escribir",
    "api_keys:administrar",
    "cuenta:administrar",
];

pub fn scope_valido(scope: &str) -> bool {
    SCOPES.contains(&scope)
}

/// Normaliza los scopes de una API key. `None` conserva la compatibilidad
/// heredada (todos los scopes; el rol sigue limitando en el gateway). Una lista
/// explicita debe ser no vacia, contener solo scopes conocidos y se devuelve
/// ordenada y sin duplicados.
pub fn normalizar_scopes(solicitados: Option<&[String]>) -> Result<Vec<String>, String> {
    let Some(lista) = solicitados else {
        return Ok(SCOPES.iter().map(|scope| (*scope).to_string()).collect());
    };
    if lista.is_empty() {
        return Err("La API key debe declarar al menos un scope.".to_string());
    }
    let mut normalizados = BTreeSet::new();
    for scope in lista {
        let scope = scope.trim();
        if !scope_valido(scope) {
            return Err(format!("Scope no permitido: \"{scope}\"."));
        }
        normalizados.insert(scope.to_string());
    }
    Ok(normalizados.into_iter().collect())
}

pub fn parse_header_scopes(valor: &str) -> Vec<String> {
    valor
        .split(',')
        .map(str::trim)
        .filter(|scope| !scope.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn permite_scope(concedidos: &[String], requerido: &str) -> bool {
    concedidos.iter().any(|scope| scope == requerido)
}

fn par(escritura: bool, lectura: &'static str, escritura_scope: &'static str) -> &'static str {
    if escritura {
        escritura_scope
    } else {
        lectura
    }
}

/// Scope requerido para una ruta publica `/api/v2/...` y metodo HTTP.
/// `None` si la ruta no pertenece a la superficie publica o no esta mapeada
/// (el gateway y el middleware fallan cerrado para API keys).
pub fn scope_requerido(metodo: &str, ruta: &str) -> Option<&'static str> {
    let metodo = metodo.trim().to_ascii_uppercase();
    let escritura = !matches!(metodo.as_str(), "GET" | "HEAD" | "OPTIONS");
    let ruta = ruta.split('?').next().unwrap_or(ruta);
    let resto = ruta.strip_prefix("/api/v2/")?;
    if resto.is_empty() {
        return None;
    }

    if resto == "api-keys" || resto.starts_with("api-keys/") {
        return Some("api_keys:administrar");
    }
    if resto == "auth" || resto.starts_with("auth/") {
        return Some("cuenta:administrar");
    }
    if resto.starts_with("configuracion/sitio") {
        return Some(par(escritura, "empresa:leer", "empresa:escribir"));
    }
    if resto.starts_with("analytics") {
        return Some(par(escritura, "analitica:leer", "analitica:escribir"));
    }
    if resto.starts_with("inteligencia") {
        return Some(par(escritura, "inteligencia:leer", "inteligencia:escribir"));
    }
    if resto.starts_with("storage") || resto.starts_with("admin/storage") {
        return Some(par(escritura, "storage:leer", "storage:escribir"));
    }
    if resto.starts_with("admin/notifications") {
        return Some(par(
            escritura,
            "notificaciones:leer",
            "notificaciones:escribir",
        ));
    }
    if resto.starts_with("admin/inventario")
        || resto.starts_with("admin/ubicaciones")
        || resto.starts_with("catalog/inventario")
        || resto.starts_with("catalog/configuracion-inventario")
    {
        return Some(par(escritura, "inventario:leer", "inventario:escribir"));
    }
    if resto.starts_with("catalog") {
        return Some(par(escritura, "catalogo:leer", "catalogo:escribir"));
    }
    if resto.starts_with("orders")
        || resto.starts_with("carrito")
        || resto.starts_with("pedidos")
        || resto.starts_with("entregas-digitales")
        || resto.starts_with("comandas")
        || resto.starts_with("mesas")
    {
        return Some(par(escritura, "pedidos:leer", "pedidos:escribir"));
    }
    if resto.starts_with("field") {
        return Some(par(escritura, "campo:leer", "campo:escribir"));
    }
    if resto.starts_with("logistica")
        || resto.starts_with("logistics")
        || resto.starts_with("envios")
        || resto.starts_with("admin/envios")
    {
        return Some(par(escritura, "logistica:leer", "logistica:escribir"));
    }
    if resto.starts_with("finanzas")
        || resto.starts_with("comercio")
        || resto.starts_with("fidelizacion")
        || resto.starts_with("contratos")
        || resto.starts_with("suscripciones")
    {
        return Some(par(escritura, "finanzas:leer", "finanzas:escribir"));
    }
    if resto.starts_with("empresarios/me/") {
        if resto.starts_with("empresarios/me/envios") {
            return Some(par(escritura, "logistica:leer", "logistica:escribir"));
        }
        if resto.starts_with("empresarios/me/tiendas") {
            return Some(par(escritura, "tiendas:leer", "tiendas:escribir"));
        }
        if resto.starts_with("empresarios/me/reportes") {
            return Some(par(escritura, "analitica:leer", "analitica:escribir"));
        }
        return Some(par(escritura, "finanzas:leer", "finanzas:escribir"));
    }
    if resto.starts_with("vendedores/me/") {
        if resto.starts_with("vendedores/me/ventas")
            || resto.starts_with("vendedores/me/liquidaciones")
            || resto.starts_with("vendedores/me/dispersion")
            || resto.starts_with("vendedores/me/fiscal")
        {
            return Some(par(escritura, "finanzas:leer", "finanzas:escribir"));
        }
        return Some(par(escritura, "tiendas:leer", "tiendas:escribir"));
    }
    if resto.starts_with("vendedores")
        || resto.starts_with("tiendas")
        || resto.starts_with("tienda/")
        || resto.starts_with("comprador")
        || resto.starts_with("admin/resenas")
    {
        return Some(par(escritura, "tiendas:leer", "tiendas:escribir"));
    }
    if resto.starts_with("admin/") {
        if resto.starts_with("admin/devoluciones")
            || resto.starts_with("admin/pagos")
            || resto.starts_with("admin/fulfillments")
        {
            return Some(par(escritura, "pedidos:leer", "pedidos:escribir"));
        }
        if resto.starts_with("admin/tipos-cambio")
            || resto.starts_with("admin/liquidaciones")
            || resto.starts_with("admin/dispersion")
            || resto.starts_with("admin/proveedores-pago")
        {
            return Some(par(escritura, "finanzas:leer", "finanzas:escribir"));
        }
        return Some(par(escritura, "empresa:leer", "empresa:escribir"));
    }
    if resto.starts_with("usuarios") {
        return Some(par(escritura, "personal:leer", "personal:escribir"));
    }
    if resto.starts_with("empresas") {
        let segmentos: Vec<&str> = resto.split('/').collect();
        let personal = segmentos.len() >= 3
            && matches!(
                segmentos[2],
                "roles"
                    | "puestos"
                    | "permisos"
                    | "asignaciones-personal"
                    | "invitaciones"
                    | "personal"
                    | "vendedores"
            );
        return if personal {
            Some(par(escritura, "personal:leer", "personal:escribir"))
        } else {
            Some(par(escritura, "empresa:leer", "empresa:escribir"))
        };
    }
    if resto.starts_with("negocios")
        || resto.starts_with("packs")
        || resto.starts_with("regiones-tributarias")
        || resto.starts_with("onboarding")
        || resto.starts_with("incorporaciones")
        || resto.starts_with("exportaciones")
        || resto.starts_with("configuracion")
        || resto.starts_with("plataforma")
    {
        return Some(par(escritura, "empresa:leer", "empresa:escribir"));
    }
    None
}

fn denegado(requerido: &str, concedidos: &[String]) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(json!({
            "codigo": "SCOPE_INSUFICIENTE",
            "mensaje": format!("La API key no tiene el scope requerido: {requerido}."),
            "detalles": {
                "scope_requerido": requerido,
                "scopes": concedidos,
            },
        })),
    )
        .into_response()
}

/// Middleware de defensa en profundidad para microservicios. Solo actua cuando
/// el gateway propago `x-user-scopes` (JWT emitido por una API key). Las rutas
/// fuera de `/api/v2/` (internas, salud) no se filtran aqui.
pub async fn exigir_scopes(request: Request, next: Next) -> Response {
    let Some(raw) = request
        .headers()
        .get(SCOPES_HEADER)
        .and_then(|valor| valor.to_str().ok())
    else {
        return next.run(request).await;
    };
    let concedidos = parse_header_scopes(raw);
    let ruta = request.uri().path();
    if !ruta.starts_with("/api/v2/") {
        return next.run(request).await;
    }
    let metodo = request.method().as_str();
    match scope_requerido(metodo, ruta) {
        Some(requerido) if permite_scope(&concedidos, requerido) => next.run(request).await,
        Some(requerido) => denegado(requerido, &concedidos),
        None => denegado("NO_DEFINIDO", &concedidos),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use axum::routing::get;
    use axum::Router;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn peticion(metodo: &str, ruta: &str, scopes: Option<&str>) -> HttpRequest<Body> {
        let mut builder = HttpRequest::builder().method(metodo).uri(ruta);
        if let Some(scopes) = scopes {
            builder = builder.header(SCOPES_HEADER, scopes);
        }
        builder.body(Body::empty()).expect("request")
    }

    #[test]
    fn debe_normalizar_scopes_y_rechazar_desconocidos_o_vacios() {
        let completos = normalizar_scopes(None).expect("default");
        assert_eq!(completos.len(), SCOPES.len());
        assert!(completos.contains(&"catalogo:leer".to_string()));

        let explicitos = normalizar_scopes(Some(&[
            "finanzas:leer".to_string(),
            "catalogo:leer".to_string(),
            "finanzas:leer".to_string(),
        ]))
        .expect("validos");
        assert_eq!(
            explicitos,
            vec!["catalogo:leer".to_string(), "finanzas:leer".to_string()]
        );

        assert!(normalizar_scopes(Some(&[])).is_err());
        assert!(normalizar_scopes(Some(&["catalogo:borrar".to_string()])).is_err());
    }

    #[test]
    fn debe_mapear_rutas_y_metodos_a_scopes() {
        assert_eq!(
            scope_requerido("GET", "/api/v2/catalog/items"),
            Some("catalogo:leer")
        );
        assert_eq!(
            scope_requerido("POST", "/api/v2/catalog/items"),
            Some("catalogo:escribir")
        );
        assert_eq!(
            scope_requerido("POST", "/api/v2/catalog/inventario/movimientos"),
            Some("inventario:escribir")
        );
        assert_eq!(
            scope_requerido("GET", "/api/v2/empresas/abc/roles"),
            Some("personal:leer")
        );
        assert_eq!(
            scope_requerido("GET", "/api/v2/empresas/abc/negocios"),
            Some("empresa:leer")
        );
        assert_eq!(
            scope_requerido("GET", "/api/v2/api-keys"),
            Some("api_keys:administrar")
        );
        assert_eq!(
            scope_requerido("POST", "/api/v2/api-keys/abc/rotar"),
            Some("api_keys:administrar")
        );
        assert_eq!(
            scope_requerido("GET", "/api/v2/orders/empresa/resumen?formato=inicio"),
            Some("pedidos:leer")
        );
        assert_eq!(
            scope_requerido("GET", "/api/v2/logistica/reportes"),
            Some("logistica:leer")
        );
        assert_eq!(
            scope_requerido("POST", "/api/v2/finanzas/asientos"),
            Some("finanzas:escribir")
        );
        assert_eq!(scope_requerido("GET", "/api/v2/desconocido"), None);
        assert_eq!(scope_requerido("GET", "/internal/orders"), None);
    }

    #[test]
    fn debe_propagar_permisos_y_denegar_sin_scope_en_el_middleware() {
        let app = Router::new()
            .route(
                "/api/v2/catalog/items",
                get(|| async { "ok" }).post(|| async { "creado" }),
            )
            .layer(axum::middleware::from_fn(exigir_scopes));

        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let status_sin_header = runtime.block_on(async {
            app.clone()
                .oneshot(peticion("GET", "/api/v2/catalog/items", None))
                .await
                .expect("respuesta")
                .status()
        });
        assert_eq!(status_sin_header, StatusCode::OK);

        let (status_ok, body_ok) = runtime.block_on(async {
            let respuesta = app
                .clone()
                .oneshot(peticion(
                    "GET",
                    "/api/v2/catalog/items",
                    Some("catalogo:leer,pedidos:leer"),
                ))
                .await
                .expect("respuesta");
            let status = respuesta.status();
            let bytes = respuesta
                .into_body()
                .collect()
                .await
                .expect("body")
                .to_bytes();
            (status, bytes)
        });
        assert_eq!(status_ok, StatusCode::OK);
        assert_eq!(&body_ok[..], b"ok");

        let (status_denegado, body_denegado) = runtime.block_on(async {
            let respuesta = app
                .clone()
                .oneshot(peticion(
                    "POST",
                    "/api/v2/catalog/items",
                    Some("catalogo:leer"),
                ))
                .await
                .expect("respuesta");
            let status = respuesta.status();
            let bytes = respuesta
                .into_body()
                .collect()
                .await
                .expect("body")
                .to_bytes();
            (status, bytes)
        });
        assert_eq!(status_denegado, StatusCode::FORBIDDEN);
        let cuerpo: serde_json::Value = serde_json::from_slice(&body_denegado).expect("json");
        assert_eq!(cuerpo["codigo"], "SCOPE_INSUFICIENTE");
        assert_eq!(cuerpo["detalles"]["scope_requerido"], "catalogo:escribir");
    }
}
