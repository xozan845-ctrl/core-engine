//! Middleware y contrato compartido de idempotencia HTTP (ADR-0033, R-DI-4).
//!
//! La política vive en `contrato.json`: los `POST` críticos de dinero, stock y
//! liquidaciones exigen `Idempotency-Key`; el resto de mutaciones públicas la
//! acepta de forma opcional. La primera solicitud con una clave ejecuta el
//! handler y persiste su respuesta 2xx; los reintentos con el mismo actor,
//! método, ruta y cuerpo reciben la respuesta original con
//! `Idempotency-Replayed: true`. Reutilizar la clave con otro payload responde
//! `422 IDEMPOTENCIA_CLAVE_REUTILIZADA` y una solicitud concurrente `409
//! IDEMPOTENCIA_EN_PROCESO`. Los errores no se cachean.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use http_body_util::BodyExt;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub const CLAVE_CABECERA: &str = "idempotency-key";
pub const CLAVE_MINIMA: usize = 8;
pub const CLAVE_MAXIMA: usize = 255;
const LIMITE_CUERPO: usize = 1024 * 1024;
const CONTRATO_JSON: &str = include_str!("../contrato.json");

#[derive(Debug, Clone, Deserialize)]
struct ContratoServicio {
    tabla: String,
    retencion_dias: i64,
    proceso_ttl_minutos: i64,
    #[serde(default)]
    requeridas: Vec<String>,
    #[serde(default)]
    delegadas: Vec<String>,
    #[serde(default)]
    excluidas: Vec<String>,
}

fn contratos() -> &'static HashMap<String, ContratoServicio> {
    static CONTRATOS: OnceLock<HashMap<String, ContratoServicio>> = OnceLock::new();
    CONTRATOS.get_or_init(|| {
        let mapa: HashMap<String, ContratoServicio> =
            serde_json::from_str(CONTRATO_JSON).expect("contrato de idempotencia valido");
        for (servicio, contrato) in &mapa {
            validar_tabla(&contrato.tabla).unwrap_or_else(|error| panic!("{servicio}: {error}"));
            assert!(
                contrato.retencion_dias >= 1,
                "{servicio}: retencion_dias debe ser >= 1"
            );
            assert!(
                contrato.proceso_ttl_minutos >= 1,
                "{servicio}: proceso_ttl_minutos debe ser >= 1"
            );
        }
        mapa
    })
}

fn contrato_de(servicio: &str) -> ContratoServicio {
    contratos()
        .get(servicio)
        .cloned()
        .unwrap_or_else(|| panic!("servicio sin contrato de idempotencia HTTP: {servicio}"))
}

fn validar_tabla(tabla: &str) -> Result<(), String> {
    let mut partes = tabla.split('.');
    let (Some(esquema), Some(nombre), None) = (partes.next(), partes.next(), partes.next()) else {
        return Err(format!("tabla de idempotencia invalida: {tabla}"));
    };
    let valido = |parte: &str| {
        !parte.is_empty()
            && parte
                .chars()
                .all(|caracter| caracter.is_ascii_lowercase() || caracter == '_')
    };
    if !valido(esquema) || !valido(nombre) {
        return Err(format!("tabla de idempotencia invalida: {tabla}"));
    }
    Ok(())
}

/// Proveedor de transacciones con contexto de servicio (super_admin) para la
/// tabla de idempotencia, que es infraestructura y no datos de tenant.
///
/// Cada servicio implementa este trait sobre su `Db` con la macro
/// [`impl_proveedor_tx!`].
pub trait ProveedorTx: Send + Sync + 'static {
    #[allow(clippy::type_complexity)]
    fn transaccion(
        &self,
    ) -> Pin<
        Box<dyn Future<Output = Result<Transaction<'static, Postgres>, sqlx::Error>> + Send + '_>,
    >;
}

