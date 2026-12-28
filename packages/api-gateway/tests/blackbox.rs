//! Suite black-box del gateway con router real y un upstream TCP programable.

use api_gateway::config::Config;
use api_gateway::http::{build_router, estado_de_prueba};
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::Router;
use futures_util::StreamExt;
use http_body_util::BodyExt;
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt;

#[derive(Debug, Clone)]
struct Capturada {
    metodo: String,
    ruta: String,
    cabeceras: HashMap<String, String>,
    cuerpo: Vec<u8>,
}

#[derive(Debug, Clone)]
enum Modo {
    Ok {
        status: u16,
        cabeceras: Vec<(String, String)>,
        cuerpo: Vec<u8>,
    },
    Redirigir301 {
        location: String,
    },
    Lento {
        espera_ms: u64,
        cuerpo: Vec<u8>,
    },
    Error500,
}

impl Modo {
    fn ok_json() -> Self {
        Self::Ok {
            status: 200,
            cabeceras: vec![("content-type".into(), "application/json".into())],
            cuerpo: b"{}".to_vec(),
        }
    }
}

struct Upstream {
    puerto: u16,
    solicitudes: Arc<Mutex<Vec<Capturada>>>,
    modo: Arc<Mutex<Modo>>,
}

impl Upstream {
    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.puerto)
    }

    fn peticiones(&self) -> Vec<Capturada> {
        self.solicitudes.lock().expect("solicitudes").clone()
    }

    fn configurar(&self, modo: Modo) {
        *self.modo.lock().expect("modo") = modo;
    }
}

async fn responder(
    socket: &mut tokio::net::TcpStream,
    status: u16,
    cabeceras: &[(String, String)],
    cuerpo: &[u8],
) {
    let razon = match status {
        200 => "OK",
        201 => "Created",
        301 => "Moved Permanently",
        400 => "Bad Request",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let mut salida = format!(
        "HTTP/1.1 {status} {razon}\r\nContent-Length: {}\r\nConnection: close\r\n",
        cuerpo.len()
    );
    for (clave, valor) in cabeceras {
        salida.push_str(&format!("{clave}: {valor}\r\n"));
    }
    salida.push_str("\r\n");
    let _ = socket.write_all(salida.as_bytes()).await;
    let _ = socket.write_all(cuerpo).await;
    let _ = socket.shutdown().await;
}

async fn iniciar_upstream() -> Upstream {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
    let puerto = listener.local_addr().expect("addr").port();
    let solicitudes = Arc::new(Mutex::new(Vec::new()));
    let modo = Arc::new(Mutex::new(Modo::ok_json()));
    let solicitudes_bucle = solicitudes.clone();
    let modo_bucle = modo.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let solicitudes = solicitudes_bucle.clone();
            let modo = modo_bucle.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut temp = [0u8; 4096];
                let mut fin_cabeceras = None;
                while buffer.len() < 64 * 1024 {
                    let leidos = match socket.read(&mut temp).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    buffer.extend_from_slice(&temp[..leidos]);
                    if let Some(pos) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
                        fin_cabeceras = Some(pos);
                        break;
                    }
                }
                let Some(pos) = fin_cabeceras else {
                    return;
                };
                let texto = String::from_utf8_lossy(&buffer[..pos]).to_string();
                let mut lineas = texto.split("\r\n");
                let primera = lineas.next().unwrap_or("");
                let mut partes = primera.split_whitespace();
                let metodo = partes.next().unwrap_or("").to_string();
                let ruta = partes.next().unwrap_or("").to_string();
                let mut cabeceras = HashMap::new();
                for linea in lineas {
                    if let Some((clave, valor)) = linea.split_once(':') {
                        cabeceras
                            .insert(clave.trim().to_ascii_lowercase(), valor.trim().to_string());
                    }
                }
                let longitud = cabeceras
                    .get("content-length")
                    .and_then(|valor| valor.parse::<usize>().ok())
                    .unwrap_or(0);
                let mut cuerpo = buffer[pos + 4..].to_vec();
                while cuerpo.len() < longitud {
                    let leidos = match socket.read(&mut temp).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    cuerpo.extend_from_slice(&temp[..leidos]);
                }
                cuerpo.truncate(longitud);
                solicitudes.lock().expect("solicitudes").push(Capturada {
                    metodo,
                    ruta,
                    cabeceras,
                    cuerpo,
                });

                let modo_actual = modo.lock().expect("modo").clone();
                match modo_actual {
                    Modo::Ok {
                        status,
                        cabeceras,
                        cuerpo,
                    } => responder(&mut socket, status, &cabeceras, &cuerpo).await,
                    Modo::Redirigir301 { location } => {
                        responder(&mut socket, 301, &[("location".into(), location)], b"").await
                    }
                    Modo::Lento { espera_ms, cuerpo } => {
                        tokio::time::sleep(Duration::from_millis(espera_ms)).await;
                        responder(
                            &mut socket,
                            200,
                            &[("content-type".into(), "application/json".into())],
                            &cuerpo,
                        )
                        .await
                    }
                    Modo::Error500 => {
                        responder(
                            &mut socket,
                            500,
                            &[("content-type".into(), "application/json".into())],
                            br#"{"codigo":"FALLO","mensaje":"error upstream"}"#,
                        )
                        .await
                    }
                }
            });
        }
    });
    Upstream {
        puerto,
        solicitudes,
        modo,
    }
}

