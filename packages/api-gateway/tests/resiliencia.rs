//! Pruebas de resiliencia del proxy con un upstream TCP real.

use api_gateway::config::Config;
use api_gateway::http::{build_router, estado_de_prueba};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt;

struct Upstream {
    puerto: u16,
    conexiones: Arc<AtomicUsize>,
    fallos_pendientes: Arc<AtomicIsize>,
    caido: Arc<AtomicBool>,
    lento: Arc<AtomicBool>,
}

impl Upstream {
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.puerto)
    }
}

/// Servidor HTTP/1.1 mínimo: lee las cabeceras y responde 200 o cierra la
/// conexión según el modo, para distinguir un fallo de transporte de un 5xx.
async fn iniciar_upstream() -> Upstream {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
    let puerto = listener.local_addr().expect("direccion").port();
    let conexiones = Arc::new(AtomicUsize::new(0));
    let fallos_pendientes = Arc::new(AtomicIsize::new(0));
    let caido = Arc::new(AtomicBool::new(false));
    let lento = Arc::new(AtomicBool::new(false));
    let estado = Upstream {
        puerto,
        conexiones: conexiones.clone(),
        fallos_pendientes: fallos_pendientes.clone(),
        caido: caido.clone(),
        lento: lento.clone(),
    };
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            conexiones.fetch_add(1, Ordering::SeqCst);
            let mut buffer = vec![0u8; 8192];
            let mut total = 0;
            let _ = tokio::time::timeout(Duration::from_millis(500), async {
                while total < buffer.len() {
                    let leidos = socket.read(&mut buffer[total..]).await.unwrap_or(0);
                    if leidos == 0 {
                        break;
                    }
                    total += leidos;
                    if buffer[..total]
                        .windows(4)
                        .any(|ventana| ventana == b"\r\n\r\n")
                    {
                        break;
                    }
                }
            })
            .await;
            if lento.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            let fallar = caido.load(Ordering::SeqCst)
                || fallos_pendientes.fetch_sub(1, Ordering::SeqCst) > 0;
            if !fallar {
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                    )
                    .await;
            }
            let _ = socket.shutdown().await;
        }
    });
    estado
}

fn config(url: &str, extras: &[(&str, &str)]) -> Config {
    let mut variables = vec![
        ("SERVICIO", "api-gateway"),
        ("IDENTITY_SERVICE_URL", url),
        ("PROXY_UPSTREAM_TIMEOUT_MS", "1000"),
        ("PROXY_RETRIES", "0"),
        ("CIRCUIT_BREAKER_FAILURES", "2"),
        ("CIRCUIT_BREAKER_COOLDOWN_MS", "100"),
    ];
    variables.extend_from_slice(extras);
    Config::from_pairs(variables).expect("config")
}

async fn pedir_con_cuerpo(
    app: &Router,
    metodo: &str,
    ruta: &str,
    cuerpo: Body,
) -> (StatusCode, String) {
    let peticion = Request::builder()
        .method(metodo)
        .uri(ruta)
        .header("content-type", "application/json")
        .body(cuerpo)
        .expect("request");
    let respuesta = app.clone().oneshot(peticion).await.expect("respuesta");
    let estado = respuesta.status();
    let bytes = respuesta
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    (estado, String::from_utf8_lossy(&bytes).to_string())
}

async fn pedir(app: &Router, metodo: &str, ruta: &str) -> (StatusCode, String) {
    pedir_con_cuerpo(app, metodo, ruta, Body::empty()).await
}

