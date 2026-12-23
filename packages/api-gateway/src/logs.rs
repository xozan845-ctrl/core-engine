//! Logs estructurados y contexto de correlación.
//!
//! Réplica de `logging/logger.ts`: cada línea es JSON con `nivel`, `ts`,
//! `servicio` y `request_id`, y el contexto viaja por tarea (equivalente a
//! `AsyncLocalStorage`).

use chrono::{SecondsFormat, Utc};
use serde_json::{Map, Value};
use std::cell::RefCell;
use std::future::Future;
use tokio::task_local;

#[derive(Debug, Clone, Default)]
pub struct ContextoCorrelacion {
    pub request_id: String,
    pub servicio: String,
    pub usuario_id: Option<String>,
    pub rol: Option<String>,
    pub tenant_id: Option<String>,
    pub destino: Option<String>,
}

task_local! {
    static CONTEXTO: RefCell<ContextoCorrelacion>;
}

/// Ejecuta un futuro dentro del contexto de correlación de la petición.
pub async fn ejecutar_con_contexto<F, T>(contexto: ContextoCorrelacion, futuro: F) -> T
where
    F: Future<Output = T>,
{
    CONTEXTO.scope(RefCell::new(contexto), futuro).await
}

pub fn contexto_actual() -> Option<ContextoCorrelacion> {
    CONTEXTO.try_with(|ctx| ctx.borrow().clone()).ok()
}

/// Registra la identidad autenticada en el contexto de la petición actual.
pub fn registrar_identidad(usuario_id: Option<&str>, rol: Option<&str>, tenant_id: Option<&str>) {
    let _ = CONTEXTO.try_with(|ctx| {
        let mut ctx = ctx.borrow_mut();
        ctx.usuario_id = usuario_id.map(str::to_string);
        ctx.rol = rol.map(str::to_string);
        ctx.tenant_id = tenant_id.map(str::to_string);
    });
}

/// Registra el destino elegido por el proxy en el contexto de la petición.
pub fn registrar_destino(destino: &str) {
    let _ = CONTEXTO.try_with(|ctx| {
        ctx.borrow_mut().destino = Some(destino.to_string());
    });
}

fn linea(nivel: &str, servicio: &str, campos: Map<String, Value>) -> String {
    let ctx = contexto_actual();
    let mut salida = Map::new();
    salida.insert("nivel".into(), Value::String(nivel.into()));
    salida.insert(
        "ts".into(),
        Value::String(Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)),
    );
    salida.insert("servicio".into(), Value::String(servicio.to_string()));
    if let Some(ctx) = &ctx {
        salida.insert("request_id".into(), Value::String(ctx.request_id.clone()));
        if let Some(valor) = &ctx.destino {
            salida.insert("destino".into(), Value::String(valor.clone()));
        }
        if let Some(valor) = &ctx.usuario_id {
            salida.insert("usuario_id".into(), Value::String(valor.clone()));
        }
        if let Some(valor) = &ctx.rol {
            salida.insert("rol".into(), Value::String(valor.clone()));
        }
        if let Some(valor) = &ctx.tenant_id {
            salida.insert("tenant_id".into(), Value::String(valor.clone()));
        }
    }
    for (clave, valor) in campos {
        salida.insert(clave, valor);
    }
    Value::Object(salida).to_string()
}

pub fn info(servicio: &str, campos: Map<String, Value>) {
    println!("{}", linea("info", servicio, campos));
}

pub fn warn(servicio: &str, campos: Map<String, Value>) {
    eprintln!("{}", linea("warn", servicio, campos));
}

pub fn error(servicio: &str, campos: Map<String, Value>) {
    eprintln!("{}", linea("error", servicio, campos));
}

/// Azúcar para construir campos sin repetir `Map::new()`.
#[macro_export]
macro_rules! campos {
    ($($clave:literal : $valor:expr),* $(,)?) => {{
        #[allow(unused_mut)]
        let mut mapa = serde_json::Map::new();
        $(mapa.insert($clave.to_string(), serde_json::json!($valor));)*
        mapa
    }};
}

/// Construye la línea JSON de acceso por petición sin incluir cabeceras ni
/// cuerpos sensibles. `ruta` es el path recibido y `etiqueta` la ruta canónica
/// acotada que también se usa en las métricas.
pub fn linea_acceso(
    servicio: &str,
    metodo: &str,
    ruta: &str,
    etiqueta: &str,
    status: u16,
    duracion_ms: u64,
) -> String {
    let es_readiness = ruta == "/ready" || etiqueta == "/ready";
    let nivel = if status >= 500 && !es_readiness {
        "error"
    } else if status >= 400 {
        "warn"
    } else {
        "info"
    };
    linea(
        nivel,
        servicio,
        campos! {
            "msg": "peticion",
            "metodo": metodo,
            "ruta": ruta,
            "etiqueta": etiqueta,
            "status": status,
            "duration_ms": duracion_ms,
        },
    )
}