fn config(url: &str, extras: &[(&str, &str)]) -> Config {
    let mut variables = vec![
        ("SERVICIO", "api-gateway"),
        ("INTERNAL_API_KEY", "secreta"),
        ("JWT_SECRET", "secretos-de-prueba"),
        ("IDENTITY_SERVICE_URL", url),
        ("STORAGE_SERVICE_URL", url),
        ("ITEM_SERVICE_URL", url),
        ("INVENTORY_SERVICE_URL", url),
        ("PRICING_SERVICE_URL", url),
        ("STORES_SERVICE_URL", url),
        ("LOGISTICS_SERVICE_URL", url),
        ("ORDERS_SERVICE_URL", url),
        ("COMMISSIONS_SERVICE_URL", url),
        ("FINANCE_SERVICE_URL", url),
        ("FIELD_SERVICE_URL", url),
        ("INTELLIGENCE_SERVICE_URL", url),
        ("NOTIFICATIONS_SERVICE_URL", url),
        ("ANALYTICS_SERVICE_URL", url),
        ("PROXY_UPSTREAM_TIMEOUT_MS", "1000"),
        ("PROXY_RETRIES", "0"),
        ("CIRCUIT_BREAKER_FAILURES", "2"),
        ("CIRCUIT_BREAKER_COOLDOWN_MS", "60000"),
        ("READY_CACHE_MS", "1000"),
    ];
    variables.extend_from_slice(extras);
    Config::from_pairs(variables).expect("config")
}

fn token_con(sub: &str, rol: &str, secreto: &str, kid: Option<&str>) -> String {
    let payload = serde_json::json!({
        "sub": sub,
        "email": "u@test.dev",
        "rol": rol,
        "tipo": "access",
        "nombre": "Usuario",
        "tenant_id": "11111111-1111-4111-8111-111111111111",
        "negocio_id": "22222222-2222-4222-8222-222222222222",
        "exp": chrono::Utc::now().timestamp() + 3600,
    });
    let mut cabecera = Header::new(Algorithm::HS256);
    cabecera.kid = kid.map(str::to_string);
    let clave = EncodingKey::from_secret(secreto.as_bytes()).expect("clave");
    encode(&cabecera, &payload, &clave).expect("token")
}

fn token(sub: &str, rol: &str) -> String {
    token_con(sub, rol, "secretos-de-prueba", None)
}

async fn pedir(app: &Router, peticion: Request<Body>) -> (StatusCode, HeaderMap, String) {
    let respuesta = app.clone().oneshot(peticion).await.expect("respuesta");
    let status = respuesta.status();
    let cabeceras = respuesta.headers().clone();
    let bytes = respuesta
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    (
        status,
        cabeceras,
        String::from_utf8_lossy(&bytes).to_string(),
    )
}

fn texto_cabecera(cabeceras: &HeaderMap, nombre: &str) -> Option<String> {
    cabeceras
        .get(nombre)
        .and_then(|valor| valor.to_str().ok())
        .map(str::to_string)
}