#[tokio::test]
async fn debe_abrir_el_circuito_y_recuperarse_con_una_sonda() {
    let upstream = iniciar_upstream().await;
    upstream.caido.store(true, Ordering::SeqCst);
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));

    let (estado, cuerpo) = pedir(&app, "GET", "/api/v2/configuracion/sitio").await;
    assert_eq!(estado, StatusCode::BAD_GATEWAY, "{cuerpo}");
    let (estado, _) = pedir(&app, "GET", "/api/v2/configuracion/sitio").await;
    assert_eq!(estado, StatusCode::BAD_GATEWAY);
    assert_eq!(upstream.conexiones.load(Ordering::SeqCst), 2);

    let (estado, cuerpo) = pedir(&app, "GET", "/api/v2/configuracion/sitio").await;
    assert_eq!(estado, StatusCode::SERVICE_UNAVAILABLE, "{cuerpo}");
    assert!(cuerpo.contains("CIRCUITO_ABIERTO"), "{cuerpo}");
    assert_eq!(
        upstream.conexiones.load(Ordering::SeqCst),
        2,
        "el circuito abierto no debe tocar el upstream"
    );

    upstream.caido.store(false, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let (estado, cuerpo) = pedir(&app, "GET", "/api/v2/configuracion/sitio").await;
    assert_eq!(estado, StatusCode::OK, "{cuerpo}");
    assert_eq!(upstream.conexiones.load(Ordering::SeqCst), 3);

    let (estado, _) = pedir(&app, "GET", "/api/v2/configuracion/sitio").await;
    assert_eq!(estado, StatusCode::OK);
    assert_eq!(upstream.conexiones.load(Ordering::SeqCst), 4);
}

#[tokio::test]
async fn debe_reintentar_un_get_una_vez_y_no_un_post() {
    let upstream = iniciar_upstream().await;
    upstream.fallos_pendientes.store(1, Ordering::SeqCst);
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("PROXY_RETRIES", "1")],
    )));

    let (estado, cuerpo) = pedir(&app, "GET", "/api/v2/configuracion/sitio").await;
    assert_eq!(estado, StatusCode::OK, "{cuerpo}");
    assert_eq!(upstream.conexiones.load(Ordering::SeqCst), 2);

    upstream.fallos_pendientes.store(1, Ordering::SeqCst);
    let (estado, cuerpo) = pedir_con_cuerpo(
        &app,
        "POST",
        "/api/v2/auth/login",
        Body::from(r#"{"email":"a@b.c","password":"secreta"}"#),
    )
    .await;
    assert_eq!(estado, StatusCode::BAD_GATEWAY, "{cuerpo}");
    assert_eq!(
        upstream.conexiones.load(Ordering::SeqCst),
        3,
        "un POST no debe reintentarse"
    );
}

#[tokio::test]
async fn debe_responder_504_cuando_el_upstream_supera_el_timeout() {
    let upstream = iniciar_upstream().await;
    upstream.lento.store(true, Ordering::SeqCst);
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("PROXY_UPSTREAM_TIMEOUT_MS", "50")],
    )));
    let peticion = Request::builder()
        .method("GET")
        .uri("/api/v2/configuracion/sitio")
        .header("x-request-id", "req-timeout")
        .body(Body::empty())
        .expect("request");
    let respuesta = app.oneshot(peticion).await.expect("response");
    let estado = respuesta.status();
    assert_eq!(
        respuesta
            .headers()
            .get("x-request-id")
            .and_then(|valor| valor.to_str().ok()),
        Some("req-timeout")
    );
    let bytes = respuesta
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    let cuerpo = String::from_utf8_lossy(&bytes);
    assert_eq!(estado, StatusCode::GATEWAY_TIMEOUT, "{cuerpo}");
    assert!(cuerpo.contains("DESTINO_TIMEOUT"), "{cuerpo}");
    assert!(cuerpo.contains("\"timeout_ms\":50"), "{cuerpo}");
}

#[tokio::test]
async fn debe_responder_502_con_correlation_id_cuando_el_upstream_esta_caido() {
    let upstream = iniciar_upstream().await;
    upstream.caido.store(true, Ordering::SeqCst);
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));
    let peticion = Request::builder()
        .method("GET")
        .uri("/api/v2/configuracion/sitio")
        .header("x-request-id", "req-caido")
        .body(Body::empty())
        .expect("request");
    let respuesta = app.oneshot(peticion).await.expect("response");
    let estado = respuesta.status();
    assert_eq!(
        respuesta
            .headers()
            .get("x-request-id")
            .and_then(|valor| valor.to_str().ok()),
        Some("req-caido")
    );
    let bytes = respuesta
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    let cuerpo = String::from_utf8_lossy(&bytes);
    assert_eq!(estado, StatusCode::BAD_GATEWAY, "{cuerpo}");
    assert!(cuerpo.contains("DESTINO_NO_DISPONIBLE"), "{cuerpo}");
}