/// Emite el access log JSON por la salida estándar/errores según el nivel.
pub fn acceso(
    servicio: &str,
    metodo: &str,
    ruta: &str,
    etiqueta: &str,
    status: u16,
    duracion_ms: u64,
) {
    let texto = linea_acceso(servicio, metodo, ruta, etiqueta, status, duracion_ms);
    if status >= 400 {
        eprintln!("{texto}");
    } else {
        println!("{texto}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn debe_incluir_el_request_id_del_contexto() {
        let ctx = ContextoCorrelacion {
            request_id: "req-1".into(),
            servicio: "orders-service".into(),
            ..Default::default()
        };
        let texto = ejecutar_con_contexto(ctx, async {
            linea("info", "fallback", campos! { "msg": "peticion" })
        })
        .await;
        let valor: Value = serde_json::from_str(&texto).expect("json");
        assert_eq!(valor["request_id"], "req-1");
        assert_eq!(valor["servicio"], "fallback");
        assert_eq!(valor["nivel"], "info");
        assert_eq!(valor["msg"], "peticion");
        assert!(valor["ts"].as_str().expect("ts").ends_with('Z'));
    }

    #[tokio::test]
    async fn debe_usar_el_servicio_por_defecto_sin_contexto() {
        let texto = linea("warn", "rabbitmq", campos! { "msg": "sin contexto" });
        let valor: Value = serde_json::from_str(&texto).expect("json");
        assert_eq!(valor["servicio"], "rabbitmq");
        assert!(valor.get("request_id").is_none());
    }

    #[tokio::test]
    async fn debe_emitir_access_log_json_con_contexto_y_sin_datos_sensibles() {
        let ctx = ContextoCorrelacion {
            request_id: "req-xyz".into(),
            servicio: "api-gateway".into(),
            ..Default::default()
        };
        let valor: Value = ejecutar_con_contexto(ctx, async {
            registrar_identidad(
                Some("u-1"),
                Some("empresario"),
                Some("11111111-1111-4111-8111-111111111111"),
            );
            registrar_destino("orders");
            let actual = contexto_actual().expect("contexto");
            assert_eq!(actual.destino.as_deref(), Some("orders"));
            assert_eq!(actual.usuario_id.as_deref(), Some("u-1"));
            let texto = linea_acceso(
                "api-gateway",
                "POST",
                "/api/v2/orders",
                "/api/v2/orders",
                429,
                12,
            );
            serde_json::from_str(&texto).expect("json")
        })
        .await;
        assert_eq!(valor["nivel"], "warn");
        assert_eq!(valor["servicio"], "api-gateway");
        assert_eq!(valor["request_id"], "req-xyz");
        assert_eq!(valor["metodo"], "POST");
        assert_eq!(valor["ruta"], "/api/v2/orders");
        assert_eq!(valor["etiqueta"], "/api/v2/orders");
        assert_eq!(valor["status"], 429);
        assert_eq!(valor["duration_ms"], 12);
        assert_eq!(valor["destino"], "orders");
        assert_eq!(valor["usuario_id"], "u-1");
        assert_eq!(valor["rol"], "empresario");
        assert_eq!(valor["tenant_id"], "11111111-1111-4111-8111-111111111111");
        let serializado = valor.to_string().to_lowercase();
        for prohibido in [
            "authorization",
            "x-internal-key",
            "x-api-key",
            "password",
            "bearer",
        ] {
            assert!(!serializado.contains(prohibido), "{serializado}");
        }
    }

    #[test]
    fn debe_marcar_como_error_el_access_log_de_5xx() {
        let texto = linea_acceso(
            "api-gateway",
            "GET",
            "/api/v2/orders",
            "/api/v2/orders",
            502,
            5,
        );
        let valor: Value = serde_json::from_str(&texto).expect("json");
        assert_eq!(valor["nivel"], "error");
        assert_eq!(valor["status"], 502);
    }

    #[test]
    fn debe_marcar_readiness_503_como_warn_para_no_confundir_el_smoke() {
        let texto = linea_acceso("api-gateway", "GET", "/ready", "/ready", 503, 9);
        let valor: Value = serde_json::from_str(&texto).expect("json");
        assert_eq!(valor["nivel"], "warn");
        assert_eq!(valor["status"], 503);
        assert_eq!(valor["ruta"], "/ready");
    }
}
