//! Router HTTP y middlewares transversales.
//!
//! En el andamiaje solo viven las rutas de infraestructura (`/health`,
//! `/metrics`, `/docs`). Las rutas de identidad se añaden en los PR 2-7 con la
//! misma composición de capas (envelope, correlación y métricas).

pub mod api_keys;
pub mod auditoria;
pub mod auth;
pub mod capacidades;
pub mod configuracion_sitio;
pub mod empresas;
pub mod empresas_logistica;
pub mod envelope;
pub mod extensiones;
pub mod internal;
pub mod invitaciones_tienda;
pub mod negocios;
pub mod onboarding;
pub mod packs;
pub mod partes;
pub mod personal;
pub mod plataforma;
pub mod regiones;
pub mod registros;
pub mod usuarios;
pub mod validacion;

use crate::auth::UsuarioContexto;
use crate::campos;
use crate::config::Config;
use crate::logs::{ejecutar_con_contexto, ContextoCorrelacion};
use crate::metrics::Metrics;
use crate::state::AppState;
use axum::extract::{FromRequest, MatchedPath, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde_json::Value;
use std::time::Instant;
use uuid::Uuid;

/// Documento OpenAPI público versionado (golden del contrato, R-C-7).
const OPENAPI_PUBLICO: &str =
    include_str!("../../../../docs/openapi/identity-service/public.openapi.json");

const DOCS_HTML: &str = r#"<!doctype html>
<html lang="es">
  <head>
    <meta charset="utf-8" />
    <title>Core Engine · identity-service</title>
    <link rel="stylesheet" href="https://unpkg.com/swagger-ui-dist@5/swagger-ui.css" />
  </head>
  <body>
    <div id="swagger-ui"></div>
    <script src="https://unpkg.com/swagger-ui-dist@5/swagger-ui-bundle.js"></script>
    <script>
      window.ui = SwaggerUIBundle({ url: '/docs-json', dom_id: '#swagger-ui' });
    </script>
  </body>
</html>
"#;

const ESQUEMA_VERSION_ESPERADA: &str = "20261231_01_api_key_scopes_auditoria.sql";

pub fn build_router(state: AppState) -> Router {
    let router = Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/metrics", get(metrics))
        .route("/docs", get(docs))
        .route("/docs-json", get(docs_json))
        .route("/api/v2/auth/registro", post(auth::registrar))
        .route("/api/v2/auth/login", post(auth::login))
        .route("/api/v2/auth/refresh", post(auth::refresh))
        .route("/api/v2/auth/negocio-activo", post(auth::cambiar_negocio))
        .route("/api/v2/auth/negocios", get(auth::negocios_disponibles))
        .route("/api/v2/auth/logout", post(auth::logout))
        .route("/api/v2/auth/crear-usuario", post(auth::crear_usuario))
        .route(
            "/api/v2/auth/cambiar-contrasena",
            post(auth::cambiar_contrasena),
        )
        .route(
            "/api/v2/auth/restablecer-contrasena",
            post(auth::restablecer_contrasena),
        )
        .route(
            "/api/v2/auth/restablecer-contrasena/confirmar",
            post(auth::confirmar_restablecimiento),
        )
        .route(
            "/api/v2/auth/verificar-correo",
            post(auth::verificar_correo),
        )
        .route(
            "/api/v2/auth/reenviar-verificacion",
            post(auth::reenviar_verificacion),
        )
        .route("/api/v2/auth/mfa/iniciar", post(auth::mfa_iniciar))
        .route("/api/v2/auth/mfa/confirmar", post(auth::mfa_confirmar))
        .route("/api/v2/auth/mfa/desactivar", post(auth::mfa_desactivar))
        .route("/api/v2/auth/sesiones", get(auth::sesiones))
        .route("/api/v2/auth/sesiones/{id}", delete(auth::revocar_sesion))
        .route("/api/v2/auth/me", get(auth::me))
        .route(
            "/api/v2/api-keys",
            get(api_keys::listar).post(api_keys::crear),
        )
        .route("/api/v2/api-keys/{id}", delete(api_keys::revocar))
        .route("/api/v2/api-keys/{id}/rotar", post(api_keys::rotar))
        .route("/api/v2/auth/token", post(api_keys::token))
        .route(
            "/api/v2/auth/vincular-personal",
            post(auth::vincular_personal),
        )
        .route("/api/v2/usuarios", get(usuarios::listar))
        .route("/api/v2/usuarios/{id}", get(usuarios::obtener))
        .route("/api/v2/usuarios/{id}/mfa/reset", post(usuarios::reset_mfa))
        .route(
            "/api/v2/usuarios/{id}/telefono",
            patch(usuarios::actualizar_telefono),
        )
        .route(
            "/api/v2/usuarios/{id}/avatar",
            patch(usuarios::actualizar_avatar),
        )
        .route("/api/v2/empresas", post(empresas::crear))
        .route(
            "/api/v2/logistics/companies",
            post(empresas_logistica::crear),
        )
        .route("/api/v2/empresas/{id}", get(empresas::obtener))
        .route(
            "/api/v2/empresas/{id}/perfil",
            patch(empresas::actualizar_perfil),
        )
        .route(
            "/api/v2/empresas/{id}/estado",
            patch(empresas::cambiar_estado),
        )
        .route(
            "/api/v2/empresas/{id}/exportacion",
            get(empresas::exportar).post(empresas::iniciar_exportacion),
        )
        .route(
            "/api/v2/empresas/{id}/exportacion/{job_id}",
            get(empresas::estado_exportacion),
        )
        .route(
            "/api/v2/exportaciones/{job_id}/descarga",
            get(empresas::descargar_exportacion),
        )
        .route(
            "/api/v2/empresas/{id}/eliminacion",
            get(empresas::consultar_eliminacion)
                .post(empresas::solicitar_eliminacion)
                .delete(empresas::cancelar_eliminacion),
        )
        .route(
            "/api/v2/empresas/{id}/eliminacion/purgar",
            post(empresas::purgar_eliminacion),
        )
        .route(
            "/api/v2/empresas/{id}/pack",
            patch(empresas::actualizar_pack),
        )
        .route(
            "/api/v2/empresas/{id}/slug",
            patch(empresas::actualizar_slug),
        )
        .route(
            "/api/v2/empresas/{id}/vendedores",
            post(empresas::crear_vendedor),
        )
        .route(
            "/api/v2/configuracion/sitio",
            get(configuracion_sitio::obtener).patch(configuracion_sitio::actualizar),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes",
            get(partes::listar).post(partes::crear),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes/{parte_id}",
            get(partes::obtener)
                .patch(partes::actualizar)
                .delete(partes::eliminar),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes/{parte_id}/contactos",
            get(partes::listar_contactos).post(partes::crear_contacto),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes/{parte_id}/contactos/{contacto_id}",
            patch(partes::actualizar_contacto).delete(partes::eliminar_contacto),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes/{parte_id}/direcciones",
            get(partes::listar_direcciones).post(partes::crear_direccion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes/{parte_id}/direcciones/{direccion_id}",
            patch(partes::actualizar_direccion).delete(partes::eliminar_direccion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes/{parte_id}/relaciones",
            get(partes::listar_relaciones).post(partes::crear_relacion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes/{parte_id}/relaciones/{relacion_id}",
            delete(partes::eliminar_relacion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros",
            get(registros::listar).post(registros::crear),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros/{registro_id}",
            get(registros::obtener)
                .patch(registros::actualizar)
                .delete(registros::eliminar),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/registros/esquemas",
            get(registros::listar_esquemas),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/registros/esquemas/{tipo}",
            get(registros::obtener_esquema).put(registros::guardar_esquema),
        )
        .route("/internal/usuarios/{id}", get(internal::usuario))
        .route("/internal/vendedores", get(internal::vendedores))
        .route(
            "/internal/contar-vendedores",
            get(internal::contar_vendedores),
        )
        .route("/internal/empresas/{id}", get(internal::empresa))
        .route(
            "/internal/empresas/{id}/configuracion",
            get(internal::empresa_configuracion),
        )
        .route("/internal/empresas/{id}/tema", get(internal::empresa_tema))
        .route(
            "/internal/configuracion-sitio/tema",
            get(internal::plataforma_tema),
        )
        .route(
            "/internal/empresas/capacidades",
            post(internal::capacidades_empresas),
        )
        .route(
            "/internal/plataforma/tiendas/limite",
            post(internal::limite_tiendas),
        )
        .route(
            "/internal/plataforma/almacenes/limite",
            post(internal::limite_almacenes),
        )
        .route("/internal/negocios/addons", post(internal::addon_negocio))
        .route(
            "/internal/extensiones/valores",
            post(internal::valores_extensiones),
        )
        .route("/internal/partes", post(internal::crear_parte))
        .route("/internal/partes/{id}", get(internal::parte))
        .route(
            "/api/v2/empresas/{empresa_id}/extensiones",
            get(extensiones::listar).post(extensiones::crear),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/extensiones/{codigo}",
            patch(extensiones::cambiar_estado),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/extensiones/{codigo}/validar",
            post(extensiones::validar_datos),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/extensiones/{codigo}/valores/{recurso_id}",
            get(extensiones::obtener_valores)
                .put(extensiones::guardar_valores)
                .delete(extensiones::eliminar_valores),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/negocios",
            get(negocios::listar).post(negocios::crear),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/negocios/{negocio_id}",
            patch(negocios::renombrar),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/plantillas",
            post(negocios::aplicar_plantilla),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/estado",
            patch(negocios::archivar),
        )
        .route("/api/v2/negocios/plantillas", get(negocios::plantillas))
        .route(
            "/api/v2/empresas/{empresa_id}/personal/{usuario_id}/transferir",
            post(personal::transferir),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/auditoria",
            get(auditoria::listar),
        )
        .route(
            "/api/v2/admin/auditoria/retencion",
            post(auditoria::purgar_retencion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/permisos",
            get(personal::listar_permisos),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/roles",
            get(personal::listar_roles).post(personal::crear_rol),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/roles/{rol_id}",
            patch(personal::actualizar_rol).delete(personal::eliminar_rol),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/puestos",
            get(personal::listar_puestos).post(personal::crear_puesto),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/puestos/{puesto_id}",
            patch(personal::actualizar_puesto).delete(personal::eliminar_puesto),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/asignaciones-personal",
            get(personal::listar_asignaciones).post(personal::asignar),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/asignaciones-personal/{asignacion_id}",
            patch(personal::actualizar_asignacion).delete(personal::eliminar_asignacion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/invitaciones/personal",
            get(personal::listar_invitaciones).post(personal::crear_invitacion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_id}",
            patch(personal::actualizar_invitacion).delete(personal::eliminar_invitacion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_id}/revocar",
            post(personal::revocar_invitacion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_id}/reenviar",
            post(personal::reenviar_invitacion),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/invitaciones/tienda",
            get(invitaciones_tienda::listar).post(invitaciones_tienda::crear),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/invitaciones/tienda/{invitacion_id}/revocar",
            post(invitaciones_tienda::revocar),
        )
        .route(
            "/api/v2/incorporaciones/{token}",
            get(personal::consultar_invitacion),
        )
        .route(
            "/api/v2/incorporaciones/{token}/aceptar",
            post(personal::aceptar_invitacion),
        )
        .route(
            "/api/v2/incorporaciones/{token}/aceptar-existente",
            post(personal::aceptar_invitacion_existente),
        )
        .route(
            "/api/v2/incorporaciones/tienda/{token}",
            get(invitaciones_tienda::consultar),
        )
        .route(
            "/api/v2/incorporaciones/tienda/{token}/aceptar",
            post(invitaciones_tienda::aceptar),
        )
        .route(
            "/api/v2/incorporaciones/tienda/{token}/aceptar-existente",
            post(invitaciones_tienda::aceptar_existente),
        )
        .route("/api/v2/regiones-tributarias", get(regiones::listar))
        .route(
            "/api/v2/empresas/{empresa_id}/region-tributaria",
            get(regiones::obtener).put(regiones::actualizar),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/capacidades",
            get(capacidades::listar),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/features",
            get(capacidades::manifiesto),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/capacidades/{capacidad}",
            patch(capacidades::actualizar),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/capacidades",
            get(capacidades::listar_negocio),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/features",
            get(capacidades::manifiesto_negocio),
        )
        .route(
            "/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/capacidades/{capacidad}",
            patch(capacidades::actualizar_negocio),
        )
        .route("/api/v2/onboarding", post(onboarding::crear))
        .route("/api/v2/onboarding/{id}", get(onboarding::estado))
        .route("/api/v2/plataforma/planes", get(plataforma::planes))
        .route(
            "/api/v2/plataforma/suscripciones/me",
            get(plataforma::mi_suscripcion),
        )
        .route(
            "/api/v2/plataforma/suscripciones",
            post(plataforma::solicitar),
        )
        .route(
            "/api/v2/admin/plataforma/suscripciones",
            get(plataforma::listar),
        )
        .route(
            "/api/v2/admin/plataforma/suscripciones/{id}/confirmar",
            post(plataforma::confirmar),
        )
        .route(
            "/api/v2/admin/plataforma/suscripciones/{id}/cancelar",
            post(plataforma::cancelar),
        )
        .route("/api/v2/packs", get(packs::listar).post(packs::crear))
        .route(
            "/api/v2/packs/modelos-operacion",
            get(packs::listar_modelos).post(packs::crear_modelo),
        )
        .route("/api/v2/packs/verticales", get(packs::listar_verticales))
        .route(
            "/api/v2/packs/{codigo}/{version}/regiones",
            get(packs::regiones_listar).put(packs::regiones_guardar),
        )
        .route("/api/v2/packs/{codigo}/{version}", get(packs::obtener))
        .fallback(no_encontrado)
        .with_state(state.clone());
    aplicar_capas(router, state)
}

/// Capas en el mismo orden que los interceptores globales de Nest:
/// correlación (más externa) → idempotencia → métricas → envelope → handler.
pub(crate) fn aplicar_capas(router: Router, state: AppState) -> Router {
    let idempotencia = match state.db() {
        Ok(db) => {
            idempotencia_http::Idempotencia::nueva(std::sync::Arc::clone(db), "identity-service")
        }
        Err(_) => {
            idempotencia_http::Idempotencia::<crate::db::Db>::sin_proveedor("identity-service")
        }
    };
    let idempotencia = std::sync::Arc::new(idempotencia);
    router
        .layer(middleware::from_fn(envelope::envelope))
        .layer(middleware::from_fn_with_state(state.clone(), metricas))
        .layer(middleware::from_fn_with_state(
            idempotencia,
            idempotencia_http::middleware::<crate::db::Db>,
        ))
        .layer(axum::middleware::from_fn(api_scopes::exigir_scopes))
        .layer(middleware::from_fn_with_state(state, correlacion))
}

async fn health(State(state): State<AppState>) -> Json<crate::metrics::MetricaSalud> {
    Json(state.metrics.salud())
}

async fn ready(State(state): State<AppState>) -> impl IntoResponse {
    let (db_lista, esquema_listo) = match state.db() {
        Ok(db) => (
            db.ping().await,
            db.esquema_migrado(ESQUEMA_VERSION_ESPERADA).await,
        ),
        Err(_) => (false, false),
    };
    let listo = db_lista && esquema_listo;
    let status = if listo {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(serde_json::json!({
            "listo": listo,
            "checks": {
                "db": db_lista,
                "rabbitmq": true,
                "esquema": esquema_listo
            },
            "esquema_version": ESQUEMA_VERSION_ESPERADA
        })),
    )
}

async fn metrics(State(state): State<AppState>) -> impl IntoResponse {
    (
        [(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )],
        state.metrics.texto(),
    )
}

async fn docs() -> Html<&'static str> {
    Html(DOCS_HTML)
}

async fn docs_json() -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        OPENAPI_PUBLICO,
    )
}

async fn no_encontrado() -> Response {
    crate::errors::ApiError::nueva(
        "NO_ENCONTRADO",
        "Ruta no encontrada.",
        StatusCode::NOT_FOUND,
    )
    .into_response()
}

/// Cuerpo JSON con el shape de error de Nest cuando el payload es inválido.
/// Un cuerpo vacío se trata como `null` (igual que el body-parser de Express).
pub struct Cuerpo(pub Value);

impl<S> FromRequest<S> for Cuerpo
where
    S: Send + Sync,
{
    type Rejection = crate::errors::ApiError;

    async fn from_request(request: Request, _state: &S) -> Result<Self, Self::Rejection> {
        let bytes = axum::body::to_bytes(request.into_body(), 100 * 1024)
            .await
            .map_err(|_| {
                crate::errors::ApiError::nueva(
                    "HTTP_413",
                    "El cuerpo de la peticion excede el limite permitido.",
                    StatusCode::PAYLOAD_TOO_LARGE,
                )
            })?;
        if bytes.is_empty() {
            return Ok(Cuerpo(Value::Null));
        }
        serde_json::from_slice(&bytes).map(Cuerpo).map_err(|_| {
            crate::errors::ApiError::nueva(
                "SOLICITUD_INVALIDA",
                "Peticion invalida.",
                StatusCode::BAD_REQUEST,
            )
        })
    }
}

/// ID de correlación, logs de petición y contexto para RLS.
async fn correlacion(State(state): State<AppState>, request: Request, next: Next) -> Response {
    if !crate::auth::firma_identidad_valida_request(
        request.headers(),
        state.config.identity_signing_key.as_deref(),
        state.config.identidad_firma_obligatoria,
        request.method().as_str(),
        request
            .uri()
            .path_and_query()
            .map(|valor| valor.as_str())
            .unwrap_or("/"),
    ) {
        return crate::errors::ApiError::no_autorizado("Firma de identidad invalida o expirada.")
            .into_response();
    }

    let request_id = request
        .headers()
        .get("x-request-id")
        .and_then(|valor| valor.to_str().ok())
        .map(|valor| valor.trim().to_string())
        .filter(|valor| !valor.is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    let usuario = UsuarioContexto::desde_headers(request.headers());
    let ruta_actual = request.uri().path();
    let interna = ruta_actual.starts_with("/internal/")
        && state
            .config
            .internal_api_key
            .as_deref()
            .is_some_and(|esperada| {
                !esperada.is_empty()
                    && request
                        .headers()
                        .get("x-internal-key")
                        .and_then(|valor| valor.to_str().ok())
                        .is_some_and(|clave| clave == esperada)
            });
    // Flujos públicos de autenticación que deben resolver usuarios entre tenants
    // (login, registro, refresco, recuperación, verificación y API keys).
    let auth_publico = matches!(
        ruta_actual,
        "/api/v2/auth/registro"
            | "/api/v2/auth/login"
            | "/api/v2/auth/refresh"
            | "/api/v2/auth/token"
            | "/api/v2/auth/restablecer-contrasena"
            | "/api/v2/auth/restablecer-contrasena/confirmar"
            | "/api/v2/auth/verificar-correo"
            | "/api/v2/auth/reenviar-verificacion"
    ) || ruta_actual.starts_with("/api/v2/incorporaciones/");
    let usuario_id = usuario
        .as_ref()
        .map(|u| u.user_id.clone())
        .or_else(|| Some("00000000-0000-0000-0000-000000000000".to_string()));
    // Las incorporaciones resuelven la invitación por token antes de aplicar
    // la membresía; el contexto RLS debe poder leerla aunque el invitado ya
    // tenga sesión de otro tenant (aceptar-existente). La autorización fina la
    // hace el handler a partir del token firmado y del actor autenticado.
    let rol_ctx = if ruta_actual.starts_with("/api/v2/incorporaciones/") {
        Some("super_admin".to_string())
    } else {
        usuario.as_ref().map(|u| u.rol.clone()).or_else(|| {
            Some(
                if interna || auth_publico {
                    "super_admin"
                } else {
                    "anon"
                }
                .to_string(),
            )
        })
    };
    let metodo = request.method().as_str().to_string();
    let ruta = request
        .uri()
        .path_and_query()
        .map(|valor| valor.as_str().to_string())
        .unwrap_or_else(|| request.uri().path().to_string());
    let contexto = ContextoCorrelacion {
        request_id: request_id.clone(),
        servicio: state.config.servicio.clone(),
        usuario_id: usuario_id.clone(),
        rol: rol_ctx.clone(),
        tenant_id: usuario.as_ref().and_then(|u| u.tenant_id.clone()),
        negocio_id: usuario.as_ref().and_then(|u| u.negocio_id.clone()),
    };

    let mut response = ejecutar_con_contexto(contexto, async move {
        crate::logs::info(
            "http",
            campos! {
                "msg": "peticion",
                "metodo": metodo,
                "ruta": ruta,
                "usuario": usuario_id,
            },
        );
        next.run(request).await
    })
    .await;
    if let Ok(valor) = HeaderValue::from_str(&request_id) {
        response.headers_mut().insert("x-request-id", valor);
    }
    response
}

/// Latencia, totales y errores por ruta (mismos nombres que `MetricsService`).
async fn metricas(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let metodo = request.method().as_str().to_string();
    let plantilla = request
        .extensions()
        .get::<MatchedPath>()
        .map(|ruta| ruta.as_str().to_string());
    let inicio = Instant::now();
    let response = next.run(request).await;
    let ruta = plantilla.unwrap_or_else(|| "/_unmatched".to_string());
    state.metrics.registrar_peticion(
        &metodo,
        &ruta,
        response.status().as_u16(),
        inicio.elapsed().as_millis() as u64,
    );
    response
}

/// Construye el estado de pruebas sin depender de infraestructura.
pub fn estado_de_prueba(config: Config) -> AppState {
    let metrics = Metrics::nueva(config.servicio.clone());
    AppState::nueva(config, std::sync::Arc::new(metrics))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use axum::body::Body;
    use axum::http::Request as HttpRequest;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    fn config() -> Config {
        Config::from_pairs([("SERVICIO", "identity-service")]).expect("config")
    }

    async fn cuerpo(response: Response) -> String {
        let bytes = response
            .into_body()
            .collect()
            .await
            .expect("cuerpo")
            .to_bytes();
        String::from_utf8(bytes.to_vec()).expect("utf8")
    }

    #[tokio::test]
    async fn debe_responder_salud_sin_envelope() {
        let app = build_router(estado_de_prueba(config()));
        let response = app
            .oneshot(
                HttpRequest::get("/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let valor: serde_json::Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["servicio"], "identity-service");
        assert!(valor["uptime_seg"].is_number());
        assert!(valor.get("data").is_none());
    }

    #[tokio::test]
    async fn debe_exponer_metricas_en_texto_prometheus() {
        let state = estado_de_prueba(config());
        let app = build_router(state);
        let _ = app
            .clone()
            .oneshot(
                HttpRequest::get("/health")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("health");
        let response = app
            .oneshot(
                HttpRequest::get("/metrics")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("metrics");
        assert_eq!(response.status(), StatusCode::OK);
        let texto = cuerpo(response).await;
        assert!(texto.contains("core_engine_http_requests_total"));
        assert!(texto.contains("ruta=\"/health\""));
    }

    #[tokio::test]
    async fn debe_responder_404_estructurado_en_rutas_desconocidas() {
        let app = build_router(estado_de_prueba(config()));
        let response = app
            .oneshot(
                HttpRequest::get("/api/v2/desconocido")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let valor: serde_json::Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["codigo"], "NO_ENCONTRADO");
    }

    #[tokio::test]
    async fn debe_exigir_firma_de_identidad_en_produccion() {
        let mut produccion = std::collections::HashMap::new();
        produccion.insert("NODE_ENV", "production");
        produccion.insert("JWT_SECRET", "s3creto");
        produccion.insert("IDENTITY_SIGNING_KEY", "clave");
        produccion.insert("ADMIN_EMAIL", "admin@test.dev");
        produccion.insert("ADMIN_PASSWORD", "AdminSeguro2026!");
        produccion.insert("EMAIL_MODE", "log");
        for (_, variable) in crate::config::INTERNAL_KEY_VARS {
            produccion.insert(variable, "clave-interna");
        }
        let state = estado_de_prueba(Config::from_pairs(produccion).expect("config"));
        let app = aplicar_capas(
            Router::new()
                .route(
                    "/api/v2/auth/prueba",
                    get(|| async { Json(serde_json::json!({ "ok": true })) }),
                )
                .with_state(state.clone()),
            state,
        );
        let sin_firma = app
            .clone()
            .oneshot(
                HttpRequest::get("/api/v2/auth/prueba")
                    .header("x-user-id", "u-1")
                    .header("x-user-rol", "empresario")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(sin_firma.status(), StatusCode::UNAUTHORIZED);

        let ahora = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("reloj")
            .as_secs() as i64;
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-request-id", "req-1".parse().expect("header"));
        headers.insert("x-user-id", "u-1".parse().expect("header"));
        headers.insert("x-user-rol", "empresario".parse().expect("header"));
        crate::auth::firmar_identidad_prueba(
            &mut headers,
            "clave",
            "GET",
            "/api/v2/auth/prueba",
            ahora,
        );
        let mut request = HttpRequest::get("/api/v2/auth/prueba")
            .body(Body::empty())
            .expect("request");
        *request.headers_mut() = headers;
        let firmada = app.oneshot(request).await.expect("response");
        assert_eq!(firmada.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn debe_envolver_las_rutas_publicas_y_propagar_request_id() {
        let state = estado_de_prueba(config());
        let app = aplicar_capas(
            Router::new()
                .route(
                    "/api/v2/auth/prueba",
                    get(|| async { Json(serde_json::json!({ "ok": true })) }),
                )
                .with_state(state.clone()),
            state,
        );
        let response = app
            .oneshot(
                HttpRequest::get("/api/v2/auth/prueba")
                    .header("x-request-id", "req-42")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.headers()["x-request-id"], "req-42");
        let valor: serde_json::Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["data"]["ok"], true);
        assert_eq!(valor["meta"]["path"], "/api/v2/auth/prueba");
        assert_eq!(valor["meta"]["statusCode"], 200);
    }

    #[tokio::test]
    async fn debe_servir_el_openapi_versionado() {
        let app = build_router(estado_de_prueba(config()));
        let response = app
            .oneshot(
                HttpRequest::get("/docs-json")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK);
        let valor: serde_json::Value = serde_json::from_str(&cuerpo(response).await).expect("json");
        assert_eq!(valor["x-servicio"], "identity-service");
    }
}