/// Implementa [`ProveedorTx`] delegando en `Db::transaccion_servicio()`.
#[macro_export]
macro_rules! impl_proveedor_tx {
    ($tipo:ty) => {
        impl $crate::ProveedorTx for $tipo {
            fn transaccion(
                &self,
            ) -> ::std::pin::Pin<
                ::std::boxed::Box<
                    dyn ::std::future::Future<
                            Output = ::std::result::Result<
                                ::sqlx::Transaction<'static, ::sqlx::Postgres>,
                                ::sqlx::Error,
                            >,
                        > + ::std::marker::Send
                        + '_,
                >,
            > {
                ::std::boxed::Box::pin(self.transaccion_servicio())
            }
        }
    };
}

#[derive(Debug)]
pub enum ErrorIdempotencia {
    BaseDatos(sqlx::Error),
    SinProveedor,
    EnProceso,
    ClaveReutilizada,
    FilaPerdida,
}

impl From<sqlx::Error> for ErrorIdempotencia {
    fn from(error: sqlx::Error) -> Self {
        Self::BaseDatos(error)
    }
}

pub struct Idempotencia<T: ProveedorTx> {
    proveedor: Option<Arc<T>>,
    contrato: ContratoServicio,
    servicio: String,
}

impl<T: ProveedorTx> Clone for Idempotencia<T> {
    fn clone(&self) -> Self {
        Self {
            proveedor: self.proveedor.clone(),
            contrato: self.contrato.clone(),
            servicio: self.servicio.clone(),
        }
    }
}

enum Inicio {
    Nueva,
    Replay {
        status: StatusCode,
        content_type: String,
        cuerpo: Vec<u8>,
    },
}

impl<T: ProveedorTx> Idempotencia<T> {
    /// Middleware con persistencia SQL en la tabla declarada en el contrato.
    pub fn nueva(proveedor: Arc<T>, servicio: &str) -> Self {
        Self {
            proveedor: Some(proveedor),
            contrato: contrato_de(servicio),
            servicio: servicio.to_string(),
        }
    }

    /// Variante para routers sin base de datos (pruebas de health/docs): sigue
    /// validando la presencia y formato de la cabecera, pero no persiste.
    pub fn sin_proveedor(servicio: &str) -> Self {
        Self {
            proveedor: None,
            contrato: contrato_de(servicio),
            servicio: servicio.to_string(),
        }
    }

    pub fn servicio(&self) -> &str {
        &self.servicio
    }

    pub fn requeridas(&self) -> &[String] {
        &self.contrato.requeridas
    }

    pub fn delegadas(&self) -> &[String] {
        &self.contrato.delegadas
    }

    pub fn requiere_clave(&self, metodo: &str, ruta: &str) -> bool {
        self.contrato
            .requeridas
            .iter()
            .any(|patron| coincide_patron(patron, metodo, ruta))
    }

    fn excluida(&self, ruta: &str) -> bool {
        self.contrato.excluidas.iter().any(|excluida| {
            ruta == excluida
                || ruta
                    .strip_prefix(excluida.as_str())
                    .is_some_and(|resto| resto.starts_with('/'))
        })
    }

    pub async fn limpiar(&self) -> Result<u64, ErrorIdempotencia> {
        let Some(proveedor) = self.proveedor.as_ref() else {
            return Ok(0);
        };
        let mut tx = proveedor.transaccion().await?;
        let sql = format!(
            "DELETE FROM {}
              WHERE (estado = 'completada'
                     AND completado_en < NOW() - ($1::int * INTERVAL '1 day'))
                 OR (estado = 'en_proceso'
                     AND creado_en < NOW() - ($2::int * INTERVAL '1 minute'))",
            self.contrato.tabla
        );
        let resultado = sqlx::query(&sql)
            .bind(self.contrato.retencion_dias)
            .bind(self.contrato.proceso_ttl_minutos)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(resultado.rows_affected())
    }