fn traceparent_w3c_valido(valor: &str) -> bool {
    let partes: Vec<&str> = valor.split('-').collect();
    if partes.len() != 4 {
        return false;
    }
    let hex = |texto: &str| !texto.is_empty() && texto.bytes().all(|byte| byte.is_ascii_hexdigit());
    partes[0] == "00"
        && partes[1].len() == 32
        && hex(partes[1])
        && !partes[1].bytes().all(|byte| byte == b'0')
        && partes[2].len() == 16
        && hex(partes[2])
        && !partes[2].bytes().all(|byte| byte == b'0')
        && partes[3].len() == 2
        && hex(partes[3])
}

#[tokio::test]
async fn debe_limpiar_cabeceras_internas_spoofeadas_y_propagar_solo_jwt() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));
    let jwt = token("user-real", "comprador");
    let peticion = Request::builder()
        .method("GET")
        .uri("/api/v2/orders")
        .header("authorization", format!("Bearer {jwt}"))
        .header("x-user-id", "atacante")
        .header("x-user-rol", "super_admin")
        .header("x-tenant", "tenant-falso")
        .header("x-negocio", "negocio-falso")
        .header("x-user-email", "evil@test.dev")
        .header("x-internal-key", "secreta")
        .header("x-request-id", "req-spoof")
        .body(Body::empty())
        .expect("request");
    let (status, cabeceras, cuerpo) = pedir(&app, peticion).await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    assert_eq!(
        texto_cabecera(&cabeceras, "x-request-id").as_deref(),
        Some("req-spoof")
    );
    let peticiones = upstream.peticiones();
    assert_eq!(peticiones.len(), 1);
    assert_eq!(peticiones[0].metodo, "GET");
    assert_eq!(peticiones[0].ruta, "/api/v2/orders");
    let enviadas = &peticiones[0].cabeceras;
    assert_eq!(
        enviadas.get("x-user-id").map(String::as_str),
        Some("user-real")
    );
    assert_eq!(
        enviadas.get("x-user-rol").map(String::as_str),
        Some("comprador")
    );
    assert_eq!(
        enviadas.get("x-tenant").map(String::as_str),
        Some("11111111-1111-4111-8111-111111111111")
    );
    assert_eq!(
        enviadas.get("x-negocio").map(String::as_str),
        Some("22222222-2222-4222-8222-222222222222")
    );
    assert_eq!(
        enviadas.get("x-user-email").map(String::as_str),
        Some("u@test.dev")
    );
    assert!(!enviadas.contains_key("x-internal-key"));
}

#[tokio::test]
async fn debe_aplicar_401_403_deny_by_default_y_rutas_publicas() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));

    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/orders")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(cuerpo.contains("NO_AUTORIZADO"), "{cuerpo}");

    let admin = token("user-admin", "platform_admin");
    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/orders")
            .header("authorization", format!("Bearer {admin}"))
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(cuerpo.contains("ACCESO_DENEGADO"), "{cuerpo}");

    let super_admin = token("user-super", "super_admin");
    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/ruta-inexistente")
            .header("authorization", format!("Bearer {super_admin}"))
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(cuerpo.contains("ACCESO_DENEGADO"), "{cuerpo}");
    assert!(upstream.peticiones().is_empty());

    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    assert_eq!(upstream.peticiones().len(), 1);
}

