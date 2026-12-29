//! Handlers de personal e incorporaciones.

use super::validacion::{campo, validar, Regla, ReglaCampo};
use super::Cuerpo;
use crate::auth::UsuarioContexto;
use crate::dominio::personal::{
    AceptarInvitacion, ActualizarAsignacion, ActualizarInvitacion, ActualizarPuesto, ActualizarRol,
    AsignarPersonal, CrearInvitacion, CrearPuesto, CrearRol, TransferirPersonal,
};
use crate::errors::ApiError;
use crate::state::AppState;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::Value;

const ROL: &[ReglaCampo] = &[
    campo("codigo", true, &[Regla::Texto, Regla::Coincide("segmento")]),
    campo("nombre", true, &[Regla::Texto, Regla::Longitud(2, 120)]),
    campo(
        "descripcion",
        false,
        &[Regla::Texto, Regla::MaxLongitud(500)],
    ),
    campo("permisos", true, &[Regla::Objeto]),
    campo("negocio_id", false, &[Regla::Uuid]),
];

const PUESTO: &[ReglaCampo] = &[
    campo("codigo", true, &[Regla::Texto, Regla::Coincide("segmento")]),
    campo("nombre", true, &[Regla::Texto, Regla::Longitud(2, 120)]),
    campo("tipo", false, &[Regla::Texto, Regla::Coincide("segmento")]),
    campo("tienda_id", false, &[Regla::Uuid]),
    campo("negocio_id", false, &[Regla::Uuid]),
    campo("metadata", false, &[Regla::Objeto]),
];

const ASIGNACION: &[ReglaCampo] = &[
    campo("usuario_id", true, &[Regla::Uuid]),
    campo("rol_empresa_id", true, &[Regla::Uuid]),
    campo("tienda_id", false, &[Regla::Uuid]),
    campo("puesto_id", false, &[Regla::Uuid]),
    campo("negocio_id", false, &[Regla::Uuid]),
    campo(
        "participacion_porcentaje",
        false,
        &[Regla::Entero, Regla::Min(0.0), Regla::Max(100.0)],
    ),
    campo("metadata", false, &[Regla::Objeto]),
];

const ASIGNACION_ACTUALIZAR: &[ReglaCampo] = &[
    campo("rol_empresa_id", false, &[Regla::Uuid]),
    campo("tienda_id", false, &[Regla::Uuid]),
    campo("puesto_id", false, &[Regla::Uuid]),
    campo(
        "participacion_porcentaje",
        false,
        &[Regla::Entero, Regla::Min(0.0), Regla::Max(100.0)],
    ),
    campo(
        "estado",
        false,
        &[Regla::En(&["activa", "suspendida", "finalizada"])],
    ),
];

const INVITACION: &[ReglaCampo] = &[
    campo("correo", true, &[Regla::Correo]),
    campo("nombre", false, &[Regla::Texto, Regla::Longitud(2, 120)]),
    campo("tipo", false, &[Regla::En(&["invitacion", "contratacion"])]),
    campo("canal", false, &[Regla::En(&["email", "whatsapp"])]),
    campo("rol_empresa_id", true, &[Regla::Uuid]),
    campo("tienda_id", false, &[Regla::Uuid]),
    campo("puesto_id", false, &[Regla::Uuid]),
    campo("negocio_id", false, &[Regla::Uuid]),
    campo(
        "participacion_porcentaje",
        false,
        &[Regla::Entero, Regla::Min(0.0), Regla::Max(100.0)],
    ),
    campo("metadata", false, &[Regla::Objeto]),
];

const INVITACION_ACTUALIZAR: &[ReglaCampo] = &[
    campo("nombre", false, &[Regla::Texto, Regla::Longitud(2, 120)]),
    campo("tipo", false, &[Regla::En(&["invitacion", "contratacion"])]),
    campo("rol_empresa_id", false, &[Regla::Uuid]),
    campo("tienda_id", false, &[Regla::Uuid]),
    campo("puesto_id", false, &[Regla::Uuid]),
    campo(
        "participacion_porcentaje",
        false,
        &[Regla::Entero, Regla::Min(0.0), Regla::Max(100.0)],
    ),
];