    async fn iniciar(
        &self,
        actor: &str,
        clave: &str,
        metodo: &str,
        ruta: &str,
        hash: &str,
    ) -> Result<Inicio, ErrorIdempotencia> {
        let proveedor = self
            .proveedor
            .as_ref()
            .ok_or(ErrorIdempotencia::SinProveedor)?;
        let mut tx = proveedor.transaccion().await?;

        let sql_insert = format!(
            "INSERT INTO {}
               (actor_id, clave, metodo, ruta, request_hash, estado)
             VALUES ($1, $2, $3, $4, $5, 'en_proceso')
             ON CONFLICT (actor_id, clave) DO NOTHING",
            self.contrato.tabla
        );
        let insertado = sqlx::query(&sql_insert)
            .bind(actor)
            .bind(clave)
            .bind(metodo)
            .bind(ruta)
            .bind(hash)
            .execute(&mut *tx)
            .await?;
        if insertado.rows_affected() == 1 {
            tx.commit().await?;
            return Ok(Inicio::Nueva);
        }

        let sql_select = format!(
            "SELECT metodo, ruta, request_hash, estado, status, content_type, respuesta
               FROM {}
              WHERE actor_id = $1 AND clave = $2",
            self.contrato.tabla
        );
        let fila = sqlx::query(&sql_select)
            .bind(actor)
            .bind(clave)
            .fetch_optional(&mut *tx)
            .await?;
        tx.commit().await?;
        let Some(fila) = fila else {
            return Err(ErrorIdempotencia::FilaPerdida);
        };
        let estado: String = fila.try_get("estado")?;
        if estado != "completada" {
            return Err(ErrorIdempotencia::EnProceso);
        }
        let metodo_guardado: String = fila.try_get("metodo")?;
        let ruta_guardada: String = fila.try_get("ruta")?;
        let hash_guardado: String = fila.try_get("request_hash")?;
        if metodo_guardado != metodo || ruta_guardada != ruta || hash_guardado != hash {
            return Err(ErrorIdempotencia::ClaveReutilizada);
        }
        let status: i32 = fila.try_get("status")?;
        let content_type: Option<String> = fila.try_get("content_type")?;
        let respuesta: Option<Vec<u8>> = fila.try_get("respuesta")?;
        Ok(Inicio::Replay {
            status: StatusCode::from_u16(status as u16).unwrap_or(StatusCode::OK),
            content_type: content_type
                .unwrap_or_else(|| "application/json; charset=utf-8".to_string()),
            cuerpo: respuesta.unwrap_or_default(),
        })
    }