#[tokio::test]
async fn debe_aceptar_tokens_rotados_por_kid_y_rechazar_kid_desconocido() {
    let upstream = iniciar_upstream().await;
    let extras = [
        (
            "JWT_KEYS",
            r#"{"vieja":"secreto-viejo","nueva":"secreto-nuevo"}"#,
        ),
        ("JWT_ACTIVE_KID", "nueva"),
    ];
    let app = build_router(estado_de_prueba(config(&upstream.url(), &extras)));

    for (kid, secreto) in [("vieja", "secreto-viejo"), ("nueva", "secreto-nuevo")] {
        let jwt = token_con("user-real", "comprador", secreto, Some(kid));
        let (status, _, cuerpo) = pedir(
            &app,
            Request::get("/api/v2/orders")
                .header("authorization", format!("Bearer {jwt}"))
                .body(Body::empty())
                .expect("request"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{kid}: {cuerpo}");
    }

    let desconocido = token_con("user-real", "comprador", "secreto-nuevo", Some("otra"));
    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/orders")
            .header("authorization", format!("Bearer {desconocido}"))
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(cuerpo.contains("NO_AUTORIZADO"), "{cuerpo}");
    assert_eq!(upstream.peticiones().len(), 2);
}

#[tokio::test]
async fn debe_rechazar_cuerpos_413_por_longitud_y_por_tamano_real() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("MAX_BODY_BYTES", "32")],
    )));

    let (status, _, cuerpo) = pedir(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v2/auth/login")
            .header("content-type", "application/json")
            .header("content-length", "33")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(cuerpo.contains("HTTP_413"), "{cuerpo}");
    assert!(upstream.peticiones().is_empty());

    let (status, _, cuerpo) = pedir(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v2/auth/login")
            .header("content-type", "application/json")
            .body(Body::from(vec![b'a'; 33]))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(cuerpo.contains("HTTP_413"), "{cuerpo}");
    assert!(upstream.peticiones().is_empty());

    let (status, _, cuerpo) = pedir(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v2/auth/login")
            .header("content-type", "application/json")
            .header("content-length", "32")
            .body(Body::from(vec![b'b'; 32]))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    let peticiones = upstream.peticiones();
    assert_eq!(peticiones.len(), 1);
    assert_eq!(peticiones[0].cuerpo.len(), 32);
}

#[tokio::test]
async fn debe_cortar_en_streaming_al_superar_max_body_bytes_sin_content_length() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("MAX_BODY_BYTES", "32")],
    )));

    let consumidos = Arc::new(AtomicUsize::new(0));
    let contador = consumidos.clone();
    let stream = futures_util::stream::iter(0..1000).map(move |_| {
        contador.fetch_add(1, Ordering::SeqCst);
        Ok::<Vec<u8>, std::io::Error>(vec![b'a'; 8])
    });
    let peticion = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/login")
        .header("content-type", "application/json")
        .body(Body::from_stream(stream))
        .expect("request");
    assert!(peticion.headers().get("content-length").is_none());
    let (status, _, cuerpo) = pedir(&app, peticion).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{cuerpo}");
    assert!(cuerpo.contains("HTTP_413"), "{cuerpo}");
    assert!(upstream.peticiones().is_empty());
    let chunks_leidos = consumidos.load(Ordering::SeqCst);
    assert!(
        chunks_leidos <= 5,
        "debe cortar al superar el limite, no consumir todo el stream ({chunks_leidos} chunks)"
    );
}

#[tokio::test]
async fn debe_responder_408_si_el_cuerpo_supera_el_timeout() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("BODY_TIMEOUT_MS", "30")],
    )));
    let lento = futures_util::stream::once(async {
        tokio::time::sleep(Duration::from_millis(150)).await;
        Ok::<Vec<u8>, std::io::Error>(b"{}".to_vec())
    });
    let peticion = Request::builder()
        .method("POST")
        .uri("/api/v2/auth/login")
        .header("content-type", "application/json")
        .header("x-request-id", "req-cuerpo-lento")
        .body(Body::from_stream(lento))
        .expect("request");
    let (status, cabeceras, cuerpo) = pedir(&app, peticion).await;
    assert_eq!(status, StatusCode::REQUEST_TIMEOUT);
    assert_eq!(
        texto_cabecera(&cabeceras, "x-request-id").as_deref(),
        Some("req-cuerpo-lento")
    );
    assert!(cuerpo.contains("SOLICITUD_TIMEOUT"), "{cuerpo}");
    assert!(upstream.peticiones().is_empty());
}

#[tokio::test]
async fn debe_reenviar_301_sin_seguir_redireccion() {
    let upstream = iniciar_upstream().await;
    upstream.configurar(Modo::Redirigir301 {
        location: "https://destino.test/otra".into(),
    });
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));
    let (status, cabeceras, _) = pedir(
        &app,
        Request::get("/api/v2/tiendas/abc")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::MOVED_PERMANENTLY);
    assert_eq!(
        texto_cabecera(&cabeceras, "location").as_deref(),
        Some("https://destino.test/otra")
    );
    assert_eq!(upstream.peticiones().len(), 1);
}