const ROL_ACTUALIZAR: &[ReglaCampo] = &[
    campo(
        "codigo",
        false,
        &[Regla::Texto, Regla::Coincide("segmento")],
    ),
    campo("nombre", false, &[Regla::Texto, Regla::Longitud(2, 120)]),
    campo(
        "descripcion",
        false,
        &[Regla::Texto, Regla::MaxLongitud(500)],
    ),
    campo("permisos", false, &[Regla::Objeto]),
    campo("activo", false, &[Regla::Booleano]),
];

const PUESTO_ACTUALIZAR: &[ReglaCampo] = &[
    campo(
        "codigo",
        false,
        &[Regla::Texto, Regla::Coincide("segmento")],
    ),
    campo("nombre", false, &[Regla::Texto, Regla::Longitud(2, 120)]),
    campo("tipo", false, &[Regla::Texto, Regla::Coincide("segmento")]),
    campo("tienda_id", false, &[Regla::Uuid]),
    campo("metadata", false, &[Regla::Objeto]),
    campo("activo", false, &[Regla::Booleano]),
];

const TRANSFERIR: &[ReglaCampo] = &[
    campo("origen_id", true, &[Regla::Uuid]),
    campo("destino_id", true, &[Regla::Uuid]),
    campo("rol_empresa_id", true, &[Regla::Uuid]),
    campo("tienda_id", false, &[Regla::Uuid]),
    campo("puesto_id", false, &[Regla::Uuid]),
];

const ACEPTAR: &[ReglaCampo] = &[
    campo("nombre", true, &[Regla::Texto, Regla::Longitud(2, 120)]),
    campo("contrasena", true, &[Regla::Texto, Regla::MinLongitud(8)]),
];

fn created(valor: Value) -> Result<Response, ApiError> {
    Ok((StatusCode::CREATED, Json(valor)).into_response())
}

fn ok(valor: Value) -> Result<Response, ApiError> {
    Ok(Json(valor).into_response())
}

fn actor(headers: &HeaderMap) -> Result<UsuarioContexto, ApiError> {
    // La autorización fina por empresa/negocio y permisos se resuelve en el
    // dominio; aquí solo se exige un contexto de identidad válido.
    UsuarioContexto::desde_headers_o_error(headers)
}

/// GET /api/v2/empresas/:empresa_id/permisos
pub async fn listar_permisos(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let permisos = state
        .servicios()?
        .personal
        .listar_permisos(&actor, &empresa_id)
        .await?;
    ok(Value::Array(permisos))
}