    async fn completar(
        &self,
        actor: &str,
        clave: &str,
        status: StatusCode,
        content_type: &str,
        cuerpo: &[u8],
    ) -> Result<(), ErrorIdempotencia> {
        let proveedor = self
            .proveedor
            .as_ref()
            .ok_or(ErrorIdempotencia::SinProveedor)?;
        let mut tx = proveedor.transaccion().await?;
        let sql = format!(
            "UPDATE {}
                SET estado = 'completada',
                    status = $3,
                    content_type = $4,
                    respuesta = $5,
                    completado_en = NOW()
              WHERE actor_id = $1 AND clave = $2 AND estado = 'en_proceso'",
            self.contrato.tabla
        );
        sqlx::query(&sql)
            .bind(actor)
            .bind(clave)
            .bind(status.as_u16() as i32)
            .bind(content_type)
            .bind(cuerpo)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn abortar(&self, actor: &str, clave: &str) -> Result<(), ErrorIdempotencia> {
        let proveedor = self
            .proveedor
            .as_ref()
            .ok_or(ErrorIdempotencia::SinProveedor)?;
        let mut tx = proveedor.transaccion().await?;
        let sql = format!(
            "DELETE FROM {}
              WHERE actor_id = $1 AND clave = $2 AND estado = 'en_proceso'",
            self.contrato.tabla
        );
        sqlx::query(&sql)
            .bind(actor)
            .bind(clave)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(())
    }
}

/// Middleware Axum de idempotencia HTTP. Se monta por dentro de la correlación
/// (para que la firma/autenticación se valide primero) y por fuera del envelope
/// (para persistir la respuesta pública final y reproducirla idéntica).
pub async fn middleware<T: ProveedorTx + 'static>(
    State(estado): State<Arc<Idempotencia<T>>>,
    request: Request,
    next: Next,
) -> Response {
    let metodo = request.method().clone();
    let ruta_actual = request.uri().path().to_string();
    if !aplica(&metodo, &ruta_actual) || estado.excluida(&ruta_actual) {
        return next.run(request).await;
    }

    let requerida = estado.requiere_clave(metodo.as_str(), &ruta_actual);
    let clave = match clave_de(request.headers()) {
        Some(clave) => {
            if !(CLAVE_MINIMA..=CLAVE_MAXIMA).contains(&clave.chars().count()) {
                return error_json(
                    StatusCode::BAD_REQUEST,
                    "IDEMPOTENCIA_INVALIDA",
                    format!(
                        "Idempotency-Key debe tener entre {CLAVE_MINIMA} y {CLAVE_MAXIMA} caracteres."
                    ),
                );
            }
            Some(clave)
        }
        None if requerida => {
            return error_json(
                StatusCode::BAD_REQUEST,
                "IDEMPOTENCIA_REQUERIDA",
                "El encabezado Idempotency-Key es obligatorio para esta operación.",
            )
        }
        None => None,
    };
    let Some(clave) = clave else {
        return next.run(request).await;
    };

    // Sin proveedor (routers de prueba sin PostgreSQL) solo se valida la
    // cabecera; las rutas de negocio sin DB fallarían igualmente.
    if estado.proveedor.is_none() {
        return next.run(request).await;
    }

    let actor = actor_de(request.headers());
    let ruta = request
        .uri()
        .path_and_query()
        .map(|valor| valor.as_str().to_string())
        .unwrap_or_else(|| request.uri().path().to_string());

    let (partes, cuerpo) = request.into_parts();
    let bytes = match axum::body::to_bytes(cuerpo, LIMITE_CUERPO).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return error_json(
                StatusCode::PAYLOAD_TOO_LARGE,
                "HTTP_413",
                "El cuerpo de la peticion excede el limite permitido.",
            )
        }
    };
    let request = Request::from_parts(partes, Body::from(bytes.clone()));
    let hash = hash_solicitud(metodo.as_str(), &ruta, &bytes);

    match estado
        .iniciar(&actor, &clave, metodo.as_str(), &ruta, &hash)
        .await
    {
        Ok(Inicio::Nueva) => {}
        Ok(Inicio::Replay {
            status,
            content_type,
            cuerpo,
        }) => {
            return Response::builder()
                .status(status)
                .header(header::CONTENT_TYPE, content_type)
                .header("idempotency-replayed", "true")
                .body(Body::from(cuerpo))
                .unwrap_or_else(|_| errores_internos());
        }
        Err(ErrorIdempotencia::EnProceso) => {
            return error_json(
                StatusCode::CONFLICT,
                "IDEMPOTENCIA_EN_PROCESO",
                "Ya hay una solicitud con esta Idempotency-Key en proceso.",
            )
        }
        Err(ErrorIdempotencia::ClaveReutilizada) => {
            return error_json(
                StatusCode::UNPROCESSABLE_ENTITY,
                "IDEMPOTENCIA_CLAVE_REUTILIZADA",
                "La Idempotency-Key ya se usó con otro método, ruta o cuerpo.",
            )
        }
        Err(_) => return errores_internos(),
    }

    let response = next.run(request).await;
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|valor| valor.to_str().ok())
        .unwrap_or("application/json; charset=utf-8")
        .to_string();
    let (partes, cuerpo) = response.into_parts();
    let bytes = match cuerpo.collect().await {
        Ok(bytes) => bytes.to_bytes(),
        Err(_) => {
            let _ = estado.abortar(&actor, &clave).await;
            return errores_internos();
        }
    };

    if status.is_success() {
        if let Err(error) = estado
            .completar(&actor, &clave, status, &content_type, &bytes)
            .await
        {
            // La operación ya ocurrió: no se responde error para no incitar un
            // reintento que duplicaría el efecto. La clave queda en_proceso y
            // la limpieza la retira.
            let _ = error;
        }
    } else {
        let _ = estado.abortar(&actor, &clave).await;
    }
    Response::from_parts(partes, Body::from(bytes))
}