#[tokio::test]
async fn debe_servir_media_con_range_streaming_y_sin_rate_limit() {
    let upstream = iniciar_upstream().await;
    upstream.configurar(Modo::Ok {
        status: 206,
        cabeceras: vec![
            ("content-type".into(), "image/png".into()),
            ("accept-ranges".into(), "bytes".into()),
        ],
        cuerpo: b"0123456789".to_vec(),
    });
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("RATE_LIMIT_GLOBAL", "1")],
    )));
    for _ in 0..3 {
        let (status, cabeceras, cuerpo) = pedir(
            &app,
            Request::get("/api/v2/storage/public/objetos/abc")
                .header("range", "bytes=0-3")
                .body(Body::empty())
                .expect("request"),
        )
        .await;
        assert_eq!(status, StatusCode::PARTIAL_CONTENT);
        assert_eq!(cuerpo, "0123456789");
        assert_eq!(
            texto_cabecera(&cabeceras, "accept-ranges").as_deref(),
            Some("bytes")
        );
    }
    let peticiones = upstream.peticiones();
    assert_eq!(peticiones.len(), 3, "la media no debe consumir rate limit");
    for peticion in peticiones {
        assert_eq!(peticion.metodo, "GET");
        assert_eq!(peticion.ruta, "/api/v2/storage/public/objetos/abc");
        assert_eq!(
            peticion.cabeceras.get("range").map(String::as_str),
            Some("bytes=0-3")
        );
        assert_eq!(
            peticion.cabeceras.get("content-type").map(String::as_str),
            Some("application/octet-stream")
        );
        assert!(peticion
            .cabeceras
            .get("accept")
            .is_some_and(|valor| valor.contains("image/*")));
    }
}

#[tokio::test]
async fn debe_propagar_errores_upstream_sin_transformar() {
    let upstream = iniciar_upstream().await;
    upstream.configurar(Modo::Error500);
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));
    let (status, cabeceras, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(cuerpo, r#"{"codigo":"FALLO","mensaje":"error upstream"}"#);
    assert!(cabeceras.contains_key("x-request-id"));
}

#[tokio::test]
async fn debe_responder_504_por_timeout_del_upstream() {
    let upstream = iniciar_upstream().await;
    upstream.configurar(Modo::Lento {
        espera_ms: 200,
        cuerpo: b"{}".to_vec(),
    });
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("PROXY_UPSTREAM_TIMEOUT_MS", "50")],
    )));
    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::GATEWAY_TIMEOUT);
    assert!(cuerpo.contains("DESTINO_TIMEOUT"), "{cuerpo}");
}

#[tokio::test]
async fn debe_abrir_circuito_con_503_y_retry_after_tras_transporte_caido() {
    let mut config = config("http://127.0.0.1:9", &[]);
    config.circuito_umbral_fallos = 1;
    config.circuito_enfriamiento_ms = 60_000;
    let app = build_router(estado_de_prueba(config));
    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_GATEWAY, "{cuerpo}");
    assert!(cuerpo.contains("DESTINO_NO_DISPONIBLE"), "{cuerpo}");

    let (status, cabeceras, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(cuerpo.contains("CIRCUITO_ABIERTO"), "{cuerpo}");
    let retry_after = texto_cabecera(&cabeceras, "retry-after")
        .expect("Retry-After")
        .parse::<u64>()
        .expect("entero");
    assert!(retry_after >= 1);
}

#[tokio::test]
async fn debe_aplicar_cors_vary_y_options_con_origen_permitido() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("CORS_ORIGINS", "https://a.test")],
    )));

    let (status, cabeceras, _) = pedir(
        &app,
        Request::builder()
            .method("OPTIONS")
            .uri("/api/v2/orders")
            .header("origin", "https://a.test")
            .header("x-request-id", "req-opt")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        texto_cabecera(&cabeceras, "access-control-allow-origin").as_deref(),
        Some("https://a.test")
    );
    assert!(texto_cabecera(&cabeceras, "vary").is_some_and(|valor| valor.contains("Origin")));
    assert_eq!(
        texto_cabecera(&cabeceras, "x-request-id").as_deref(),
        Some("req-opt")
    );
    assert!(texto_cabecera(&cabeceras, "access-control-allow-headers")
        .is_some_and(|valor| valor.contains("x-request-id")));
    assert!(texto_cabecera(&cabeceras, "access-control-expose-headers")
        .is_some_and(|valor| valor.contains("Idempotency-Replayed")));

    let (status, cabeceras, _) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .header("origin", "https://a.test")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        texto_cabecera(&cabeceras, "access-control-allow-origin").as_deref(),
        Some("https://a.test")
    );

    let (status, cabeceras, _) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .header("origin", "https://evil.test")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(texto_cabecera(&cabeceras, "access-control-allow-origin").is_none());
    assert!(texto_cabecera(&cabeceras, "vary").is_none());
}