pub async fn crear_rol(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(ROL, &dto)?;
    let actor = actor(&headers)?;
    let rol = state
        .servicios()?
        .personal
        .crear_rol(
            &actor,
            &empresa_id,
            CrearRol {
                codigo: texto(&dto, "codigo"),
                nombre: texto(&dto, "nombre"),
                descripcion: dto
                    .get("descripcion")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                permisos: dto
                    .get("permisos")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({})),
                negocio_id: dto
                    .get("negocio_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            },
        )
        .await?;
    created(rol)
}

pub async fn listar_roles(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let roles = state
        .servicios()?
        .personal
        .listar_roles(&actor, &empresa_id)
        .await?;
    ok(Value::Array(roles))
}

pub async fn actualizar_rol(
    State(state): State<AppState>,
    Path((empresa_id, rol_id)): Path<(String, String)>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(ROL_ACTUALIZAR, &dto)?;
    let actor = actor(&headers)?;
    let rol = state
        .servicios()?
        .personal
        .actualizar_rol(
            &actor,
            &empresa_id,
            &rol_id,
            ActualizarRol {
                codigo: opcional_texto(&dto, "codigo"),
                nombre: opcional_texto(&dto, "nombre"),
                descripcion: opcional_texto(&dto, "descripcion"),
                permisos: opcional_valor(&dto, "permisos"),
                activo: dto.get("activo").and_then(Value::as_bool),
            },
        )
        .await?;
    ok(rol)
}

pub async fn eliminar_rol(
    State(state): State<AppState>,
    Path((empresa_id, rol_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let respuesta = state
        .servicios()?
        .personal
        .eliminar_rol(&actor, &empresa_id, &rol_id)
        .await?;
    ok(respuesta)
}

pub async fn crear_puesto(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(PUESTO, &dto)?;
    let actor = actor(&headers)?;
    let puesto = state
        .servicios()?
        .personal
        .crear_puesto(
            &actor,
            &empresa_id,
            CrearPuesto {
                codigo: texto(&dto, "codigo"),
                nombre: texto(&dto, "nombre"),
                tipo: dto.get("tipo").and_then(Value::as_str).map(str::to_string),
                tienda_id: dto
                    .get("tienda_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                negocio_id: dto
                    .get("negocio_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                metadata: dto.get("metadata").cloned(),
            },
        )
        .await?;
    created(puesto)
}

pub async fn listar_puestos(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let puestos = state
        .servicios()?
        .personal
        .listar_puestos(&actor, &empresa_id)
        .await?;
    ok(Value::Array(puestos))
}

pub async fn actualizar_puesto(
    State(state): State<AppState>,
    Path((empresa_id, puesto_id)): Path<(String, String)>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(PUESTO_ACTUALIZAR, &dto)?;
    let actor = actor(&headers)?;
    let puesto = state
        .servicios()?
        .personal
        .actualizar_puesto(
            &actor,
            &empresa_id,
            &puesto_id,
            ActualizarPuesto {
                codigo: opcional_texto(&dto, "codigo"),
                nombre: opcional_texto(&dto, "nombre"),
                tipo: opcional_texto(&dto, "tipo"),
                tienda_id: opcional_uuid_anulable(&dto, "tienda_id"),
                metadata: opcional_valor(&dto, "metadata"),
                activo: dto.get("activo").and_then(Value::as_bool),
            },
        )
        .await?;
    ok(puesto)
}

pub async fn eliminar_puesto(
    State(state): State<AppState>,
    Path((empresa_id, puesto_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let respuesta = state
        .servicios()?
        .personal
        .eliminar_puesto(&actor, &empresa_id, &puesto_id)
        .await?;
    ok(respuesta)
}

pub async fn asignar(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(ASIGNACION, &dto)?;
    let actor = actor(&headers)?;
    let asignacion = state
        .servicios()?
        .personal
        .asignar(
            &actor,
            &empresa_id,
            AsignarPersonal {
                usuario_id: texto(&dto, "usuario_id"),
                rol_empresa_id: texto(&dto, "rol_empresa_id"),
                tienda_id: dto
                    .get("tienda_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                puesto_id: dto
                    .get("puesto_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                negocio_id: dto
                    .get("negocio_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                participacion_porcentaje: dto.get("participacion_porcentaje").and_then(entero_i32),
                metadata: dto.get("metadata").cloned(),
            },
        )
        .await?;
    created(asignacion)
}

pub async fn listar_asignaciones(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let asignaciones = state
        .servicios()?
        .personal
        .listar_asignaciones(&actor, &empresa_id)
        .await?;
    ok(Value::Array(asignaciones))
}

pub async fn actualizar_asignacion(
    State(state): State<AppState>,
    Path((empresa_id, asignacion_id)): Path<(String, String)>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(ASIGNACION_ACTUALIZAR, &dto)?;
    let actor = actor(&headers)?;
    let asignacion = state
        .servicios()?
        .personal
        .actualizar_asignacion(
            &actor,
            &empresa_id,
            &asignacion_id,
            ActualizarAsignacion {
                rol_empresa_id: opcional_texto(&dto, "rol_empresa_id"),
                tienda_id: opcional_uuid_anulable(&dto, "tienda_id"),
                puesto_id: opcional_uuid_anulable(&dto, "puesto_id"),
                participacion_porcentaje: opcional_i32_anulable(&dto, "participacion_porcentaje"),
                estado: opcional_texto(&dto, "estado"),
            },
        )
        .await?;
    ok(asignacion)
}

pub async fn eliminar_asignacion(
    State(state): State<AppState>,
    Path((empresa_id, asignacion_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let respuesta = state
        .servicios()?
        .personal
        .finalizar_asignacion(&actor, &empresa_id, &asignacion_id)
        .await?;
    ok(respuesta)
}

pub async fn transferir(
    State(state): State<AppState>,
    Path((empresa_id, usuario_id)): Path<(String, String)>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(TRANSFERIR, &dto)?;
    let actor = actor(&headers)?;
    let asignacion = state
        .servicios()?
        .personal
        .transferir(
            &actor,
            &empresa_id,
            TransferirPersonal {
                usuario_id,
                origen_id: texto(&dto, "origen_id"),
                destino_id: texto(&dto, "destino_id"),
                rol_empresa_id: texto(&dto, "rol_empresa_id"),
                tienda_id: dto
                    .get("tienda_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                puesto_id: dto
                    .get("puesto_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            },
        )
        .await?;
    created(asignacion)
}

pub async fn crear_invitacion(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(INVITACION, &dto)?;
    let actor = actor(&headers)?;
    let invitacion = state
        .servicios()?
        .personal
        .crear_invitacion(
            &actor,
            &empresa_id,
            CrearInvitacion {
                correo: texto(&dto, "correo"),
                nombre: dto
                    .get("nombre")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                tipo: dto.get("tipo").and_then(Value::as_str).map(str::to_string),
                canal: dto.get("canal").and_then(Value::as_str).map(str::to_string),
                rol_empresa_id: texto(&dto, "rol_empresa_id"),
                tienda_id: dto
                    .get("tienda_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                puesto_id: dto
                    .get("puesto_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                negocio_id: dto
                    .get("negocio_id")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                participacion_porcentaje: dto.get("participacion_porcentaje").and_then(entero_i32),
                metadata: dto.get("metadata").cloned(),
            },
        )
        .await?;
    created(invitacion)
}

pub async fn listar_invitaciones(
    State(state): State<AppState>,
    Path(empresa_id): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let invitaciones = state
        .servicios()?
        .personal
        .listar_invitaciones(&actor, &empresa_id)
        .await?;
    ok(Value::Array(invitaciones))
}

pub async fn revocar_invitacion(
    State(state): State<AppState>,
    Path((empresa_id, invitacion_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let respuesta = state
        .servicios()?
        .personal
        .revocar_invitacion(&actor, &empresa_id, &invitacion_id)
        .await?;
    ok(respuesta)
}

pub async fn reenviar_invitacion(
    State(state): State<AppState>,
    Path((empresa_id, invitacion_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let invitacion = state
        .servicios()?
        .personal
        .reenviar_invitacion(&actor, &empresa_id, &invitacion_id)
        .await?;
    ok(invitacion)
}

pub async fn actualizar_invitacion(
    State(state): State<AppState>,
    Path((empresa_id, invitacion_id)): Path<(String, String)>,
    headers: HeaderMap,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(INVITACION_ACTUALIZAR, &dto)?;
    let actor = actor(&headers)?;
    let invitacion = state
        .servicios()?
        .personal
        .actualizar_invitacion(
            &actor,
            &empresa_id,
            &invitacion_id,
            ActualizarInvitacion {
                nombre: opcional_texto_anulable(&dto, "nombre"),
                tipo: opcional_texto(&dto, "tipo"),
                rol_empresa_id: opcional_texto(&dto, "rol_empresa_id"),
                tienda_id: opcional_uuid_anulable(&dto, "tienda_id"),
                puesto_id: opcional_uuid_anulable(&dto, "puesto_id"),
                participacion_porcentaje: opcional_i32_anulable(&dto, "participacion_porcentaje"),
            },
        )
        .await?;
    ok(invitacion)
}

pub async fn eliminar_invitacion(
    State(state): State<AppState>,
    Path((empresa_id, invitacion_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let respuesta = state
        .servicios()?
        .personal
        .eliminar_invitacion(&actor, &empresa_id, &invitacion_id)
        .await?;
    ok(respuesta)
}

/// GET /api/v2/incorporaciones/:token
pub async fn consultar_invitacion(
    State(state): State<AppState>,
    Path(token): Path<String>,
) -> Result<Response, ApiError> {
    let invitacion = state
        .servicios()?
        .personal
        .consultar_invitacion(&token)
        .await?;
    ok(invitacion)
}

/// POST /api/v2/incorporaciones/:token/aceptar
pub async fn aceptar_invitacion(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Cuerpo(dto): Cuerpo,
) -> Result<Response, ApiError> {
    validar(ACEPTAR, &dto)?;
    let sesion = state
        .servicios()?
        .personal
        .aceptar_invitacion(
            &token,
            AceptarInvitacion {
                nombre: texto(&dto, "nombre"),
                contrasena: texto(&dto, "contrasena"),
            },
        )
        .await?;
    created(sesion)
}

/// POST /api/v2/incorporaciones/:token/aceptar-existente
pub async fn aceptar_invitacion_existente(
    State(state): State<AppState>,
    Path(token): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let actor = actor(&headers)?;
    let sesion = state
        .servicios()?
        .personal
        .aceptar_invitacion_existente(&actor, &token)
        .await?;
    created(sesion)
}

fn texto(valor: &Value, clave: &str) -> String {
    valor
        .get(clave)
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn entero_i32(valor: &Value) -> Option<i32> {
    valor.as_i64().and_then(|numero| i32::try_from(numero).ok())
}

fn opcional_texto(dto: &Value, clave: &str) -> Option<String> {
    dto.get(clave)
        .filter(|valor| !valor.is_null())
        .and_then(Value::as_str)
        .map(|valor| valor.trim().to_string())
}

fn opcional_valor(dto: &Value, clave: &str) -> Option<Value> {
    dto.get(clave).filter(|valor| !valor.is_null()).cloned()
}

fn opcional_texto_anulable(dto: &Value, clave: &str) -> Option<Option<String>> {
    dto.get(clave).map(|valor| {
        if valor.is_null() {
            None
        } else {
            valor
                .as_str()
                .map(|texto| texto.trim().to_string())
                .filter(|texto| !texto.is_empty())
        }
    })
}

fn opcional_uuid_anulable(dto: &Value, clave: &str) -> Option<Option<String>> {
    dto.get(clave).map(|valor| {
        if valor.is_null() {
            None
        } else {
            valor.as_str().map(str::to_string)
        }
    })
}

fn opcional_i32_anulable(dto: &Value, clave: &str) -> Option<Option<i32>> {
    dto.get(clave).map(|valor| {
        if valor.is_null() {
            None
        } else {
            entero_i32(valor)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn debe_validar_los_dtos_de_personal() {
        assert!(validar(
            ROL,
            &json!({"codigo": "estilista", "nombre": "Estilista", "permisos": {"acciones": ["catalogo.leer"]}})
        )
        .is_ok());
        assert!(validar(ROL, &json!({"codigo": "estilista", "nombre": "E"})).is_err());
        assert!(validar(PUESTO, &json!({"codigo": "sillon_1", "nombre": "Sillón 1"})).is_ok());
        assert!(validar(ASIGNACION, &json!({"usuario_id": "no-uuid"})).is_err());
        assert!(validar(
            INVITACION,
            &json!({"correo": "a@b.test", "rol_empresa_id": "11111111-1111-4111-8111-111111111111", "tipo": "otro"})
        )
        .is_err());
        assert!(validar(
            ACEPTAR,
            &json!({"nombre": "Ana", "contrasena": "ClaveSegura2026!"})
        )
        .is_ok());
    }
}