/// Programa la limpieza horaria de respuestas vencidas y solicitudes colgadas.
pub fn programar_limpieza<T: ProveedorTx + 'static>(
    idempotencia: Arc<Idempotencia<T>>,
    intervalo: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(intervalo);
        ticker.tick().await;
        loop {
            ticker.tick().await;
            let _ = idempotencia.limpiar().await;
        }
    })
}

fn aplica(metodo: &Method, ruta: &str) -> bool {
    matches!(
        *metodo,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) && ruta.starts_with("/api/v2/")
}

fn coincide_patron(patron: &str, metodo: &str, ruta: &str) -> bool {
    let Some((metodo_patron, ruta_patron)) = patron.split_once(' ') else {
        return false;
    };
    if !metodo_patron.eq_ignore_ascii_case(metodo) {
        return false;
    }
    let esperados: Vec<&str> = ruta_patron.split('/').filter(|s| !s.is_empty()).collect();
    let actuales: Vec<&str> = ruta.split('/').filter(|s| !s.is_empty()).collect();
    if esperados.len() != actuales.len() {
        return false;
    }
    esperados
        .iter()
        .zip(actuales.iter())
        .all(|(esperado, actual)| {
            (esperado.starts_with('{') && esperado.ends_with('}') && !actual.is_empty())
                || esperado == actual
        })
}

fn clave_de(headers: &HeaderMap) -> Option<String> {
    headers
        .get(CLAVE_CABECERA)
        .and_then(|valor| valor.to_str().ok())
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .map(str::to_string)
}

fn actor_de(headers: &HeaderMap) -> String {
    headers
        .get("x-user-id")
        .and_then(|valor| valor.to_str().ok())
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .unwrap_or("anonimo")
        .to_string()
}

fn hash_solicitud(metodo: &str, ruta: &str, cuerpo: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(metodo.as_bytes());
    hasher.update(b"\n");
    hasher.update(ruta.as_bytes());
    hasher.update(b"\n");
    hasher.update(cuerpo);
    hex::encode(hasher.finalize())
}

fn error_json(status: StatusCode, codigo: &str, mensaje: impl Into<String>) -> Response {
    (
        status,
        axum::Json(json!({
            "codigo": codigo,
            "mensaje": mensaje.into(),
        })),
    )
        .into_response()
}