#[tokio::test]
async fn debe_incluir_request_id_en_429_404_y_options() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("RATE_LIMIT_LOGIN", "1")],
    )));

    let (status, cabeceras, _) = pedir(
        &app,
        Request::builder()
            .method("OPTIONS")
            .uri("/api/v2/auth/login")
            .header("x-request-id", "req-options")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(
        texto_cabecera(&cabeceras, "x-request-id").as_deref(),
        Some("req-options")
    );

    for ruta in ["/docs", "/ruta-que-no-existe"] {
        let (status, cabeceras, cuerpo) = pedir(
            &app,
            Request::get(ruta).body(Body::empty()).expect("request"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(cuerpo.contains("NO_ENCONTRADO"), "{cuerpo}");
        assert!(texto_cabecera(&cabeceras, "x-request-id").is_some_and(|valor| valor.len() == 36));
    }

    let (status, _, cuerpo) = pedir(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v2/auth/login")
            .header("content-type", "application/json")
            .header("content-length", "2")
            .body(Body::from("{}"))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");

    let (status, cabeceras, cuerpo) = pedir(
        &app,
        Request::builder()
            .method("POST")
            .uri("/api/v2/auth/login")
            .header("content-type", "application/json")
            .header("content-length", "2")
            .header("x-request-id", "req-429")
            .body(Body::from("{}"))
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(cuerpo.contains("DEMASIADAS_PETICIONES"), "{cuerpo}");
    assert_eq!(
        texto_cabecera(&cabeceras, "x-request-id").as_deref(),
        Some("req-429")
    );
    assert_eq!(
        texto_cabecera(&cabeceras, "x-ratelimit-remaining").as_deref(),
        Some("0")
    );
    assert!(texto_cabecera(&cabeceras, "retry-after").is_some());
}

#[tokio::test]
async fn debe_propagar_o_generar_traceparent_y_tracestate_al_upstream() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));
    let traceparent = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let tracestate = "rojo=00f067aa0ba902b7,congo=t61rcWkgMzE";
    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .header("traceparent", traceparent)
            .header("tracestate", tracestate)
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    let peticiones = upstream.peticiones();
    assert_eq!(peticiones.len(), 1);
    assert_eq!(
        peticiones[0]
            .cabeceras
            .get("traceparent")
            .map(String::as_str),
        Some(traceparent)
    );
    assert_eq!(
        peticiones[0]
            .cabeceras
            .get("tracestate")
            .map(String::as_str),
        Some(tracestate)
    );

    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .header("traceparent", "invalido")
            .header("tracestate", "sin-igual")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    let peticiones = upstream.peticiones();
    assert_eq!(peticiones.len(), 2);
    let generado = peticiones[1]
        .cabeceras
        .get("traceparent")
        .map(String::as_str)
        .expect("traceparent generado");
    assert!(traceparent_w3c_valido(generado), "{generado}");
    assert_ne!(generado, "invalido");
    assert!(!peticiones[1].cabeceras.contains_key("tracestate"));

    let (status, _, _) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let peticiones = upstream.peticiones();
    let generado_sin_entrante = peticiones[2]
        .cabeceras
        .get("traceparent")
        .map(String::as_str)
        .expect("traceparent generado");
    assert!(traceparent_w3c_valido(generado_sin_entrante));
    assert!(!peticiones[2].cabeceras.contains_key("tracestate"));
}

#[tokio::test]
async fn debe_rechazar_segmentos_punto_o_percent_2e_sin_tocar_upstream() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));
    let empresario = token("user-empresario", "empresario");

    for (metodo, ruta) in [
        ("PATCH", "/api/v2/empresas/t/./estado"),
        ("PATCH", "/api/v2/empresas/t/%2e/estado"),
        ("PATCH", "/api/v2/empresas/t/%2E/estado"),
        ("GET", "/api/v2/orders/%2e/admin/todas"),
        ("GET", "/orders/%2e/admin/todas"),
        ("GET", "/api/v2/orders/../admin/todas"),
    ] {
        let peticion = Request::builder()
            .method(metodo)
            .uri(ruta)
            .header("authorization", format!("Bearer {empresario}"))
            .body(Body::empty())
            .expect("request");
        let (status, cabeceras, cuerpo) = pedir(&app, peticion).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{metodo} {ruta}: {cuerpo}");
        assert!(
            cuerpo.contains("RUTA_INVALIDA"),
            "{metodo} {ruta}: {cuerpo}"
        );
        assert!(texto_cabecera(&cabeceras, "x-request-id").is_some());
    }
    assert!(
        upstream.peticiones().is_empty(),
        "las rutas con . o %2e no deben llegar al upstream"
    );
}

#[tokio::test]
async fn debe_exponer_x_ratelimit_limit_y_remaining_en_respuestas_2xx() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("RATE_LIMIT_GLOBAL", "5")],
    )));

    let (status, cabeceras, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/configuracion/sitio")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    assert_eq!(
        texto_cabecera(&cabeceras, "x-ratelimit-limit").as_deref(),
        Some("5")
    );
    assert_eq!(
        texto_cabecera(&cabeceras, "x-ratelimit-remaining").as_deref(),
        Some("4")
    );

    let token = token("user-ratelimit", "comprador");
    let (status, cabeceras, cuerpo) = pedir(
        &app,
        Request::get("/api/v2/orders")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    assert_eq!(
        texto_cabecera(&cabeceras, "x-ratelimit-limit").as_deref(),
        Some("5")
    );
    assert_eq!(
        texto_cabecera(&cabeceras, "x-ratelimit-remaining").as_deref(),
        Some("3")
    );

    let peticiones = upstream.peticiones();
    assert_eq!(peticiones.len(), 2);
    for peticion in peticiones {
        assert!(!peticion.cabeceras.contains_key("x-ratelimit-limit"));
        assert!(!peticion.cabeceras.contains_key("x-ratelimit-remaining"));
    }
}

#[tokio::test]
async fn debe_servir_docs_protegido_autocontenido_y_endpoints_con_clave() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));

    let (status, _, cuerpo) = pedir(
        &app,
        Request::get("/docs").body(Body::empty()).expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{cuerpo}");

    let (status, cabeceras, html) = pedir(
        &app,
        Request::get("/docs")
            .header("x-internal-key", "secreta")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{html}");
    let csp = texto_cabecera(&cabeceras, "content-security-policy").expect("csp");
    let nonce = csp
        .split("'nonce-")
        .nth(1)
        .and_then(|resto| resto.split('\'').next())
        .expect("nonce en csp")
        .to_string();
    assert!(csp.contains("script-src 'self'"), "{csp}");
    assert!(csp.contains("style-src 'self'"), "{csp}");
    assert!(
        html.contains(&format!("nonce=\"{nonce}\"")),
        "nonce ausente"
    );
    assert!(
        html.contains("id=\"openapi-embebido\""),
        "falta spec embebida"
    );
    assert!(
        html.contains("\"paths\""),
        "la spec embebida debe ser el contrato"
    );
    assert!(html.contains(".operacion"), "falta CSS embebido");
    assert!(html.contains("openapi-embebido"), "falta JS embebido");
    assert!(
        !html.contains("<script src="),
        "no debe depender de assets externos"
    );
    assert!(
        !html.contains("<link rel=\"stylesheet\""),
        "no debe depender de CSS externo"
    );
    assert!(!html.contains("unpkg.com"), "sin CDN");

    for ruta in [
        "/docs/assets/docs.css",
        "/docs/assets/docs.js",
        "/docs-json",
        "/docs-yaml",
    ] {
        let (status, _, _) = pedir(
            &app,
            Request::get(ruta).body(Body::empty()).expect("request"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{ruta} sin clave");
        let (status, cabeceras, cuerpo) = pedir(
            &app,
            Request::get(ruta)
                .header("x-internal-key", "secreta")
                .body(Body::empty())
                .expect("request"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{ruta}: {cuerpo}");
        let content_type = texto_cabecera(&cabeceras, "content-type").unwrap_or_default();
        match ruta {
            "/docs/assets/docs.css" => {
                assert!(content_type.starts_with("text/css"), "{content_type}")
            }
            "/docs/assets/docs.js" => {
                assert!(content_type.contains("javascript"), "{content_type}")
            }
            "/docs-json" => {
                assert!(
                    content_type.starts_with("application/json"),
                    "{content_type}"
                );
                let spec: serde_json::Value = serde_json::from_str(&cuerpo).expect("openapi json");
                assert!(spec["paths"].is_object());
            }
            "/docs-yaml" => assert!(
                content_type.starts_with("application/yaml"),
                "{content_type}"
            ),
            _ => unreachable!(),
        }
    }

    let app_publico = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("DIAGNOSTICOS_PUBLICOS", "true")],
    )));
    for ruta in [
        "/docs",
        "/docs/assets/docs.css",
        "/docs/assets/docs.js",
        "/docs-json",
        "/docs-yaml",
    ] {
        let (status, _, cuerpo) = pedir(
            &app_publico,
            Request::get(ruta).body(Body::empty()).expect("request"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "dev {ruta}: {cuerpo}");
    }
}

#[tokio::test]
async fn debe_consultar_ready_en_paralelo_con_single_flight_y_cache() {
    let upstream = iniciar_upstream().await;
    upstream.configurar(Modo::Lento {
        espera_ms: 120,
        cuerpo: b"{}".to_vec(),
    });
    let app = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("READY_CACHE_MS", "5000")],
    )));
    let mut tareas = Vec::new();
    for _ in 0..5 {
        let app = app.clone();
        tareas.push(async move {
            pedir(
                &app,
                Request::get("/ready")
                    .header("x-internal-key", "secreta")
                    .body(Body::empty())
                    .expect("request"),
            )
            .await
        });
    }
    let resultados = futures_util::future::join_all(tareas).await;
    for (status, cabeceras, cuerpo) in &resultados {
        assert_eq!(*status, StatusCode::OK, "{cuerpo}");
        let json: serde_json::Value = serde_json::from_str(cuerpo).expect("json");
        assert_eq!(json["status"], "ok");
        assert_eq!(json["servicios"].as_object().expect("servicios").len(), 14);
        assert!(cabeceras.contains_key("x-request-id"));
    }
    let peticiones = upstream.peticiones();
    assert_eq!(peticiones.len(), 14, "single-flight del fan-out de /ready");
    assert!(peticiones
        .iter()
        .all(|peticion| peticion.metodo == "GET" && peticion.ruta == "/ready"));

    let (status, _, _) = pedir(
        &app,
        Request::get("/ready")
            .header("x-internal-key", "secreta")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        upstream.peticiones().len(),
        14,
        "la segunda consulta debe servirse de cache"
    );
}