fn errores_internos() -> Response {
    error_json(
        StatusCode::INTERNAL_SERVER_ERROR,
        "ERROR_INTERNO",
        "Error interno del servidor.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_aplicar_solo_a_mutaciones_publicas() {
        assert!(aplica(&Method::POST, "/api/v2/orders"));
        assert!(aplica(&Method::PATCH, "/api/v2/orders/1/estado"));
        assert!(!aplica(&Method::GET, "/api/v2/orders"));
        assert!(!aplica(&Method::POST, "/internal/orders/1/transicion"));
        assert!(!aplica(&Method::POST, "/health"));
    }

    #[test]
    fn debe_cargar_todos_los_contratos_y_validar_sus_tablas() {
        let mapa = contratos();
        for servicio in [
            "orders-service",
            "finance-service",
            "commissions-service",
            "inventory-service",
            "identity-service",
        ] {
            let contrato = mapa.get(servicio).expect("contrato del servicio");
            assert!(validar_tabla(&contrato.tabla).is_ok());
            assert!(contrato.retencion_dias >= 1);
            assert!(contrato.proceso_ttl_minutos >= 1);
        }
        assert!(validar_tabla("orders.idempotencia_http").is_ok());
        assert!(validar_tabla("orders; DROP TABLE x").is_err());
        assert!(validar_tabla("solo_tabla").is_err());
    }

    #[test]
    fn debe_casar_patrones_y_exigir_solo_post_criticos() {
        assert!(coincide_patron(
            "POST /api/v2/orders/{id}/devoluciones",
            "POST",
            "/api/v2/orders/abc/devoluciones"
        ));
        assert!(!coincide_patron(
            "POST /api/v2/orders/{id}/devoluciones",
            "GET",
            "/api/v2/orders/abc/devoluciones"
        ));
        assert!(!coincide_patron(
            "POST /api/v2/orders",
            "POST",
            "/api/v2/orders/abc"
        ));
    }

    #[test]
    fn debe_generar_un_hash_estable_y_sensible_al_cuerpo() {
        let uno = hash_solicitud("POST", "/api/v2/orders", br#"{"a":1}"#);
        let dos = hash_solicitud("POST", "/api/v2/orders", br#"{"a":1}"#);
        let otro = hash_solicitud("POST", "/api/v2/orders", br#"{"a":2}"#);
        assert_eq!(uno, dos);
        assert_ne!(uno, otro);
        assert_eq!(uno.len(), 64);
    }

    #[test]
    fn debe_ignorar_una_clave_vacia() {
        let mut headers = HeaderMap::new();
        headers.insert(CLAVE_CABECERA, "   ".parse().expect("header"));
        assert!(clave_de(&headers).is_none());
    }

    #[test]
    fn debe_excluir_el_onboarding_de_identity_del_middleware() {
        let idempotencia = Idempotencia::<DummyProveedor>::sin_proveedor("identity-service");
        assert!(idempotencia.excluida("/api/v2/onboarding"));
        assert!(idempotencia.excluida("/api/v2/onboarding/abc"));
        assert!(!idempotencia.excluida("/api/v2/auth/login"));
    }

    #[tokio::test]
    async fn debe_cumplir_el_contrato_de_servicios_criticos() {
        let mut mapa: HashMap<String, Idempotencia<DummyProveedor>> = HashMap::new();
        for servicio in [
            "orders-service",
            "finance-service",
            "commissions-service",
            "inventory-service",
            "identity-service",
        ] {
            mapa.insert(servicio.to_string(), Idempotencia::sin_proveedor(servicio));
        }
        assert!(mapa["orders-service"].requiere_clave("POST", "/api/v2/orders"));
        assert!(!mapa["orders-service"].requiere_clave("POST", "/api/v2/carrito/items"));
        assert!(mapa["finance-service"].requiere_clave("POST", "/api/v2/finanzas/asientos"));
        assert!(!mapa["finance-service"].requiere_clave("POST", "/api/v2/finanzas/proyecciones"));
        assert!(
            mapa["commissions-service"].requiere_clave("POST", "/api/v2/admin/liquidaciones/corte")
        );
        assert!(mapa["inventory-service"]
            .requiere_clave("POST", "/api/v2/catalog/inventario/movimientos"));
        assert!(!mapa["inventory-service"].requiere_clave("POST", "/api/v2/admin/ubicaciones"));
        assert!(mapa["identity-service"]
            .delegadas()
            .contains(&"POST /api/v2/onboarding".to_string()));
        assert!(!mapa["identity-service"].requiere_clave("POST", "/api/v2/auth/login"));
    }

    struct DummyProveedor;

    impl ProveedorTx for DummyProveedor {
        fn transaccion(
            &self,
        ) -> Pin<
            Box<
                dyn Future<Output = Result<Transaction<'static, Postgres>, sqlx::Error>>
                    + Send
                    + '_,
            >,
        > {
            Box::pin(async { Err(sqlx::Error::Protocol("dummy".to_string())) })
        }
    }
}