#[tokio::test]
async fn debe_proteger_los_gates_de_diagnostico() {
    let upstream = iniciar_upstream().await;
    let app = build_router(estado_de_prueba(config(&upstream.url(), &[])));

    for ruta in [
        "/docs",
        "/docs/assets/docs.css",
        "/docs/assets/docs.js",
        "/docs-json",
        "/docs-yaml",
        "/metrics",
    ] {
        let (status, _, cuerpo) = pedir(
            &app,
            Request::get(ruta).body(Body::empty()).expect("request"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{ruta}");
        assert!(cuerpo.contains("NO_ENCONTRADO"), "{ruta}: {cuerpo}");
    }

    let (status, cabeceras, cuerpo) = pedir(
        &app,
        Request::get("/docs")
            .header("x-internal-key", "secreta")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{cuerpo}");
    assert!(texto_cabecera(&cabeceras, "content-security-policy")
        .is_some_and(|valor| valor.contains("script-src 'self'")));

    let (status, _, _) = pedir(
        &app,
        Request::get("/metrics")
            .header("x-internal-key", "secreta")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, _) = pedir(
        &app,
        Request::get("/ready")
            .header("x-internal-key", "secreta")
            .body(Body::empty())
            .expect("request"),
    )
    .await;
    assert!(matches!(
        status,
        StatusCode::OK | StatusCode::SERVICE_UNAVAILABLE
    ));

    for ruta in ["/health", "/version"] {
        let (status, _, _) = pedir(
            &app,
            Request::get(ruta).body(Body::empty()).expect("request"),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{ruta}");
    }

    let app_publico = build_router(estado_de_prueba(config(
        &upstream.url(),
        &[("DIAGNOSTICOS_PUBLICOS", "true"), ("READY_PUBLIC", "true")],
    )));
    let (status, _, _) = pedir(
        &app_publico,
        Request::get("/docs").body(Body::empty()).expect("request"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}
