//! Pruebas HTTP de `/api/v2/auth` con PostgreSQL real.
//!
//! Cubren el contrato observable: envelope, códigos, validación y guards.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use identity_service::config::Config;
use identity_service::crypto::CifradoSecreto;
use identity_service::db::Db;
use identity_service::dominio::api_keys::ApiKeys;
use identity_service::dominio::auditoria::Auditoria;
use identity_service::dominio::auth::Auth;
use identity_service::dominio::capacidades::Capacidades;
use identity_service::dominio::configuracion_operativa::ConfiguracionOperativaService;
use identity_service::dominio::configuracion_sitio::ConfiguracionSitio;
use identity_service::dominio::empresas::Empresas;
use identity_service::dominio::extensiones::Extensiones;
use identity_service::dominio::negocios::Negocios;
use identity_service::dominio::onboarding::Onboarding;
use identity_service::dominio::packs::Packs;
use identity_service::dominio::partes::Partes;
use identity_service::dominio::password_reset::PasswordReset;
use identity_service::dominio::personal::Personal;
use identity_service::dominio::regiones::Regiones;
use identity_service::dominio::registros::Registros;
use identity_service::dominio::sesiones::Sesiones;
use identity_service::dominio::suscripciones_plataforma::SuscripcionesPlataforma;
use identity_service::dominio::totp;
use identity_service::dominio::usuarios::{CrearUsuario, Usuarios};
use identity_service::dominio::verificacion::VerificacionEmail;
use identity_service::email::{Email, EmailMessage};
use identity_service::http::build_router;
use identity_service::metrics::Metrics;
use identity_service::purga::PurgaExterna;
use identity_service::state::{AppState, Servicios};
use identity_service::storage::Storage;
use identity_service::stores::Stores;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;
use uuid::Uuid;

static DB_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static PROVISION: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

#[derive(Default)]
struct EmailFake {
    enviados: Mutex<Vec<EmailMessage>>,
}

impl Email for EmailFake {
    fn enviar(&self, mensaje: &EmailMessage) -> Result<(), String> {
        self.enviados.lock().expect("email").push(mensaje.clone());
        Ok(())
    }
}

struct Contexto {
    _guard: tokio::sync::MutexGuard<'static, ()>,
    app: Router,
    usuarios: Arc<Usuarios>,
    email: Arc<EmailFake>,
    db: Arc<Db>,
}

fn url() -> Option<String> {
    std::env::var("TEST_DATABASE_URL").ok()
}

async fn provisionar(url: &str) {
    let pool = sqlx::PgPool::connect(url).await.expect("postgres");
    sqlx::raw_sql(
        "DROP SCHEMA IF EXISTS identity, catalog, stores, orders, logistics,
             commissions, finance, scheduling, field, intelligence, storage,
             notifications, auth, inventory, pricing, item, analytics CASCADE",
    )
    .execute(&pool)
    .await
    .expect("reset de esquemas de prueba");
    let mut archivos: Vec<std::path::PathBuf> =
        std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../infra/db/init"))
            .expect("infra/db/init")
            .filter_map(|entrada| entrada.ok().map(|entrada| entrada.path()))
            .filter(|ruta| ruta.extension().is_some_and(|extension| extension == "sql"))
            .collect();
    archivos.sort();
    for archivo in archivos {
        let sql = std::fs::read_to_string(&archivo).expect("leer migracion");
        let sql = sql.trim_start_matches('\u{feff}');
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .unwrap_or_else(|error| panic!("migracion {}: {error}", archivo.display()));
    }
    // Migraciones incrementales de Supabase en el mismo orden que `apply.sh`:
    // los tests deben ver el estado final (allowlist, packs y capacidades).
    let mut incrementales: Vec<std::path::PathBuf> = std::fs::read_dir(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../infra/db/supabase/migrations"
    ))
    .expect("infra/db/supabase/migrations")
    .filter_map(|entrada| entrada.ok().map(|entrada| entrada.path()))
    .filter(|ruta| ruta.extension().is_some_and(|extension| extension == "sql"))
    .collect();
    incrementales.sort();
    for archivo in incrementales {
        let sql = std::fs::read_to_string(&archivo).expect("leer migracion incremental");
        let sql = sql.trim_start_matches('\u{feff}');
        sqlx::raw_sql(sql)
            .execute(&pool)
            .await
            .unwrap_or_else(|error| panic!("migracion incremental {}: {error}", archivo.display()));
    }
    pool.close().await;
}

async fn preparar() -> Option<Contexto> {
    let url = url()?;
    let guard = DB_LOCK.lock().await;
    let url_inicial = url.clone();
    PROVISION
        .get_or_init(|| async move { provisionar(&url_inicial).await })
        .await;
    let db = Arc::new(Db::conectar(&url).await.expect("db"));
    let config = Config::from_pairs([
        ("DATABASE_URL", url.as_str()),
        ("JWT_SECRET", "secreto-de-prueba"),
        ("EMAIL_MODE", "log"),
        ("INTERNAL_API_KEY_IDENTITY", "clave-interna-test"),
    ])
    .expect("config");
    let storage = Arc::new(Storage::nueva("http://127.0.0.1:9", None));
    let cifrado =
        Arc::new(CifradoSecreto::nueva(config.clave_mfa().expect("clave mfa")).expect("cifrado"));
    let usuarios = Arc::new(Usuarios::nueva(
        Arc::clone(&db),
        Arc::clone(&storage),
        Arc::clone(&cifrado),
    ));
    let sesiones = Arc::new(Sesiones::nueva(Arc::clone(&db)));
    let auth = Arc::new(Auth::nueva(
        Arc::clone(&usuarios),
        Arc::clone(&sesiones),
        &config,
    ));
    let email = Arc::new(EmailFake::default());
    let password_reset = Arc::new(PasswordReset::nueva(
        Arc::clone(&db),
        Arc::clone(&usuarios),
        Arc::clone(&sesiones),
        email.clone(),
        "http://app.test".to_string(),
    ));
    let verificacion = Arc::new(VerificacionEmail::nueva(
        Arc::clone(&db),
        Arc::clone(&usuarios),
        email.clone(),
        "http://app.test".to_string(),
    ));
    let api_keys = Arc::new(ApiKeys::nueva(Arc::clone(&db), &config));
    let capacidades = Arc::new(Capacidades::nueva(Arc::clone(&db)));
    let suscripciones = Arc::new(SuscripcionesPlataforma::nueva(
        Arc::clone(&db),
        "empresario_plus".to_string(),
        1,
        1,
        5,
        2,
    ));
    let negocios = Arc::new(Negocios::nuevo(Arc::clone(&db), Arc::clone(&suscripciones)));
    let onboarding = Arc::new(Onboarding::nuevo(Arc::clone(&db)));
    let auditoria = Arc::new(Auditoria::nueva(Arc::clone(&db)));
    let personal = Arc::new(Personal::nueva(
        Arc::clone(&db),
        Arc::clone(&negocios),
        Arc::clone(&auth),
        email.clone(),
        Arc::new(Stores::nueva("http://127.0.0.1:9", None, 1000)),
        "http://app.test".to_string(),
        "secreto-de-prueba".to_string(),
    ));
    let extensiones = Arc::new(Extensiones::nueva(Arc::clone(&db)));
    let partes = Arc::new(Partes::nueva(Arc::clone(&db)));
    let registros = Arc::new(Registros::nueva(Arc::clone(&db), Arc::clone(&capacidades)));
    let regiones = Arc::new(Regiones::nueva(Arc::clone(&db)));
    let metrics = Arc::new(Metrics::nueva("identity-service"));
    let estado = AppState::con_servicios(
        config,
        metrics,
        Servicios {
            db: Arc::clone(&db),
            auth,
            auditoria,
            usuarios: Arc::clone(&usuarios),
            api_keys,
            capacidades: Arc::clone(&capacidades),
            configuracion_operativa: Arc::new(ConfiguracionOperativaService::nueva(Arc::clone(
                &db,
            ))),
            configuracion: Arc::new(ConfiguracionSitio::nueva(
                Arc::clone(&db),
                Arc::clone(&storage),
                None,
            )),
            empresas: Arc::new(Empresas::nueva(
                Arc::clone(&db),
                Arc::clone(&usuarios),
                Arc::clone(&storage),
                Arc::new(PurgaExterna::vacia()),
                Arc::clone(&regiones),
                "clave-export-test".to_string(),
            )),
            extensiones,
            negocios,
            onboarding,
            personal,
            partes,
            regiones,
            registros,
            suscripciones,
            packs: Arc::new(Packs::nueva(Arc::clone(&db))),
            password_reset,
            verificacion,
        },
    );
    Some(Contexto {
        _guard: guard,
        app: build_router(estado),
        usuarios,
        email,
        db,
    })
}

fn correo() -> String {
    format!("http-{}@tienda.test", Uuid::new_v4())
}

async fn enviar(
    app: &Router,
    metodo: &str,
    ruta: &str,
    cuerpo: Value,
    headers: &[(&str, &str)],
) -> (StatusCode, Value) {
    let mut constructor = Request::builder().method(metodo).uri(ruta);
    for (clave, valor) in headers {
        constructor = constructor.header(*clave, *valor);
    }
    let request = constructor
        .header("content-type", "application/json")
        .body(Body::from(cuerpo.to_string()))
        .expect("request");
    let response = app.clone().oneshot(request).await.expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    let valor = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, valor)
}

fn autorizacion(id: &str, rol: &str) -> Vec<(&'static str, String)> {
    vec![
        ("x-user-id", id.to_string()),
        ("x-user-rol", rol.to_string()),
        ("x-user-email", "actor@test.dev".to_string()),
    ]
}

async fn activar_suscripcion_plataforma(
    app: &Router,
    actor: &[(&'static str, String)],
    empresa_id: &str,
) {
    let (status, solicitada) = enviar(
        app,
        "POST",
        "/api/v2/plataforma/suscripciones",
        json!({ "empresa_id": empresa_id }),
        &headers(actor),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let id = solicitada["data"]["id"]
        .as_str()
        .expect("suscripcion")
        .to_string();
    let admin = autorizacion(&Uuid::new_v4().to_string(), "super_admin");
    let (status, confirmada) = enviar(
        app,
        "POST",
        &format!("/api/v2/admin/plataforma/suscripciones/{id}/confirmar"),
        json!({ "referencia": "prueba" }),
        &headers(&admin),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(confirmada["data"]["estado"], "activa");
}

fn headers<'a>(pares: &'a [(&'static str, String)]) -> Vec<(&'static str, &'a str)> {
    pares
        .iter()
        .map(|(clave, valor)| (*clave, valor.as_str()))
        .collect()
}

#[tokio::test]
async fn debe_registrar_login_me_refresh_y_logout() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite");
            return;
        };
        let correo = correo();
        let (status, registro) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/registro",
            json!({
                "nombre": "Ana Pérez",
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "rol": "comprador"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(registro["data"]["usuario"]["correo"], correo);
        assert_eq!(registro["data"]["expira_en"], 900);
        assert_eq!(registro["meta"]["statusCode"], 201);
        let id = registro["data"]["usuario"]["id"]
            .as_str()
            .expect("id")
            .to_string();
        let refresh = registro["data"]["refresh_token"]
            .as_str()
            .expect("refresh")
            .to_string();

        let (status, login) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo, "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(login["data"]["usuario"]["id"], id);

        let auth = autorizacion(&id, "comprador");
        let (status, me) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/auth/me",
            Value::Null,
            &headers(&auth),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(me["data"]["user_id"], id);
        assert_eq!(me["data"]["rol"], "comprador");

        let (status, refrescada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/refresh",
            json!({ "refresh_token": refresh }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let nuevo_refresh = refrescada["data"]["refresh_token"]
            .as_str()
            .expect("refresh")
            .to_string();

        let (status, logout) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/logout",
            json!({ "refresh_token": nuevo_refresh }),
            &headers(&auth),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(logout["data"]["ok"], true);

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/refresh",
            json!({ "refresh_token": nuevo_refresh }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(error["codigo"], "NO_AUTORIZADO");
    })
    .await
}

#[tokio::test]
async fn debe_bloquear_la_cuenta_tras_cinco_intentos_fallidos() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo = correo();
        let (status, registro) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/registro",
            json!({
                "nombre": "Ana Lockout",
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "rol": "comprador"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = registro["data"]["usuario"]["id"]
            .as_str()
            .expect("id")
            .to_string();

        for intento in 0..4 {
            let (status, _) = enviar(
                &ctx.app,
                "POST",
                "/api/v2/auth/login",
                json!({ "correo": correo, "contrasena": "Incorrecta2026!" }),
                &[],
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "intento {intento}");
        }
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo, "contrasena": "Incorrecta2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::LOCKED);
        assert_eq!(error["codigo"], "CUENTA_BLOQUEADA");

        // Ni siquiera la contraseña correcta entra mientras dure el bloqueo.
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo, "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::LOCKED);
        assert_eq!(error["codigo"], "CUENTA_BLOQUEADA");

        sqlx::query(
            "UPDATE identity.usuarios
                SET bloqueado_hasta = NOW() - INTERVAL '1 minute'
              WHERE id = $1::uuid",
        )
        .bind(&id)
        .execute(ctx.db.pool())
        .await
        .expect("desbloquear");
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo, "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    })
    .await
}

#[tokio::test]
async fn debe_verificar_el_correo_por_token_de_un_solo_uso() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo = correo();
        let (status, registro) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/registro",
            json!({
                "nombre": "Ana Verifica",
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "rol": "comprador"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = registro["data"]["usuario"]["id"]
            .as_str()
            .expect("id")
            .to_string();

        let config = Config::from_pairs([
            ("JWT_SECRET", "secreto-de-prueba"),
            ("AUTH_EXIGIR_CORREO_VERIFICADO", "true"),
            ("EMAIL_MODE", "smtp"),
            ("SMTP_HOST", "smtp.test"),
            ("EMAIL_FROM", "no-reply@test.dev"),
        ])
        .expect("config estricta");
        let cifrado_estricto = Arc::new(
            CifradoSecreto::nueva(config.clave_mfa().expect("clave mfa")).expect("cifrado"),
        );
        let usuarios_estrictos = Arc::new(Usuarios::nueva(
            Arc::clone(&ctx.db),
            Arc::new(Storage::nueva("http://127.0.0.1:9", None)),
            cifrado_estricto,
        ));
        let auth_estricta = Auth::nueva(
            usuarios_estrictos,
            Arc::new(Sesiones::nueva(Arc::clone(&ctx.db))),
            &config,
        );
        let error = auth_estricta
            .login(&correo, "ClaveSegura2026!")
            .await
            .expect_err("correo sin verificar");
        assert_eq!(error.codigo, "CORREO_NO_VERIFICADO");

        let mensaje = ctx
            .email
            .enviados
            .lock()
            .expect("email")
            .first()
            .cloned()
            .expect("correo de verificacion");
        assert!(mensaje.subject.to_lowercase().contains("verifica"));
        let token = mensaje
            .text
            .split("token=")
            .nth(1)
            .and_then(|resto| resto.split_whitespace().next())
            .expect("token")
            .to_string();

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/verificar-correo",
            json!({ "token": token }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let verificado: Option<chrono::DateTime<chrono::Utc>> = sqlx::query_scalar(
            "SELECT correo_verificado_en FROM identity.usuarios WHERE id = $1::uuid",
        )
        .bind(&id)
        .fetch_one(ctx.db.pool())
        .await
        .expect("verificado");
        assert!(verificado.is_some());
        auth_estricta
            .login(&correo, "ClaveSegura2026!")
            .await
            .expect("login verificado");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/verificar-correo",
            json!({ "token": token }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::GONE);
        assert_eq!(error["codigo"], "TOKEN_USADO");

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/reenviar-verificacion",
            json!({ "correo": correo }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    })
    .await
}

#[tokio::test]
async fn debe_configurar_mfa_y_exigir_el_codigo_en_login() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo = correo();
        let (status, registro) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/registro",
            json!({
                "nombre": "Ana MFA",
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "rol": "comprador"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = registro["data"]["usuario"]["id"]
            .as_str()
            .expect("id")
            .to_string();
        let auth = autorizacion(&id, "comprador");

        let (status, inicio) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/mfa/iniciar",
            Value::Null,
            &headers(&auth),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let secreto = inicio["data"]["secreto"]
            .as_str()
            .expect("secreto")
            .to_string();
        let codigo = totp::codigo(&secreto, chrono::Utc::now().timestamp() as u64).expect("totp");

        let (status, confirmado) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/mfa/confirmar",
            json!({ "codigo": codigo }),
            &headers(&auth),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(confirmado["data"]["mfa_habilitado"], true);
        let recuperacion = confirmado["data"]["codigos_recuperacion"]
            .as_array()
            .expect("codigos")
            .first()
            .and_then(Value::as_str)
            .expect("codigo recuperacion")
            .to_string();

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo, "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(error["codigo"], "MFA_REQUERIDO");

        let codigo = totp::codigo(&secreto, chrono::Utc::now().timestamp() as u64).expect("totp");
        let (status, sesion) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "codigo_mfa": codigo
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let refresh = sesion["data"]["refresh_token"]
            .as_str()
            .expect("refresh")
            .to_string();

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "codigo_mfa": recuperacion
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "codigo_mfa": recuperacion
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(error["codigo"], "MFA_INVALIDO");

        let (status, listado) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/auth/sesiones",
            Value::Null,
            &headers(&auth),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let sesiones = listado["data"].as_array().expect("sesiones");
        assert!(!sesiones.is_empty());
        for sesion_id in sesiones
            .iter()
            .filter_map(|sesion| sesion["id"].as_str())
            .map(str::to_string)
            .collect::<Vec<_>>()
        {
            let (status, _) = enviar(
                &ctx.app,
                "DELETE",
                &format!("/api/v2/auth/sesiones/{sesion_id}"),
                Value::Null,
                &headers(&auth),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
        }
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/refresh",
            json!({ "refresh_token": refresh }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    })
    .await
}

#[tokio::test]
async fn debe_validar_el_cuerpo_y_los_guards() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite");
            return;
        };
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/registro",
            json!({ "nombre": "x" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VALIDACION");
        assert_eq!(error["detalles"][0]["campo"], "nombre");

        let id = Uuid::new_v4().to_string();
        let lider = autorizacion(&id, "comprador");
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/crear-usuario",
            json!({
                "nombre": "Otro",
                "correo": correo(),
                "contrasena": "ClaveSegura2026!",
                "rol": "platform_admin"
            }),
            &headers(&lider),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["codigo"], "ACCESO_DENEGADO");

        let admin = autorizacion(&Uuid::new_v4().to_string(), "platform_admin");
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/crear-usuario",
            json!({
                "nombre": "Nuevo",
                "correo": correo(),
                "contrasena": "ClaveSegura2026!",
                "rol": "logistica"
            }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    })
    .await
}

#[tokio::test]
async fn debe_crear_usuario_como_admin_y_cambiar_contrasena() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite");
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario usuario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor_empresa = autorizacion(&empresario.id, "empresario");
        let (status, empresa) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa usuario",
                "slug": format!("usuario-{}", &Uuid::new_v4().simple().to_string()[..8]),
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "moneda": "nio"
            }),
            &headers(&actor_empresa),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let tenant_id = empresa["data"]["id"].as_str().expect("empresa").to_string();

        let admin = autorizacion(&Uuid::new_v4().to_string(), "super_admin");
        let correo = correo();
        let (status, creado) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/crear-usuario",
            json!({
                "nombre": "Nuevo Usuario",
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "rol": "operativo",
                "tenant_id": tenant_id
            }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let id = creado["data"]["id"].as_str().expect("id").to_string();
        assert_eq!(creado["data"]["rol"], "operativo");

        let auth = autorizacion(&id, "operativo");
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/cambiar-contrasena",
            json!({ "actual": "incorrecta", "nueva": "NuevaClave2026!" }),
            &headers(&auth),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(error["codigo"], "NO_AUTORIZADO");

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/cambiar-contrasena",
            json!({ "actual": "ClaveSegura2026!", "nueva": "NuevaClave2026!" }),
            &headers(&auth),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo, "contrasena": "NuevaClave2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    })
    .await
}

#[tokio::test]
async fn debe_restablecer_con_correo_y_confirmar_el_token() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite");
            return;
        };
        let correo = correo();
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/registro",
            json!({
                "nombre": "Ana",
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "rol": "comprador"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, respuesta) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/restablecer-contrasena",
            json!({ "correo": correo }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(respuesta["data"]["ok"], true);

        let mensaje = ctx
            .email
            .enviados
            .lock()
            .expect("email")
            .last()
            .cloned()
            .expect("correo");
        let token = mensaje
            .text
            .split("token=")
            .nth(1)
            .and_then(|resto| resto.split_whitespace().next())
            .expect("token")
            .to_string();

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/restablecer-contrasena/confirmar",
            json!({ "token": token, "contrasena": "ResetClave2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/restablecer-contrasena/confirmar",
            json!({ "token": token, "contrasena": "OtraClave2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::GONE);
    })
    .await
}

#[tokio::test]
async fn debe_vincular_personal_y_actualizar_el_nombre() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite");
            return;
        };
        let correo = correo();
        let (_, registro) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/registro",
            json!({
                "nombre": "Ana",
                "correo": correo,
                "contrasena": "ClaveSegura2026!",
                "rol": "comprador"
            }),
            &[],
        )
        .await;
        let id = registro["data"]["usuario"]["id"]
            .as_str()
            .expect("id")
            .to_string();
        let auth = autorizacion(&id, "comprador");
        let personal = Uuid::new_v4().to_string();
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/vincular-personal",
            json!({ "personal_id": personal, "nombre": "Ana María" }),
            &headers(&auth),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let usuario = ctx
            .usuarios
            .encontrar_por_id(&id)
            .await
            .expect("usuario")
            .expect("existe");
        assert_eq!(usuario.personal_id.as_deref(), Some(personal.as_str()));
        assert_eq!(usuario.nombre, "Ana María");
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_me_sin_contexto() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite");
            return;
        };
        let (status, error) = enviar(&ctx.app, "GET", "/api/v2/auth/me", Value::Null, &[]).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(error["codigo"], "NO_AUTORIZADO");
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_packs_y_verticales() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let sufijo = Uuid::new_v4().simple().to_string();
        let sufijo = &sufijo[..8];
        let pack = format!("pack_p{sufijo}");
        let admin = autorizacion(&Uuid::new_v4().to_string(), "super_admin");

        let (status, listado_verticales) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/packs/verticales",
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let verticales: Vec<&str> = listado_verticales["data"]
            .as_array()
            .expect("verticales")
            .iter()
            .filter_map(|vertical| vertical["codigo"].as_str())
            .collect();
        assert_eq!(verticales, vec!["flota", "retail"]);

        // El alta dinámica de verticales está retirada (ADR-0059).
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/packs/verticales",
            json!({
                "codigo": format!("vert_{sufijo}"),
                "nombre": "Vertical de prueba",
                "modelo_operacion": "comercio"
            }),
            &headers(&admin),
        )
        .await;
        assert!(
            matches!(
                status,
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "POST /packs/verticales debe estar retirado, recibido {status}"
        );

        // Un pack para una vertical fuera de la allowlist se rechaza.
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/packs",
            json!({
                "codigo": format!("pack_f{sufijo}"),
                "version": 1,
                "vertical_codigo": "farmacia",
                "nombre": "Pack no soportado",
                "capacidades": [{ "codigo": "catalogo_items" }]
            }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VERTICAL_NO_SOPORTADA");

        // El pack builder sigue disponible para verticales soportadas.
        let (status, pack_creado) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/packs",
            json!({
                "codigo": pack,
                "version": 1,
                "vertical_codigo": "retail",
                "nombre": "Pack de prueba",
                "capacidades": [{ "codigo": "catalogo_items" }]
            }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(pack_creado["data"]["codigo"], pack);
        assert_eq!(pack_creado["data"]["vertical_codigo"], "retail");
        assert_eq!(
            pack_creado["data"]["capacidades"][0]["capacidad_codigo"],
            "catalogo_items"
        );

        // Un pack solo compone capacidades ya disponibles en su vertical.
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/packs",
            json!({
                "codigo": format!("pack_i{sufijo}"),
                "version": 1,
                "vertical_codigo": "retail",
                "nombre": "Pack inválido",
                "capacidades": [{ "codigo": "logistica_rutas" }]
            }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "CAPACIDAD_NO_DISPONIBLE");
        let no_promovida: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM identity.vertical_capacidades
              WHERE vertical_codigo = 'retail' AND capacidad_codigo = 'logistica_rutas'",
        )
        .fetch_one(ctx.db.pool())
        .await
        .expect("conteo");
        assert_eq!(no_promovida, 0);

        let (status, listado) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/packs?vertical_id=retail",
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(listado["data"]
            .as_array()
            .expect("packs")
            .iter()
            .any(|item| item["codigo"] == pack));

        let (status, error) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/packs?vertical_id=farmacia",
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VERTICAL_NO_SOPORTADA");

        let (status, obtenido) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/packs/{pack}/1"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(obtenido["data"]["vertical_codigo"], "retail");

        let (status, regiones) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/packs/{pack}/1/regiones"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(regiones["data"]
            .as_array()
            .expect("regiones")
            .iter()
            .any(|region| region["codigo"] == "NI" && region["predeterminada"] == true));

        let (status, actualizado) = enviar(
            &ctx.app,
            "PUT",
            &format!("/api/v2/packs/{pack}/1/regiones"),
            json!({ "regiones": [{ "codigo": "NI", "predeterminada": true }] }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizado["data"]["regiones"][0]["codigo"], "NI");

        let comprador = autorizacion(&Uuid::new_v4().to_string(), "comprador");
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/packs",
            Value::Null,
            &headers(&comprador),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    })
    .await
}

#[tokio::test]
async fn debe_listar_y_actualizar_capacidades_por_empresa() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let admin_usuario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Admin de prueba".into(),
                correo: format!("admin-{}@tienda.test", Uuid::new_v4()),
                contrasena: "ClaveSegura2026!".into(),
                rol: "super_admin".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("platform_admin");
        let admin_id = admin_usuario.id;
        let empresa = Uuid::new_v4().to_string();
        let admin = autorizacion(&admin_id, "super_admin");
        let mut tx = ctx.db.transaccion().await.expect("tx");
        sqlx::query(
            "INSERT INTO identity.empresas
               (id, nombre, slug, vertical_id, pack_codigo, pack_version, creado_por)
             VALUES ($1::uuid, 'Empresa de prueba', $2, 'retail', 'pack_retail', 1, $3::uuid)",
        )
        .bind(&empresa)
        .bind(format!("empresa-{}", &empresa[..8]))
        .bind(&admin_id)
        .execute(&mut *tx)
        .await
        .expect("empresa");
        sqlx::query(
            "INSERT INTO identity.empresa_capacidades
               (empresa_id, capacidad_codigo, activo, config, actualizado_en)
             VALUES ($1::uuid, 'catalogo_items', true, '{}'::jsonb, NOW())",
        )
        .bind(&empresa)
        .execute(&mut *tx)
        .await
        .expect("capacidad");
        tx.commit().await.expect("commit");

        let (status, capacidades) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa}/capacidades"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(capacidades["data"]
            .as_array()
            .expect("capacidades")
            .iter()
            .any(|item| item["capacidad_codigo"] == "catalogo_items"));

        let (status, actualizada) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa}/capacidades/catalogo_items"),
            json!({ "activo": false }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizada["data"]["activo"], false);

        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa}/capacidades/no_existe"),
            json!({ "activo": true }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let comprador = autorizacion(&Uuid::new_v4().to_string(), "comprador");
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa}/capacidades"),
            Value::Null,
            &headers(&comprador),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    })
    .await
}

#[tokio::test]
async fn debe_exponer_el_manifiesto_de_capacidades_y_features() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let admin_usuario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Admin manifiesto".into(),
                correo: format!("admin-{}@tienda.test", Uuid::new_v4()),
                contrasena: "ClaveSegura2026!".into(),
                rol: "super_admin".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("platform_admin");
        let admin_id = admin_usuario.id;
        let empresa = Uuid::new_v4().to_string();
        let admin = autorizacion(&admin_id, "super_admin");
        let mut tx = ctx.db.transaccion().await.expect("tx");
        sqlx::query(
            "INSERT INTO identity.empresas
               (id, nombre, slug, vertical_id, pack_codigo, pack_version, creado_por)
             VALUES ($1::uuid, 'Empresa manifiesto', $2, 'retail', 'pack_retail', 1, $3::uuid)",
        )
        .bind(&empresa)
        .bind(format!("manifiesto-{}", &empresa[..8]))
        .bind(&admin_id)
        .execute(&mut *tx)
        .await
        .expect("empresa");
        for capacidad in ["catalogo_items", "inventario_stock"] {
            sqlx::query(
                "INSERT INTO identity.empresa_capacidades
                   (empresa_id, capacidad_codigo, activo, config, actualizado_en)
                 VALUES ($1::uuid, $2, true, '{}'::jsonb, NOW())",
            )
            .bind(&empresa)
            .bind(capacidad)
            .execute(&mut *tx)
            .await
            .expect("capacidad");
        }
        tx.commit().await.expect("commit");

        let (status, manifiesto) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa}/features"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let data = &manifiesto["data"];
        assert_eq!(data["empresa_id"], empresa);
        assert_eq!(data["vertical_id"], "retail");
        assert_eq!(data["pack"]["codigo"], "pack_retail");
        assert_eq!(data["pack"]["version"], 1);
        assert_eq!(data["modelos"][0]["codigo"], "comercio");
        let features = data["features"].as_array().expect("features");
        assert!(features.iter().any(|feature| feature == "catalogo.items"));
        assert!(features.iter().any(|feature| feature == "inventario.stock"));
        assert!(!features.iter().any(|feature| feature == "agenda.citas"));
        // La región se resuelve aunque la empresa sea legacy (sin columna): usa la
        // predeterminada del pack. Sin `facturacion`, no se exponen features fiscales.
        assert_eq!(data["region_tributaria"]["codigo"], "NI");
        assert_eq!(data["region_tributaria"]["moneda_iso"], "NIO");
        assert!(!features.iter().any(|feature| feature
            .as_str()
            .is_some_and(|valor| valor.starts_with("fiscal."))));

        let comprador = autorizacion(&Uuid::new_v4().to_string(), "comprador");
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa}/features"),
            Value::Null,
            &headers(&comprador),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    })
    .await
}

#[tokio::test]
async fn debe_separar_las_features_de_los_packs_retail_especializados() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let admin_usuario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Admin packs retail".into(),
                correo: format!("admin-{}@tienda.test", Uuid::new_v4()),
                contrasena: "ClaveSegura2026!".into(),
                rol: "super_admin".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("platform_admin");
        let admin_id = admin_usuario.id;
        let admin = autorizacion(&admin_id, "super_admin");
        let ecommerce = Uuid::new_v4().to_string();
        let restaurante = Uuid::new_v4().to_string();

        let mut tx = ctx.db.transaccion().await.expect("tx");
        for (id, pack, nombre) in [
            (
                &ecommerce,
                "pack_retail_ecommerce",
                "Empresa Retail Ecommerce",
            ),
            (
                &restaurante,
                "pack_retail_restaurante",
                "Empresa Retail Restaurante",
            ),
        ] {
            sqlx::query(
                "INSERT INTO identity.empresas
                   (id, nombre, slug, vertical_id, pack_codigo, pack_version, creado_por)
                 VALUES ($1::uuid, $2, $3, 'retail', $4, 1, $5::uuid)",
            )
            .bind(id)
            .bind(nombre)
            .bind(format!("pack-{}", &id[..8]))
            .bind(pack)
            .bind(&admin_id)
            .execute(&mut *tx)
            .await
            .expect("empresa");
            sqlx::query(
                "INSERT INTO identity.empresa_capacidades
                   (empresa_id, capacidad_codigo, config, activo)
                 SELECT $1::uuid, capacidad_codigo, config, activo
                   FROM identity.pack_capacidades
                  WHERE pack_codigo = $2 AND pack_version = 1",
            )
            .bind(id)
            .bind(pack)
            .execute(&mut *tx)
            .await
            .expect("capacidades del pack");
        }
        tx.commit().await.expect("commit");

        let (status, manifiesto_ecommerce) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{ecommerce}/features"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let data = &manifiesto_ecommerce["data"];
        assert_eq!(data["pack"]["codigo"], "pack_retail_ecommerce");
        let features = data["features"].as_array().expect("features ecommerce");
        let tiene = |codigo: &str| features.iter().any(|feature| feature == codigo);
        assert!(tiene("catalogo.items"));
        assert!(tiene("fulfillment.digital"));
        assert!(tiene("tienda.resenas"));
        assert!(!tiene("ordenes.mesas"));
        assert!(!tiene("ordenes.comandas"));
        assert!(!tiene("ordenes.contratos"));
        assert!(!tiene("ordenes.suscripciones"));
        assert!(!tiene("registros.genericos"));
        assert!(!tiene("inteligencia.demanda"));
        assert!(!tiene("finanzas.credito"));
        assert!(!tiene("fidelizacion.programas"));

        let clave = [("x-internal-key", "clave-interna-test")];
        for (empresa, pack) in [
            (&ecommerce, "pack_retail_ecommerce"),
            (&restaurante, "pack_retail_restaurante"),
        ] {
            let (status, configuracion) = enviar(
                &ctx.app,
                "GET",
                &format!("/internal/empresas/{empresa}/configuracion"),
                Value::Null,
                &clave,
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{pack}");
            assert_eq!(configuracion["pack"]["codigo"], pack);
            let items = configuracion["items"].as_array().expect("items");
            assert!(items.contains(&json!("producto")), "{pack}: producto");
            assert!(items.contains(&json!("servicio")), "{pack}: servicio");
            assert_eq!(configuracion["modelos"][0], "comercio", "{pack}");
        }

        let (status, manifiesto_restaurante) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{restaurante}/features"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let data = &manifiesto_restaurante["data"];
        assert_eq!(data["pack"]["codigo"], "pack_retail_restaurante");
        let features = data["features"].as_array().expect("features restaurante");
        let tiene = |codigo: &str| features.iter().any(|feature| feature == codigo);
        assert!(tiene("catalogo.items"));
        assert!(tiene("ordenes.mesas"));
        assert!(tiene("ordenes.comandas"));
        assert!(!tiene("fulfillment.digital"));
        assert!(!tiene("ordenes.contratos"));
        assert!(!tiene("ordenes.suscripciones"));
        assert!(!tiene("registros.genericos"));
        assert!(!tiene("inteligencia.demanda"));
        assert!(!tiene("finanzas.credito"));
        assert!(!tiene("fidelizacion.programas"));
    })
    .await
}

#[tokio::test]
async fn debe_exigir_entitlement_y_preservar_addons_al_cambiar_pack() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let owner = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Owner addons".into(),
                correo: format!("owner-{}@tienda.test", Uuid::new_v4()),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("owner");
        let actor = autorizacion(&owner.id, "empresario");
        let slug = format!("addons-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa addons",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail_ecommerce"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let negocio_id: String = sqlx::query_scalar(
            "SELECT id::text FROM identity.negocios
              WHERE empresa_id = $1::uuid AND es_predeterminado",
        )
        .bind(&empresa_id)
        .fetch_one(ctx.db.pool())
        .await
        .expect("negocio principal");
        let mut actor_tenant = actor.clone();
        actor_tenant.push(("x-tenant", empresa_id.clone()));
        let headers_owner = headers(&actor_tenant);

        // Sin add-on, el empresario no puede activar una capacidad opcional.
        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!(
                "/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/capacidades/fidelizacion"
            ),
            json!({ "activo": true }),
            &headers_owner,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "CAPACIDAD_NO_DISPONIBLE");

        // La API interna exige clave y es la vía de billing/admin para otorgar.
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/internal/negocios/addons",
            json!({
                "empresa_id": empresa_id,
                "negocio_id": negocio_id,
                "capacidad_codigo": "fidelizacion"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, addon) = enviar(
            &ctx.app,
            "POST",
            "/internal/negocios/addons",
            json!({
                "empresa_id": empresa_id,
                "negocio_id": negocio_id,
                "capacidad_codigo": "fidelizacion",
                "origen": "manual",
                "referencia": "contrato-test"
            }),
            &headers(&[("x-internal-key", "clave-interna-test".to_string())]),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(addon["capacidad_codigo"], "fidelizacion");
        assert_eq!(addon["activo"], true);

        // Con entitlement, el empresario sí puede activar la capacidad.
        let (status, actualizada) = enviar(
            &ctx.app,
            "PATCH",
            &format!(
                "/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/capacidades/fidelizacion"
            ),
            json!({ "activo": true }),
            &headers_owner,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizada["data"]["activo"], true);

        let (status, manifiesto) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/features"),
            Value::Null,
            &headers_owner,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let features = manifiesto["data"]["features"].as_array().expect("features");
        assert!(features
            .iter()
            .any(|feature| feature == "fidelizacion.programas"));

        // Un cambio de pack no debe borrar el add-on comprado. El pack v2 no
        // declara capacidades, así que solo sobrevive lo que es entitlement.
        sqlx::query(
            "INSERT INTO identity.packs (codigo, version, vertical_codigo, nombre)
             VALUES ('pack_retail_ecommerce', 2, 'retail', 'Retail Ecommerce v2')
             ON CONFLICT DO NOTHING",
        )
        .execute(ctx.db.pool())
        .await
        .expect("pack v2");
        sqlx::query(
            "INSERT INTO identity.pack_regiones
               (pack_codigo, pack_version, region_codigo, predeterminada, activo)
             VALUES ('pack_retail_ecommerce', 2, 'NI', true, true)
             ON CONFLICT DO NOTHING",
        )
        .execute(ctx.db.pool())
        .await
        .expect("region pack v2");
        let admin = autorizacion(&Uuid::new_v4().to_string(), "platform_admin");
        let (status, cambiada) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/pack"),
            json!({ "pack_codigo": "pack_retail_ecommerce", "pack_version": 2 }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cambiada["data"]["pack_version"], 2);
        let version_negocio: i32 =
            sqlx::query_scalar("SELECT pack_version FROM identity.negocios WHERE id = $1::uuid")
                .bind(&negocio_id)
                .fetch_one(ctx.db.pool())
                .await
                .expect("version negocio");
        assert_eq!(version_negocio, 2);
        let catalogo_removido: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM identity.negocio_capacidades
              WHERE negocio_id = $1::uuid AND capacidad_codigo = 'catalogo_items'",
        )
        .bind(&negocio_id)
        .fetch_one(ctx.db.pool())
        .await
        .expect("catalogo");
        assert_eq!(catalogo_removido, 0);

        let (status, manifiesto) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/features"),
            Value::Null,
            &headers_owner,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let features = manifiesto["data"]["features"].as_array().expect("features");
        assert!(features
            .iter()
            .any(|feature| feature == "fidelizacion.programas"));
    })
    .await
}

#[tokio::test]
async fn debe_migrar_el_tenant_legacy_al_pack_retail_ecommerce() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let admin = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Admin migracion legacy".into(),
                correo: format!("admin-{}@tienda.test", Uuid::new_v4()),
                contrasena: "ClaveSegura2026!".into(),
                rol: "super_admin".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("platform_admin");
        let empresa = Uuid::new_v4().to_string();
        let negocio = Uuid::new_v4().to_string();
        let mut tx = ctx.db.transaccion().await.expect("tx");
        sqlx::query(
            "INSERT INTO identity.empresas
               (id, nombre, slug, vertical_id, pack_codigo, pack_version, creado_por)
             VALUES ($1::uuid, 'Empresa legacy', $2, 'retail', 'pack_retail', 1, $3::uuid)",
        )
        .bind(&empresa)
        .bind(format!("legacy-{}", &empresa[..8]))
        .bind(&admin.id)
        .execute(&mut *tx)
        .await
        .expect("empresa legacy");
        sqlx::query(
            "INSERT INTO identity.negocios
               (id, empresa_id, codigo, nombre, vertical_id, pack_codigo, pack_version,
                es_predeterminado, creado_por)
             VALUES ($1::uuid, $2::uuid, 'principal', 'Negocio legacy', 'retail',
                     'pack_retail', 1, true, $3::uuid)",
        )
        .bind(&negocio)
        .bind(&empresa)
        .bind(&admin.id)
        .execute(&mut *tx)
        .await
        .expect("negocio legacy");
        sqlx::query(
            "INSERT INTO identity.empresa_capacidades
               (empresa_id, capacidad_codigo, config, activo)
             SELECT $1::uuid, capacidad_codigo, config, activo
               FROM identity.pack_capacidades
              WHERE pack_codigo = 'pack_retail' AND pack_version = 1",
        )
        .bind(&empresa)
        .execute(&mut *tx)
        .await
        .expect("capacidades empresa");
        sqlx::query(
            "INSERT INTO identity.negocio_capacidades
               (negocio_id, capacidad_codigo, config, activo)
             SELECT $1::uuid, capacidad_codigo, config, activo
               FROM identity.pack_capacidades
              WHERE pack_codigo = 'pack_retail' AND pack_version = 1",
        )
        .bind(&negocio)
        .execute(&mut *tx)
        .await
        .expect("capacidades negocio");
        sqlx::query(
            "INSERT INTO identity.negocio_addons
               (negocio_id, capacidad_codigo, activo, origen, referencia)
             VALUES ($1::uuid, 'fidelizacion', true, 'manual', 'test-migracion')",
        )
        .bind(&negocio)
        .execute(&mut *tx)
        .await
        .expect("addon legacy");
        tx.commit().await.expect("commit");

        let sql = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../infra/db/init/99z_retail_packs_legacy.sql"
        ))
        .expect("migracion legacy");
        sqlx::raw_sql(&sql)
            .execute(ctx.db.pool())
            .await
            .expect("ejecutar migracion legacy");

        let pack_empresa: String =
            sqlx::query_scalar("SELECT pack_codigo FROM identity.empresas WHERE id = $1::uuid")
                .bind(&empresa)
                .fetch_one(ctx.db.pool())
                .await
                .expect("pack empresa");
        let pack_negocio: String =
            sqlx::query_scalar("SELECT pack_codigo FROM identity.negocios WHERE id = $1::uuid")
                .bind(&negocio)
                .fetch_one(ctx.db.pool())
                .await
                .expect("pack negocio");
        assert_eq!(pack_empresa, "pack_retail_ecommerce");
        assert_eq!(pack_negocio, "pack_retail_ecommerce");

        let mesas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM identity.negocio_capacidades
              WHERE negocio_id = $1::uuid AND capacidad_codigo = 'mesas'
                AND activo = true",
        )
        .bind(&negocio)
        .fetch_one(ctx.db.pool())
        .await
        .expect("mesas");
        let digital: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM identity.negocio_capacidades
              WHERE negocio_id = $1::uuid AND capacidad_codigo = 'fulfillment_digital'",
        )
        .bind(&negocio)
        .fetch_one(ctx.db.pool())
        .await
        .expect("digital");
        let addon: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM identity.negocio_addons
              WHERE negocio_id = $1::uuid AND capacidad_codigo = 'fidelizacion' AND activo",
        )
        .bind(&negocio)
        .fetch_one(ctx.db.pool())
        .await
        .expect("addon");
        assert_eq!(mesas, 0);
        assert_eq!(digital, 1);
        assert_eq!(addon, 1);
        let deprecated: bool = sqlx::query_scalar(
            "SELECT COALESCE((config ->> 'deprecated')::boolean, false)
               FROM identity.packs WHERE codigo = 'pack_retail' AND version = 1",
        )
        .fetch_one(ctx.db.pool())
        .await
        .expect("legacy marcado");
        assert!(deprecated);
    })
    .await
}

#[tokio::test]
async fn debe_exponer_el_manifiesto_de_capacidades_y_features_por_negocio() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let admin_usuario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Admin manifiesto negocio".into(),
                correo: format!("admin-{}@tienda.test", Uuid::new_v4()),
                contrasena: "ClaveSegura2026!".into(),
                rol: "super_admin".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("platform_admin");
        let admin_id = admin_usuario.id;
        let empresa = Uuid::new_v4().to_string();
        let negocio = Uuid::new_v4().to_string();
        let heredado = Uuid::new_v4().to_string();
        let admin = autorizacion(&admin_id, "super_admin");
        let mut tx = ctx.db.transaccion().await.expect("tx");
        sqlx::query(
            "INSERT INTO identity.empresas
               (id, nombre, slug, vertical_id, pack_codigo, pack_version, creado_por)
             VALUES ($1::uuid, 'Empresa por negocio', $2, 'retail', 'pack_retail', 1, $3::uuid)",
        )
        .bind(&empresa)
        .bind(format!("negocio-{}", &empresa[..8]))
        .bind(&admin_id)
        .execute(&mut *tx)
        .await
        .expect("empresa");
        for capacidad in ["catalogo_items", "inventario_stock"] {
            sqlx::query(
                "INSERT INTO identity.empresa_capacidades
                   (empresa_id, capacidad_codigo, activo, config, actualizado_en)
                 VALUES ($1::uuid, $2, true, '{}'::jsonb, NOW())",
            )
            .bind(&empresa)
            .bind(capacidad)
            .execute(&mut *tx)
            .await
            .expect("capacidad de empresa");
        }
        for (id, codigo) in [(&negocio, "principal"), (&heredado, "heredado")] {
            sqlx::query(
                "INSERT INTO identity.negocios
                   (id, empresa_id, codigo, nombre, vertical_id, pack_codigo,
                    pack_version, creado_por)
                 VALUES ($1::uuid, $2::uuid, $3, $4, 'retail', 'pack_retail', 1, $5::uuid)",
            )
            .bind(id)
            .bind(&empresa)
            .bind(codigo)
            .bind(format!("Negocio {codigo}"))
            .bind(&admin_id)
            .execute(&mut *tx)
            .await
            .expect("negocio");
        }
        sqlx::query(
            "INSERT INTO identity.negocio_capacidades
               (negocio_id, capacidad_codigo, activo, config, actualizado_en)
             VALUES ($1::uuid, 'inventario_lotes', true, '{}'::jsonb, NOW())",
        )
        .bind(&negocio)
        .execute(&mut *tx)
        .await
        .expect("capacidad de negocio");
        tx.commit().await.expect("commit");

        let (status, manifiesto) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa}/negocios/{negocio}/features"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let data = &manifiesto["data"];
        assert_eq!(data["empresa_id"], empresa);
        assert_eq!(data["negocio_id"], negocio);
        assert_eq!(data["pack"]["codigo"], "pack_retail");
        let features = data["features"].as_array().expect("features");
        assert!(features.iter().any(|feature| feature == "inventario.lotes"));
        assert!(!features.iter().any(|feature| feature == "inventario.stock"));

        let (status, heredado_manifiesto) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa}/negocios/{heredado}/features"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let features = heredado_manifiesto["data"]["features"]
            .as_array()
            .expect("features heredadas");
        assert!(features.iter().any(|feature| feature == "inventario.stock"));
    })
    .await
}

#[tokio::test]
async fn debe_listar_usuarios_y_limitar_el_avatar() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo_a = correo();
        let correo_b = correo();
        let (_, a) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/registro",
            json!({
                "nombre": "Ana",
                "correo": correo_a,
                "contrasena": "ClaveSegura2026!",
                "rol": "comprador"
            }),
            &[],
        )
        .await;
        let (_, b) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/registro",
            json!({
                "nombre": "Beto",
                "correo": correo_b,
                "contrasena": "ClaveSegura2026!",
                "rol": "comprador"
            }),
            &[],
        )
        .await;
        let id_a = a["data"]["usuario"]["id"].as_str().expect("a").to_string();
        let id_b = b["data"]["usuario"]["id"].as_str().expect("b").to_string();
        let admin = autorizacion(&Uuid::new_v4().to_string(), "platform_admin");

        let (status, listado) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/usuarios",
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(listado["data"]
            .as_array()
            .expect("usuarios")
            .iter()
            .any(|item| item["id"] == id_a));

        let auth_a = autorizacion(&id_a, "comprador");
        let (status, propio) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/usuarios/{id_a}"),
            Value::Null,
            &headers(&auth_a),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(propio["data"]["id"], id_a);

        let auth_b = autorizacion(&id_b, "comprador");
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/usuarios/{id_a}"),
            Value::Null,
            &headers(&auth_b),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/usuarios",
            Value::Null,
            &headers(&auth_a),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/usuarios/{id_a}/avatar"),
            json!({ "avatar_objeto_id": null }),
            &headers(&auth_b),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/usuarios/{id_a}/avatar"),
            json!({ "avatar_objeto_id": "no-uuid" }),
            &headers(&auth_a),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VALIDACION");

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/usuarios/{id_a}/avatar"),
            json!({ "avatar_objeto_id": Uuid::new_v4().to_string() }),
            &headers(&auth_a),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "TENANT_REQUERIDO");

        sqlx::query("UPDATE identity.usuarios SET tenant_id = $1::uuid WHERE id = $2::uuid")
            .bind(Uuid::new_v4().to_string())
            .bind(&id_a)
            .execute(ctx.db.pool())
            .await
            .expect("tenant");

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/usuarios/{id_a}/avatar"),
            json!({ "avatar_objeto_id": Uuid::new_v4().to_string() }),
            &headers(&auth_a),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "AVATAR_NO_VERIFICABLE");
    })
    .await
}

#[tokio::test]
async fn debe_crear_listar_y_canjear_api_keys() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresa = Uuid::new_v4().to_string();
        let correo = correo();
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo,
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: Some(empresa.clone()),
                personal_id: None,
            })
            .await
            .expect("empresario");
        sqlx::query(
            "INSERT INTO identity.empresas
               (id, nombre, slug, vertical_id, pack_codigo, pack_version, creado_por)
             VALUES ($1::uuid, 'Empresa API', $2, 'retail', 'pack_retail', 1, $3::uuid)",
        )
        .bind(&empresa)
        .bind(format!("empresa-api-{}", &empresa[..8]))
        .bind(&empresario.id)
        .execute(ctx.db.pool())
        .await
        .expect("empresa");

        let mut headers_actor = autorizacion(&empresario.id, "empresario");
        headers_actor.push(("x-tenant", empresa.clone()));
        let actor_headers = headers(&headers_actor);
        let mut headers_negocio = headers_actor.clone();
        headers_negocio.push(("x-negocio", Uuid::new_v4().to_string()));
        let auditoria_headers = headers(&headers_negocio);

        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/api-keys",
            json!({
                "nombre": "Integración de prueba",
                "rol": "operativo",
                "scopes": ["pedidos:leer", "catalogo:leer", "pedidos:leer"]
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let key = creada["data"]["key"].as_str().expect("key").to_string();
        let id = creada["data"]["id"].as_str().expect("id").to_string();
        assert!(key.starts_with("cek_"));
        assert_eq!(creada["data"]["empresa_id"], empresa);
        assert_eq!(creada["data"]["estado"], "activa");
        assert_eq!(
            creada["data"]["scopes"],
            json!(["catalogo:leer", "pedidos:leer"])
        );

        let (status, listado) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/api-keys",
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let item = listado["data"]
            .as_array()
            .expect("keys")
            .iter()
            .find(|item| item["id"] == id)
            .expect("key listada");
        assert_eq!(item["scopes"], json!(["catalogo:leer", "pedidos:leer"]));

        let (status, token) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/token",
            Value::Null,
            &[("x-api-key", key.as_str())],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(token["data"]["token_type"], "Bearer");
        assert_eq!(token["data"]["expires_in"], 900);
        let payload = identity_service::auth::verificar_token(
            token["data"]["access_token"].as_str().expect("jwt"),
            &identity_service::jwt_keys::ClavesJwt::solo_legado("secreto-de-prueba"),
        )
        .expect("jwt");
        assert_eq!(payload.rol, "operativo");
        assert_eq!(payload.tenant_id.as_deref(), Some(empresa.as_str()));
        assert_eq!(payload.scopes, vec!["catalogo:leer", "pedidos:leer"]);

        let (status, auditoria) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa}/auditoria"),
            Value::Null,
            &auditoria_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let acciones: Vec<&str> = auditoria["data"]
            .as_array()
            .expect("auditoria")
            .iter()
            .filter_map(|evento| evento["accion"].as_str())
            .collect();
        assert!(acciones.contains(&"api_key.creada"));
        assert!(acciones.contains(&"api_key.uso"));

        let (status, rotada) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/api-keys/{id}/rotar"),
            json!({ "expira_en_dias": 30 }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let nueva_key = rotada["data"]["key"]
            .as_str()
            .expect("nueva key")
            .to_string();
        let nuevo_id = rotada["data"]["id"].as_str().expect("nuevo id").to_string();
        assert_ne!(nuevo_id, id);
        assert!(nueva_key.starts_with("cek_"));
        assert_eq!(rotada["data"]["rol"], "operativo");
        assert_eq!(
            rotada["data"]["scopes"],
            json!(["catalogo:leer", "pedidos:leer"])
        );

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/token",
            Value::Null,
            &[("x-api-key", key.as_str())],
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let (status, token_nuevo) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/token",
            Value::Null,
            &[("x-api-key", nueva_key.as_str())],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let payload_nuevo = identity_service::auth::verificar_token(
            token_nuevo["data"]["access_token"].as_str().expect("jwt"),
            &identity_service::jwt_keys::ClavesJwt::solo_legado("secreto-de-prueba"),
        )
        .expect("jwt");
        assert_eq!(payload_nuevo.scopes, vec!["catalogo:leer", "pedidos:leer"]);

        let (status, revocada) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/api-keys/{nuevo_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(revocada["data"]["estado"], "revocada");

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/token",
            Value::Null,
            &[("x-api-key", nueva_key.as_str())],
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);

        let (status, auditoria) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa}/auditoria"),
            Value::Null,
            &auditoria_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let acciones: Vec<&str> = auditoria["data"]
            .as_array()
            .expect("auditoria")
            .iter()
            .filter_map(|evento| evento["accion"].as_str())
            .collect();
        assert!(acciones.contains(&"api_key.rotada"));
        assert!(acciones.contains(&"api_key.revocada"));

        let (status, por_defecto) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/api-keys",
            json!({ "nombre": "Integración default", "rol": "vendedor" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            por_defecto["data"]["scopes"]
                .as_array()
                .expect("scopes")
                .len(),
            api_scopes::SCOPES.len()
        );

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/api-keys",
            json!({
                "nombre": "Integración inválida",
                "rol": "vendedor",
                "scopes": ["catalogo:borrar"]
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "SCOPE_NO_PERMITIDO");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/api-keys",
            json!({
                "nombre": "Integración vacía",
                "rol": "vendedor",
                "scopes": []
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "SCOPE_NO_PERMITIDO");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/api-keys",
            json!({ "nombre": "Integración", "rol": "platform_admin" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VALIDACION");

        let admin = autorizacion(&Uuid::new_v4().to_string(), "platform_admin");
        let (status, error) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/api-keys",
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "EMPRESA_REQUERIDA");
    })
    .await
}

#[tokio::test]
async fn debe_leer_y_actualizar_la_configuracion_del_sitio() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let (status, inicial) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/configuracion/sitio",
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(inicial["data"]["background_overlay"], 35);
        assert_eq!(inicial["data"]["plantilla"], "clasica");
        assert_eq!(inicial["data"]["origen_personalizacion"]["tema"], "defecto");

        let admin = autorizacion(&Uuid::new_v4().to_string(), "platform_admin");
        let (status, actualizada) = enviar(
            &ctx.app,
            "PATCH",
            "/api/v2/configuracion/sitio",
            json!({
                "plantilla": "minimal",
                "tema": { "color_primario": "#ABCDEF", "radio_bordes": 8 },
                "background_alt": "Portada",
                "background_overlay": 50
            }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizada["data"]["plantilla"], "minimal");
        assert_eq!(actualizada["data"]["tema"]["color_primario"], "#ABCDEF");
        assert_eq!(actualizada["data"]["tema"]["radio_bordes"], 8);
        assert_eq!(actualizada["data"]["background_alt"], "Portada");
        assert_eq!(actualizada["data"]["background_overlay"], 50);
        assert_eq!(
            actualizada["data"]["origen_personalizacion"]["tema"],
            "plataforma"
        );

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            "/api/v2/configuracion/sitio",
            json!({ "background_activo": true }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "BACKGROUND_INVALIDO");

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            "/api/v2/configuracion/sitio",
            json!({ "tema": { "color_primario": "rojo" } }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "PERSONALIZACION_INVALIDA");

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            "/api/v2/configuracion/sitio",
            json!({ "background_objeto_id": Uuid::new_v4().to_string() }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "PLATFORM_TENANT_ID_NO_CONFIGURADO");

        let comprador = autorizacion(&Uuid::new_v4().to_string(), "comprador");
        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            "/api/v2/configuracion/sitio",
            json!({ "plantilla": "minimal" }),
            &headers(&comprador),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    })
    .await
}

#[tokio::test]
async fn debe_crear_gestionar_y_resolver_empresas() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo_empresario = correo();
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo_empresario,
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);

        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa de prueba",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "ruc": "RUC-001",
                "moneda": "nio"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("id").to_string();
        assert_eq!(creada["data"]["slug"], slug);
        assert_eq!(creada["data"]["vertical_id"], "retail");
        assert_eq!(creada["data"]["pack_codigo"], "pack_retail");
        assert_eq!(creada["data"]["moneda"], "NIO");
        assert_eq!(creada["data"]["plantilla"], "clasica");
        assert_eq!(creada["data"]["background_overlay"], 35);
        assert_eq!(
            creada["data"]["origen_personalizacion"]["plantilla"],
            "defecto"
        );

        let actualizado = ctx
            .usuarios
            .encontrar_por_id(&empresario.id)
            .await
            .expect("usuario")
            .expect("existe");
        assert_eq!(actualizado.tenant_id.as_deref(), Some(empresa_id.as_str()));
        assert_eq!(actualizado.rol, "empresario");

        let (status, por_id) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}"),
            Value::Null,
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(por_id["data"]["id"], empresa_id);

        let (status, por_slug) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{slug}"),
            Value::Null,
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(por_slug["data"]["slug"], slug);

        let (status, perfil) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/perfil"),
            json!({
                "razon_social": "Empresa de prueba S.A.",
                "plantilla": "boutique",
                "tema": { "color_primario": "#112233", "radio_bordes": 4 }
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(perfil["data"]["razon_social"], "Empresa de prueba S.A.");
        assert_eq!(perfil["data"]["plantilla"], "boutique");
        assert_eq!(perfil["data"]["tema"]["color_primario"], "#112233");

        let nuevo_slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, cambiada) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/slug"),
            json!({ "slug": nuevo_slug }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cambiada["data"]["slug"], nuevo_slug);

        let (status, redirigida) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{slug}"),
            Value::Null,
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(redirigida["slug"], nuevo_slug);

        let (status, vendedor) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/vendedores"),
            json!({
                "nombre": "Vendedor de prueba",
                "correo": correo(),
                "contrasena": "ClaveSegura2026!"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(vendedor["data"]["rol"], "vendedor");

        sqlx::query(
            "INSERT INTO identity.packs (codigo, version, vertical_codigo, nombre)
             VALUES ('pack_retail', 2, 'retail', 'Retail v2') ON CONFLICT DO NOTHING",
        )
        .execute(ctx.db.pool())
        .await
        .expect("pack v2");
        sqlx::query(
            "INSERT INTO identity.pack_regiones
               (pack_codigo, pack_version, region_codigo, predeterminada, activo)
             VALUES ('pack_retail', 2, 'NI', true, true) ON CONFLICT DO NOTHING",
        )
        .execute(ctx.db.pool())
        .await
        .expect("region pack v2");
        let admin = autorizacion(&Uuid::new_v4().to_string(), "platform_admin");
        let (status, pack) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/pack"),
            json!({ "pack_codigo": "pack_retail", "pack_version": 2 }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(pack["data"]["pack_version"], 2);
    })
    .await
}

#[tokio::test]
async fn debe_suspender_y_reactivar_la_empresa_bloqueando_el_login() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo_empresario = correo();
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario ciclo".into(),
                correo: correo_empresario.clone(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("ciclo-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa ciclo de vida",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "ruc": format!("RUC-{}", &Uuid::new_v4().simple().to_string()[..8]),
                "moneda": "nio"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("id").to_string();

        let login = || {
            let app = ctx.app.clone();
            let correo = correo_empresario.clone();
            async move {
                enviar(
                    &app,
                    "POST",
                    "/api/v2/auth/login",
                    json!({ "correo": correo, "contrasena": "ClaveSegura2026!" }),
                    &[],
                )
                .await
            }
        };

        let (status, sesion) = login().await;
        assert_eq!(status, StatusCode::OK);
        let refresh = sesion["data"]["refresh_token"]
            .as_str()
            .expect("refresh")
            .to_string();

        // El empresario no puede suspenderse a sí mismo.
        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/estado"),
            json!({ "estado": "suspendida" }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let admin = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Admin ciclo".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "super_admin".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("platform_admin");
        let admin = autorizacion(&admin.id, "super_admin");

        let (status, suspendida) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/estado"),
            json!({ "estado": "suspendida", "motivo": "Prueba de suspensión" }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(suspendida["data"]["estado"], "suspendida");

        let (status, error) = login().await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["codigo"], "EMPRESA_SUSPENDIDA");

        // La suspensión revoca las sesiones emitidas antes.
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/refresh",
            json!({ "refresh_token": refresh }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(error["codigo"], "NO_AUTORIZADO");

        let (status, activa) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/estado"),
            json!({ "estado": "activa" }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(activa["data"]["estado"], "activa");
        let (status, _) = login().await;
        assert_eq!(status, StatusCode::OK);

        // `inactiva` es cierre operativo; no se puede volver a suspender.
        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/estado"),
            json!({ "estado": "inactiva" }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/estado"),
            json!({ "estado": "suspendida" }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "TRANSICION_ESTADO_INVALIDA");
    })
    .await
}

#[tokio::test]
async fn debe_exportar_solicitar_y_purgar_la_eliminacion_del_tenant() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo_empresario = correo();
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario export".into(),
                correo: correo_empresario.clone(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("export-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa exportable",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "moneda": "nio"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("id").to_string();

        sqlx::query(
            "INSERT INTO identity.partes
               (empresa_id, tipo, nombre, nombre_comercial, identificador_tipo,
                identificador_valor, estado, metadata, creado_por)
             VALUES ($1::uuid, 'persona', 'Cliente', '', 'ninguno', '',
                     'activo', '{}'::jsonb, $2::uuid)",
        )
        .bind(&empresa_id)
        .bind(&empresario.id)
        .execute(ctx.db.pool())
        .await
        .expect("parte");

        let admin = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Admin export".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "super_admin".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("platform_admin");
        let admin = autorizacion(&admin.id, "super_admin");

        let (status, exportado) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/exportacion"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(exportado["data"]["formato"], "core-engine.tenant-export.v1");
        assert_eq!(exportado["data"]["partes"][0]["nombre"], "Cliente");
        assert!(exportado["data"]["usuarios"][0]
            .get("contrasena_hash")
            .is_none());
        assert!(exportado["data"]["alcance"]["incluye"][0] == "identity");

        let (status, solicitud) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/eliminacion"),
            json!({ "motivo": "Cierre de prueba", "retencion_dias": 0 }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(solicitud["data"]["purgable"], true);
        assert_eq!(solicitud["data"]["solicitud"]["estado"], "pendiente");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo_empresario, "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["codigo"], "EMPRESA_INACTIVA");

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/eliminacion"),
            json!({ "retencion_dias": 0 }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (status, purgada) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/eliminacion/purgar"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(purgada["data"]["solicitud"]["estado"], "purgada");

        let nombre: String =
            sqlx::query_scalar("SELECT nombre FROM identity.empresas WHERE id = $1::uuid")
                .bind(&empresa_id)
                .fetch_one(ctx.db.pool())
                .await
                .expect("empresa");
        assert_eq!(nombre, "Empresa eliminada");
        let correo_borrado: String =
            sqlx::query_scalar("SELECT correo FROM identity.usuarios WHERE id = $1::uuid")
                .bind(&empresario.id)
                .fetch_one(ctx.db.pool())
                .await
                .expect("usuario");
        assert!(correo_borrado.starts_with("eliminado+"));
        assert!(correo_borrado.ends_with("@core-engine.invalid"));
        let parte: String = sqlx::query_scalar(
            "SELECT nombre FROM identity.partes WHERE empresa_id = $1::uuid LIMIT 1",
        )
        .bind(&empresa_id)
        .fetch_one(ctx.db.pool())
        .await
        .expect("parte");
        assert_eq!(parte, "Parte eliminada");
        let sesiones: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM identity.sesiones
              WHERE usuario_id IN (SELECT id FROM identity.usuarios WHERE tenant_id = $1::uuid)",
        )
        .bind(&empresa_id)
        .fetch_one(ctx.db.pool())
        .await
        .expect("sesiones");
        assert_eq!(sesiones, 0);

        // La purga externa es reintentable: una solicitud ya purgada puede repetirse.
        let (status, repetida) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/eliminacion/purgar"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(repetida["data"]["solicitud"]["estado"], "purgada");
        assert!(repetida["data"]["servicios"].is_array());
    })
    .await
}

#[tokio::test]
async fn debe_cancelar_la_solicitud_de_eliminacion_antes_de_la_retencion() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo_empresario = correo();
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario cancela".into(),
                correo: correo_empresario.clone(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("cancela-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa cancelable",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "moneda": "nio"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("id").to_string();

        let admin = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Admin cancela".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "super_admin".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("platform_admin");
        let admin = autorizacion(&admin.id, "super_admin");

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/eliminacion"),
            json!({ "retencion_dias": 30 }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/eliminacion/purgar"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (status, cancelada) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/eliminacion"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cancelada["data"]["solicitud"]["estado"], "cancelada");

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/eliminacion/purgar"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/estado"),
            json!({ "estado": "activa" }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo_empresario, "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    })
    .await
}

#[tokio::test]
async fn debe_activar_capacidades_extra_al_crear_empresa() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario fidelidad".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("fidelidad-{}", &Uuid::new_v4().simple().to_string()[..8]);

        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa con fidelidad",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "capacidades_extra": ["fidelizacion"]
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("id").to_string();

        let (status, manifiesto) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/features"),
            Value::Null,
            &headers(&[
                ("x-user-id", empresario.id.clone()),
                ("x-user-rol", "empresario".to_string()),
                ("x-user-email", "actor@test.dev".to_string()),
                ("x-tenant", empresa_id.clone()),
            ]),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let capacidades = manifiesto["data"]["capacidades"]
            .as_array()
            .expect("capacidades");
        let fidelizacion = capacidades
            .iter()
            .find(|capacidad| capacidad["codigo"] == "fidelizacion")
            .expect("capacidad fidelizacion");
        assert_eq!(fidelizacion["activo"], true);
        assert_eq!(fidelizacion["modulo"], "loyalty");
        let features = manifiesto["data"]["features"].as_array().expect("features");
        for feature in [
            "fidelizacion.programas",
            "fidelizacion.tarjetas",
            "fidelizacion.canjes",
        ] {
            assert!(
                features.iter().any(|valor| valor == feature),
                "falta la feature {feature}"
            );
        }

        let otro = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario invalido".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa con capacidad invalida",
                "slug": format!("invalida-{}", &Uuid::new_v4().simple().to_string()[..8]),
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "capacidades_extra": ["no_existe"]
            }),
            &headers(&autorizacion(&otro.id, "empresario")),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "CAPACIDAD_NO_DISPONIBLE");
    })
    .await
}

#[tokio::test]
async fn debe_negar_empresas_a_quien_no_es_miembro() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Dueño".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (_, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa privada",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&actor),
        )
        .await;
        let empresa_id = creada["data"]["id"].as_str().expect("id").to_string();

        let otro = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Otro".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("otro");
        let otro_actor = autorizacion(&otro.id, "empresario");
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}"),
            Value::Null,
            &headers(&otro_actor),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/perfil"),
            json!({ "razon_social": "No permitido" }),
            &headers(&otro_actor),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let comprador = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Comprador".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "comprador".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("comprador");
        let comprador_actor = autorizacion(&comprador.id, "comprador");
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Otra empresa",
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&comprador_actor),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_personal_e_incorporaciones() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo_empresario = correo();
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo_empresario,
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let actor_headers = headers(&actor);
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (_, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa personal",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &actor_headers,
        )
        .await;
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor_headers = headers(&actor_pares);

        let (status, rol) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "estilista",
                "nombre": "Estilista",
                "descripcion": "Atiende citas",
                "permisos": {"acciones": ["agenda.leer", "agenda.escribir"]}
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let rol_id = rol["data"]["id"].as_str().expect("rol").to_string();
        assert_eq!(rol["data"]["codigo"], "estilista");

        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/roles/{rol_id}"),
            json!({ "activo": true }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, puesto) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/puestos"),
            json!({ "codigo": "sillon_1", "nombre": "Sillón 1", "tipo": "sillon" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let puesto_id = puesto["data"]["id"].as_str().expect("puesto").to_string();

        let (status, vendedor) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/vendedores"),
            json!({
                "nombre": "Vendedor",
                "correo": correo(),
                "contrasena": "ClaveSegura2026!"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let vendedor_id = vendedor["data"]["id"]
            .as_str()
            .expect("vendedor")
            .to_string();

        let (status, asignacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal"),
            json!({
                "usuario_id": vendedor_id,
                "rol_empresa_id": rol_id,
                "puesto_id": puesto_id
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(asignacion["data"]["estado"], "activa");

        let (status, asignaciones) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(asignaciones["data"]
            .as_array()
            .expect("asignaciones")
            .iter()
            .any(|item| item["usuario_id"] == vendedor_id));

        let correo_invitado = correo();
        let (status, invitacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_invitado,
                "nombre": "Nuevo",
                "rol_empresa_id": rol_id,
                "puesto_id": puesto_id
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert!(invitacion["data"]["url_invitacion"]
            .as_str()
            .expect("url")
            .contains("/incorporacion/"));

        let mensaje = ctx
            .email
            .enviados
            .lock()
            .expect("email")
            .last()
            .cloned()
            .expect("correo invitación");
        let token = mensaje
            .text
            .split("/incorporacion/")
            .nth(1)
            .and_then(|resto| resto.split_whitespace().next())
            .expect("token")
            .to_string();

        let (status, consulta) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/incorporaciones/{token}"),
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(consulta["data"]["valida"], true);
        assert_eq!(consulta["data"]["correo"], correo_invitado);

        let (status, sesion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{token}/aceptar"),
            json!({ "nombre": "Nuevo Operativo", "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(sesion["data"]["usuario"]["rol"], "operativo");
        assert_eq!(sesion["data"]["usuario"]["rol_empresa_id"], rol_id);
        assert_eq!(sesion["data"]["usuario"]["puesto_id"], puesto_id);

        let (status, segunda) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo(),
                "rol_empresa_id": rol_id
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let segunda_id = segunda["data"]["id"]
            .as_str()
            .expect("invitación")
            .to_string();
        let (status, revocada) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal/{segunda_id}/revocar"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(revocada["data"]["ok"], true);

        let correo_whatsapp = correo();
        let enviados_antes = ctx.email.enviados.lock().expect("email").len();
        let (status, whatsapp) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_whatsapp,
                "rol_empresa_id": rol_id,
                "canal": "whatsapp"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert!(whatsapp["data"]["url_invitacion"]
            .as_str()
            .expect("url whatsapp")
            .contains("/incorporacion/"));
        assert_eq!(
            ctx.email.enviados.lock().expect("email").len(),
            enviados_antes,
            "el canal whatsapp no debe enviar correo"
        );

        let (status, invalida) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo(),
                "rol_empresa_id": rol_id,
                "canal": "sms"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(invalida["codigo"], "VALIDACION");
    })
    .await
}

#[tokio::test]
async fn debe_expirar_reenviar_invitaciones_y_listar_permisos() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa renovación",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor_headers = headers(&actor_pares);

        let (status, catalogo) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/permisos"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let codigos: Vec<&str> = catalogo["data"]
            .as_array()
            .expect("permisos")
            .iter()
            .filter_map(|permiso| permiso["codigo"].as_str())
            .collect();
        for esperado in [
            "personal.gestionar",
            "auditoria.leer",
            "facturacion.comprobantes.emitir",
        ] {
            assert!(codigos.contains(&esperado), "falta permiso {esperado}");
        }

        let (status, rol) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "recepcion",
                "nombre": "Recepción",
                "permisos": { "acciones": ["catalogo.leer", "personal.leer"] }
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let rol_id = rol["data"]["id"].as_str().expect("rol").to_string();

        let correo_invitado = correo();
        let (status, invitacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_invitado,
                "rol_empresa_id": rol_id,
                "canal": "whatsapp"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(invitacion["data"]["canal"], "whatsapp");
        assert_eq!(invitacion["data"]["correo_enviado"], false);
        let invitacion_id = invitacion["data"]["id"]
            .as_str()
            .expect("invitación")
            .to_string();
        let url_inicial = invitacion["data"]["url_invitacion"]
            .as_str()
            .expect("url inicial");
        let token_inicial = url_inicial.rsplit('/').next().expect("token").to_string();

        let (status, duplicada) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_invitado,
                "rol_empresa_id": rol_id,
                "canal": "whatsapp"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(duplicada["codigo"], "INVITACION_DUPLICADA");

        sqlx::query(
            "UPDATE identity.invitaciones_personal
                SET expira_en = NOW() - INTERVAL '1 hour'
              WHERE id = $1::uuid",
        )
        .bind(&invitacion_id)
        .execute(ctx.db.pool())
        .await
        .expect("expirar invitación");
        let (status, lista) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let expirada = lista["data"]
            .as_array()
            .expect("lista")
            .iter()
            .find(|item| item["id"] == invitacion_id)
            .expect("invitación expirada");
        assert_eq!(expirada["estado"], "expirada");
        assert_eq!(expirada["canal"], "whatsapp");
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/incorporaciones/{token_inicial}"),
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::GONE);

        let (status, reenviada) = enviar(
            &ctx.app,
            "POST",
            &format!(
                "/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_id}/reenviar"
            ),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(reenviada["data"]["estado"], "pendiente");
        assert_eq!(reenviada["data"]["canal"], "whatsapp");
        let url_nueva = reenviada["data"]["url_invitacion"]
            .as_str()
            .expect("url nueva");
        assert_ne!(url_nueva, url_inicial);
        let token_nuevo = url_nueva.rsplit('/').next().expect("token nuevo");
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/incorporaciones/{token_nuevo}"),
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/incorporaciones/{token_inicial}"),
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::GONE);

        sqlx::query(
            "UPDATE identity.invitaciones_personal
                SET expira_en = NOW() - INTERVAL '1 hour'
              WHERE id = $1::uuid",
        )
        .bind(&invitacion_id)
        .execute(ctx.db.pool())
        .await
        .expect("expirar de nuevo");
        let (status, nueva) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_invitado,
                "rol_empresa_id": rol_id,
                "canal": "email"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(nueva["data"]["canal"], "email");
        assert_eq!(nueva["data"]["correo_enviado"], true);

        let (status, conflicto) = enviar(
            &ctx.app,
            "POST",
            &format!(
                "/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_id}/reenviar"
            ),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(conflicto["codigo"], "INVITACION_DUPLICADA");
    })
    .await
}

#[tokio::test]
async fn debe_aceptar_invitacion_con_cuenta_existente() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa existente",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor_headers = headers(&actor_pares);

        let (status, rol) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "asesor",
                "nombre": "Asesor",
                "permisos": { "acciones": ["catalogo.leer", "personal.leer"] }
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let rol_id = rol["data"]["id"].as_str().expect("rol").to_string();

        let correo_existente = correo();
        let existente = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Cuenta existente".into(),
                correo: correo_existente.clone(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "comprador".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("usuario existente");
        let (status, invitacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_existente,
                "rol_empresa_id": rol_id,
                "canal": "email"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let token = invitacion["data"]["url_invitacion"]
            .as_str()
            .expect("url")
            .rsplit('/')
            .next()
            .expect("token")
            .to_string();
        let headers_existente = autorizacion(&existente.id, "comprador");
        let (status, sesion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{token}/aceptar-existente"),
            Value::Null,
            &headers(&headers_existente),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(sesion["data"]["usuario"]["tenant_id"], empresa_id);
        assert_eq!(sesion["data"]["usuario"]["rol"], "operativo");
        assert_eq!(sesion["data"]["usuario"]["rol_empresa_id"], rol_id);
        assert!(sesion["data"]["access_token"].is_string());
        let permisos = sesion["data"]["usuario"]["permisos"]
            .as_array()
            .expect("permisos");
        assert!(permisos.iter().any(|item| item == "personal.leer"));
        let asignacion: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM identity.asignaciones_personal
              WHERE empresa_id = $1::uuid AND usuario_id = $2::uuid AND estado = 'activa'",
        )
        .bind(&empresa_id)
        .bind(&existente.id)
        .fetch_one(ctx.db.pool())
        .await
        .expect("asignación");
        assert_eq!(asignacion, 1);
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{token}/aceptar-existente"),
            Value::Null,
            &headers(&headers_existente),
        )
        .await;
        assert_eq!(status, StatusCode::GONE);

        let otro_correo = correo();
        let otro = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Otra cuenta".into(),
                correo: otro_correo.clone(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "comprador".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("otro usuario");
        let (status, invitacion_ajena) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": otro_correo,
                "rol_empresa_id": rol_id,
                "canal": "whatsapp"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let token_ajeno = invitacion_ajena["data"]["url_invitacion"]
            .as_str()
            .expect("url ajena")
            .rsplit('/')
            .next()
            .expect("token ajeno")
            .to_string();
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{token_ajeno}/aceptar-existente"),
            Value::Null,
            &headers(&headers_existente),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["codigo"], "ACCESO_DENEGADO");
        let _ = otro;
    })
    .await
}

#[tokio::test]
async fn debe_actualizar_y_eliminar_personal_con_protecciones() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa personal CRUD",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor_headers = headers(&actor_pares);

        let (status, roles) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let rol_empresario = roles["data"]
            .as_array()
            .expect("roles")
            .iter()
            .find(|rol| rol["codigo"] == "empresario")
            .expect("rol empresario");
        let rol_empresario_id = rol_empresario["id"]
            .as_str()
            .expect("rol empresario id")
            .to_string();

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/roles/{rol_empresario_id}"),
            json!({ "activo": false }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "ROL_PROTEGIDO");

        let (status, error) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/roles/{rol_empresario_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "ROL_PROTEGIDO");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "empresario",
                "nombre": "Otro empresario",
                "permisos": { "acciones": ["catalogo.leer"] }
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "ROL_RESERVADO");

        let (status, asignaciones) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let asignacion_owner = asignaciones["data"]
            .as_array()
            .expect("asignaciones")
            .iter()
            .find(|asignacion| asignacion["usuario_id"] == empresario.id)
            .expect("asignación owner");
        let asignacion_owner_id = asignacion_owner["id"]
            .as_str()
            .expect("asignación owner id")
            .to_string();
        assert_eq!(asignacion_owner["rol_codigo"], "empresario");

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal/{asignacion_owner_id}"),
            json!({ "estado": "suspendida" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["codigo"], "ACCESO_DENEGADO");

        let (status, error) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal/{asignacion_owner_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["codigo"], "ACCESO_DENEGADO");

        let (status, rol) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "supervisor",
                "nombre": "Supervisor",
                "descripcion": "Inicial",
                "permisos": { "acciones": ["catalogo.leer", "ordenes.leer"] }
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let rol_id = rol["data"]["id"].as_str().expect("rol id").to_string();

        let admin_global = autorizacion(&Uuid::new_v4().to_string(), "super_admin");
        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal/{asignacion_owner_id}"),
            json!({ "rol_empresa_id": rol_id }),
            &headers(&admin_global),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "ULTIMO_EMPRESARIO");

        let (status, error) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal/{asignacion_owner_id}"),
            Value::Null,
            &headers(&admin_global),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "ULTIMO_EMPRESARIO");

        let (status, actualizado) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/roles/{rol_id}"),
            json!({
                "codigo": "supervisor_turno",
                "nombre": "Supervisor de turno",
                "descripcion": "Turno tarde",
                "permisos": { "acciones": ["catalogo.leer"] }
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizado["data"]["codigo"], "supervisor_turno");
        assert_eq!(actualizado["data"]["nombre"], "Supervisor de turno");
        assert_eq!(
            actualizado["data"]["permisos"]["acciones"],
            json!(["catalogo.leer"])
        );

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/roles/{rol_id}"),
            json!({ "codigo": "empresario" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "ROL_RESERVADO");

        let (status, temporal) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "temporal",
                "nombre": "Temporal",
                "permisos": { "acciones": ["catalogo.leer"] }
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let temporal_id = temporal["data"]["id"]
            .as_str()
            .expect("temporal")
            .to_string();
        let (status, eliminado) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/roles/{temporal_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(eliminado["data"]["ok"], true);

        let (status, puesto) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/puestos"),
            json!({ "codigo": "caja_1", "nombre": "Caja 1", "tipo": "operativo" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let puesto_libre_id = puesto["data"]["id"].as_str().expect("puesto").to_string();
        let (status, actualizado) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/puestos/{puesto_libre_id}"),
            json!({ "nombre": "Caja Principal", "tipo": "caja", "activo": false }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizado["data"]["nombre"], "Caja Principal");
        assert_eq!(actualizado["data"]["tipo"], "caja");
        assert_eq!(actualizado["data"]["activo"], false);
        let (status, eliminado) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/puestos/{puesto_libre_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(eliminado["data"]["ok"], true);

        let (status, puesto) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/puestos"),
            json!({ "codigo": "caja_2", "nombre": "Caja 2" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let puesto_id = puesto["data"]["id"].as_str().expect("puesto 2").to_string();

        let correo_invitacion = correo();
        let (status, invitacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_invitacion,
                "nombre": "Nuevo",
                "rol_empresa_id": rol_id,
                "puesto_id": puesto_id,
                "canal": "whatsapp"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let invitacion_id = invitacion["data"]["id"]
            .as_str()
            .expect("invitación id")
            .to_string();

        let (status, error) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/roles/{rol_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "ROL_EN_USO");

        let (status, error) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/puestos/{puesto_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "PUESTO_EN_USO");

        let (status, actualizada) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_id}"),
            json!({
                "nombre": "Nombre corregido",
                "tipo": "contratacion",
                "puesto_id": null
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizada["data"]["nombre"], "Nombre corregido");
        assert_eq!(actualizada["data"]["tipo"], "contratacion");
        assert_eq!(actualizada["data"]["puesto_id"], Value::Null);

        let (status, error) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "INVITACION_PENDIENTE");

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_id}/revocar"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, eliminada) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(eliminada["data"]["ok"], true);

        let correo_aceptar = correo();
        let (status, invitacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_aceptar,
                "rol_empresa_id": rol_id,
                "puesto_id": puesto_id,
                "canal": "whatsapp"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let url = invitacion["data"]["url_invitacion"]
            .as_str()
            .expect("url invitación");
        let token = url.rsplit('/').next().expect("token").to_string();
        let (status, sesion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{token}/aceptar"),
            json!({ "nombre": "Persona Nueva", "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let usuario_id = sesion["data"]["usuario"]["id"]
            .as_str()
            .expect("usuario aceptado")
            .to_string();

        let (status, asignaciones) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let asignacion = asignaciones["data"]
            .as_array()
            .expect("asignaciones")
            .iter()
            .find(|asignacion| asignacion["usuario_id"] == usuario_id)
            .expect("asignación invitada");
        let asignacion_id = asignacion["id"]
            .as_str()
            .expect("asignación id")
            .to_string();

        let (status, actualizada) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal/{asignacion_id}"),
            json!({
                "estado": "suspendida"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizada["data"]["estado"], "suspendida");

        let (status, finalizada) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal/{asignacion_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(finalizada["data"]["ok"], true);

        let (status, asignaciones) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let finalizada = asignaciones["data"]
            .as_array()
            .expect("asignaciones")
            .iter()
            .find(|asignacion| asignacion["id"] == asignacion_id)
            .expect("asignación finalizada");
        assert_eq!(finalizada["estado"], "finalizada");
        assert!(finalizada["termina_en"].is_string());

        let (status, error) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/asignaciones-personal/{asignacion_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(error["codigo"], "ASIGNACION_FINALIZADA");

        let (status, auditoria) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/auditoria"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let acciones: Vec<&str> = auditoria["data"]
            .as_array()
            .expect("auditoria")
            .iter()
            .filter_map(|evento| evento["accion"].as_str())
            .collect();
        for accion in [
            "rol.eliminado",
            "puesto.actualizado",
            "puesto.eliminado",
            "invitacion.actualizada",
            "invitacion.eliminada",
            "asignacion.actualizada",
            "asignacion.finalizada",
        ] {
            assert!(acciones.contains(&accion), "falta auditoría {accion}");
        }
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_partes_contactos_direcciones_y_relaciones() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor_base = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (_, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa partes",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "pack_version": 1
            }),
            &headers(&actor_base),
        )
        .await;
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor_base.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor = headers(&actor_pares);

        let (status, parte) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes"),
            json!({
                "tipo": "persona",
                "nombre": "Ana Pérez",
                "nombre_comercial": "Ana",
                "identificador_tipo": "cedula",
                "identificador_valor": "001-010190-0001A"
            }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let parte_id = parte["data"]["id"].as_str().expect("parte").to_string();
        assert_eq!(parte["data"]["estado"], "activo");

        let (status, listado) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/partes?q=Ana"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listado["data"].as_array().expect("partes").len(), 1);

        let (status, actualizada) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}"),
            json!({ "nombre": "Ana María", "estado": "inactivo" }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizada["data"]["nombre"], "Ana María");
        assert_eq!(actualizada["data"]["estado"], "inactivo");

        let (status, contacto) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/contactos"),
            json!({ "tipo": "email", "valor": "ana@test.dev", "es_principal": true }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let contacto_id = contacto["data"]["id"]
            .as_str()
            .expect("contacto")
            .to_string();
        let (status, contactos) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/contactos"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(contactos["data"].as_array().expect("contactos").len(), 1);
        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/contactos/{contacto_id}"),
            json!({ "etiqueta": "trabajo" }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, direccion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/direcciones"),
            json!({ "tipo": "entrega", "linea_1": "Calle 1", "latitud": 12.1 }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let direccion_id = direccion["data"]["id"]
            .as_str()
            .expect("direccion")
            .to_string();
        let (status, _) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/direcciones/{direccion_id}"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (_, otra) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes"),
            json!({ "tipo": "organizacion", "nombre": "Proveedor S.A." }),
            &actor,
        )
        .await;
        let otra_id = otra["data"]["id"].as_str().expect("otra").to_string();
        let (status, relacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/relaciones"),
            json!({ "parte_destino_id": otra_id, "tipo": "proveedor" }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let relacion_id = relacion["data"]["id"]
            .as_str()
            .expect("relacion")
            .to_string();
        let (status, relaciones) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/relaciones"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(relaciones["data"][0]["parte_relacionada"]["id"], otra_id);
        let (status, _) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/relaciones/{relacion_id}"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_registros_y_exigir_capacidad() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor_base = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (_, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa registros",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "pack_version": 1
            }),
            &headers(&actor_base),
        )
        .await;
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor_base.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor = headers(&actor_pares);
        let (_, parte) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes"),
            json!({ "tipo": "persona", "nombre": "Paciente" }),
            &actor,
        )
        .await;
        let parte_id = parte["data"]["id"].as_str().expect("parte").to_string();

        let (status, registro) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros"),
            json!({
                "tipo": "nota",
                "titulo": "Primera nota",
                "datos": {"texto": "ok"},
                "adjuntos": ["11111111-1111-4111-8111-111111111111"]
            }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let registro_id = registro["data"]["id"]
            .as_str()
            .expect("registro")
            .to_string();
        assert_eq!(registro["data"]["tipo"], "nota");

        let (status, listado) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listado["data"].as_array().expect("registros").len(), 1);

        let (status, actualizado) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros/{registro_id}"),
            json!({ "titulo": "Nota corregida", "datos": {"texto": "corregido"} }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizado["data"]["titulo"], "Nota corregida");

        sqlx::query(
            "UPDATE identity.empresa_capacidades
                SET activo = false, actualizado_en = NOW()
              WHERE empresa_id = $1::uuid AND capacidad_codigo = 'registros'",
        )
        .bind(&empresa_id)
        .execute(ctx.db.pool())
        .await
        .expect("desactivar capacidad registros");
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros"),
            json!({ "tipo": "inspeccion", "datos": {} }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["codigo"], "CAPACIDAD_NO_ACTIVA");

        let (status, _) = enviar(
            &ctx.app,
            "DELETE",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros/{registro_id}"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    })
    .await
}

#[tokio::test]
async fn debe_validar_registros_contra_esquemas_versionados() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor_base = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (_, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa esquemas",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "pack_version": 1
            }),
            &headers(&actor_base),
        )
        .await;
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor_base.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor = headers(&actor_pares);
        let (_, parte) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes"),
            json!({ "tipo": "persona", "nombre": "Paciente" }),
            &actor,
        )
        .await;
        let parte_id = parte["data"]["id"].as_str().expect("parte").to_string();

        let esquema_v1 = json!({
            "type": "object",
            "required": ["texto"],
            "properties": { "texto": { "type": "string" } }
        });
        let (status, esquema) = enviar(
            &ctx.app,
            "PUT",
            &format!("/api/v2/empresas/{empresa_id}/registros/esquemas/nota"),
            json!({ "esquema": esquema_v1 }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(esquema["data"]["version"], 1);
        assert_eq!(esquema["data"]["activo"], true);

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros"),
            json!({ "tipo": "nota", "datos": {} }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "REGISTRO_INVALIDO");

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros"),
            json!({ "tipo": "nota", "datos": { "texto": "ok" } }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, activo) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/registros/esquemas/nota"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(activo["data"]["version"], 1);

        let esquema_v2 = json!({
            "type": "object",
            "required": ["texto", "autor"],
            "properties": {
                "texto": { "type": "string" },
                "autor": { "type": "string" }
            }
        });
        let (status, esquema) = enviar(
            &ctx.app,
            "PUT",
            &format!("/api/v2/empresas/{empresa_id}/registros/esquemas/nota"),
            json!({ "esquema": esquema_v2 }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(esquema["data"]["version"], 2);

        let (status, listado) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/registros/esquemas?tipo=nota"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let versiones = listado["data"].as_array().expect("esquemas");
        assert_eq!(versiones.len(), 2);
        assert_eq!(
            versiones
                .iter()
                .filter(|item| item["activo"] == true)
                .count(),
            1
        );

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes/{parte_id}/registros"),
            json!({ "tipo": "nota", "datos": { "texto": "ok" } }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "REGISTRO_INVALIDO");
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_extensiones_y_validar_json_schema() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor_base = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (_, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa extensiones",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "pack_version": 1
            }),
            &headers(&actor_base),
        )
        .await;
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor_base.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor = headers(&actor_pares);

        let (status, extension) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/extensiones"),
            json!({
                "codigo": "ficha_cliente",
                "nombre": "Ficha de cliente",
                "recurso": "cliente",
                "esquema": {
                    "type": "object",
                    "properties": {"edad": {"type": "integer", "minimum": 0}},
                    "required": ["edad"],
                    "additionalProperties": false
                }
            }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(extension["data"]["codigo"], "ficha_cliente");
        assert_eq!(extension["data"]["version"], 1);
        assert_eq!(extension["data"]["activo"], true);

        let (status, listado) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/extensiones"),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listado["data"].as_array().expect("extensiones").len(), 1);

        let (status, valido) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/extensiones/ficha_cliente/validar"),
            json!({ "datos": { "edad": 20 } }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(valido["data"]["valido"], true);

        let (status, invalido) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/extensiones/ficha_cliente/validar"),
            json!({ "datos": { "edad": -1 } }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(invalido["data"]["valido"], false);
        assert!(!invalido["data"]["errores"]
            .as_array()
            .expect("errores")
            .is_empty());

        let recurso_id = Uuid::new_v4().to_string();
        let (status, valores) = enviar(
            &ctx.app,
            "PUT",
            &format!(
                "/api/v2/empresas/{empresa_id}/extensiones/ficha_cliente/valores/{recurso_id}"
            ),
            json!({ "valores": { "edad": 20 } }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(valores["data"]["valores"]["edad"], 20);

        let (status, guardados) = enviar(
            &ctx.app,
            "GET",
            &format!(
                "/api/v2/empresas/{empresa_id}/extensiones/ficha_cliente/valores/{recurso_id}"
            ),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(guardados["data"]["version_schema"], 1);

        let clave = [("x-internal-key", "clave-interna-test")];
        let (status, internos) = enviar(
            &ctx.app,
            "POST",
            "/internal/extensiones/valores",
            json!({
                "empresa_id": empresa_id,
                "recurso": "cliente",
                "recurso_ids": [recurso_id]
            }),
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(internos["valores"][0]["codigo"], "ficha_cliente");
        assert_eq!(internos["valores"][0]["version_schema"], 1);
        assert_eq!(internos["valores"][0]["valores"]["edad"], 20);

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/internal/extensiones/valores",
            json!({
                "empresa_id": empresa_id,
                "recurso": "cliente",
                "recurso_ids": [recurso_id]
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, error) = enviar(
            &ctx.app,
            "PUT",
            &format!(
                "/api/v2/empresas/{empresa_id}/extensiones/ficha_cliente/valores/{recurso_id}"
            ),
            json!({ "valores": { "edad": -1 } }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VALORES_EXTENSION_INVALIDOS");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/extensiones"),
            json!({
                "codigo": "con_ref",
                "nombre": "Con ref",
                "recurso": "cliente",
                "esquema": {"$ref": "https://example.com/schema.json"}
            }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "ESQUEMA_EXTENSION_INVALIDO");

        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/extensiones/ficha_cliente"),
            json!({ "activo": false }),
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!(
                "/api/v2/empresas/{empresa_id}/extensiones/ficha_cliente/valores/{recurso_id}"
            ),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _) = enviar(
            &ctx.app,
            "DELETE",
            &format!(
                "/api/v2/empresas/{empresa_id}/extensiones/ficha_cliente/valores/{recurso_id}"
            ),
            Value::Null,
            &actor,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    })
    .await
}

#[tokio::test]
async fn debe_servir_la_api_interna_con_clave() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let usuario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("usuario");
        let actor_base = autorizacion(&usuario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (_, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa interna",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "pack_version": 1
            }),
            &headers(&actor_base),
        )
        .await;
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor_base.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor = headers(&actor_pares);
        let (_, parte) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/partes"),
            json!({ "tipo": "persona", "nombre": "Cliente interno" }),
            &actor,
        )
        .await;
        let parte_id = parte["data"]["id"].as_str().expect("parte").to_string();

        let clave = [("x-internal-key", "clave-interna-test")];
        let (status, usuario_interno) = enviar(
            &ctx.app,
            "GET",
            &format!("/internal/usuarios/{}", usuario.id),
            Value::Null,
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(usuario_interno["id"], usuario.id);

        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/internal/usuarios/{}", usuario.id),
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, vendedores) =
            enviar(&ctx.app, "GET", "/internal/vendedores", Value::Null, &clave).await;
        assert_eq!(status, StatusCode::OK);
        assert!(vendedores.as_array().is_some());
        let (status, conteo) = enviar(
            &ctx.app,
            "GET",
            "/internal/contar-vendedores",
            Value::Null,
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(conteo["vendedores"].as_i64().is_some());

        let (status, empresa) = enviar(
            &ctx.app,
            "GET",
            &format!("/internal/empresas/{empresa_id}"),
            Value::Null,
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(empresa["id"], empresa_id);

        let (status, configuracion) = enviar(
            &ctx.app,
            "GET",
            &format!("/internal/empresas/{empresa_id}/configuracion"),
            Value::Null,
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(configuracion["empresa_id"], empresa_id);
        assert_eq!(configuracion["vertical_id"], "retail");
        assert_eq!(configuracion["pack"]["codigo"], "pack_retail");
        assert_eq!(configuracion["modelos"][0], "comercio");
        assert_eq!(configuracion["items"], json!(["producto"]));
        assert_eq!(configuracion["fulfillment"], json!([]));
        assert_eq!(configuracion["requiere_agenda"], false);

        let (status, tema) = enviar(
            &ctx.app,
            "GET",
            &format!("/internal/empresas/{empresa_id}/tema"),
            Value::Null,
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(tema["tema_override"], json!({}));
        let (status, plataforma) = enviar(
            &ctx.app,
            "GET",
            "/internal/configuracion-sitio/tema",
            Value::Null,
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(plataforma.get("plantilla_override").is_some());

        let (status, capacidades) = enviar(
            &ctx.app,
            "POST",
            "/internal/empresas/capacidades",
            json!({ "empresa_ids": [empresa_id], "capacidades": ["registros"] }),
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(capacidades["capacidades"][0]["activo"], true);

        let (status, parte_interna) = enviar(
            &ctx.app,
            "GET",
            &format!("/internal/partes/{parte_id}?empresa_id={empresa_id}"),
            Value::Null,
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(parte_interna["id"], parte_id);

        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/internal/partes/{parte_id}"),
            Value::Null,
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, parte_creada) = enviar(
            &ctx.app,
            "POST",
            "/internal/partes",
            json!({
                "empresa_id": empresa_id,
                "creado_por": usuario.id,
                "tipo": "organizacion",
                "nombre": "Cliente interno nuevo",
                "nombre_comercial": "Comercio interno",
                "metadata": { "origen": "test-interno" }
            }),
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let nueva_parte_id = parte_creada["id"].as_str().expect("id parte interna");
        assert_eq!(parte_creada["nombre"], "Cliente interno nuevo");
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/internal/partes",
            json!({
                "empresa_id": empresa_id,
                "creado_por": usuario.id,
                "tipo": "persona",
                "nombre": "Sin clave"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, existente) = enviar(
            &ctx.app,
            "GET",
            &format!("/internal/partes/{nueva_parte_id}?empresa_id={empresa_id}"),
            Value::Null,
            &clave,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(existente["id"], nueva_parte_id);
    })
    .await
}

#[tokio::test]
async fn debe_sembrar_administrador_y_tenant_de_plataforma() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let url = std::env::var("TEST_DATABASE_URL").expect("url");
        let admin_email = format!("seed-{}@core-engine.test", Uuid::new_v4());
        let config = Arc::new(
            Config::from_pairs([
                ("DATABASE_URL", url.as_str()),
                ("JWT_SECRET", "secreto-de-prueba"),
                ("ADMIN_EMAIL", admin_email.as_str()),
                ("ADMIN_PASSWORD", "AdminSeed2026!"),
            ])
            .expect("config"),
        );

        let ya_habia_admin = ctx.usuarios.existe_admin().await.expect("admin previo");
        // El arranque real ejecuta el seed en una tarea sin task-local HTTP;
        // `tokio::spawn` reproduce esa condición y detecta un seed no fail-safe.
        let usuarios_seed = Arc::clone(&ctx.usuarios);
        let db_seed = Arc::clone(&ctx.db);
        let config_seed = Arc::clone(&config);
        tokio::spawn(async move {
            identity_service::seed::sembrar(&usuarios_seed, &db_seed, &config_seed).await;
        })
        .await
        .expect("tarea de seed");
        assert!(ctx.usuarios.existe_admin().await.expect("platform_admin"));
        if !ya_habia_admin {
            let admin = ctx
                .usuarios
                .encontrar_por_correo(&admin_email)
                .await
                .expect("buscar")
                .expect("admin creado");
            assert_eq!(admin.usuario.rol, "platform_admin");
        }

        let tenant = identity_service::seed::tenant_por_defecto();
        let fila = sqlx::query(
            "SELECT e.nombre, e.vertical_id, e.pack_codigo,
                    (SELECT COUNT(*)::int FROM identity.empresa_capacidades c
                      WHERE c.empresa_id = e.id) AS capacidades
               FROM identity.empresas e WHERE e.id = $1::uuid",
        )
        .bind(tenant)
        .fetch_one(ctx.db.pool())
        .await
        .expect("tenant");
        use sqlx::Row;
        assert_eq!(fila.get::<String, _>("nombre"), "Plataforma logística");
        assert_eq!(fila.get::<String, _>("vertical_id"), "flota");
        assert_eq!(fila.get::<String, _>("pack_codigo"), "pack_flota");
        assert!(fila.get::<i32, _>("capacidades") > 0);

        // Idempotente
        identity_service::seed::sembrar(&ctx.usuarios, &ctx.db, &config).await;
        assert!(ctx.usuarios.existe_admin().await.expect("platform_admin"));
    })
    .await
}

#[tokio::test]
async fn debe_crear_negocios_y_acotar_roles_e_invitaciones() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Grupo de prueba",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("id").to_string();
        let mut actor_pares = actor.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor_headers = headers(&actor_pares);
        activar_suscripcion_plataforma(&ctx.app, &actor, &empresa_id).await;

        // La empresa simple nace con su negocio principal, sin pasos extra.
        let (status, negocios) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let lista = negocios["data"].as_array().expect("negocios");
        assert_eq!(lista.len(), 1);
        assert_eq!(lista[0]["codigo"], "principal");
        assert_eq!(lista[0]["nombre"], "Grupo de prueba");
        assert_eq!(lista[0]["es_predeterminado"], true);
        let principal_id = lista[0]["id"].as_str().expect("principal").to_string();

        // Un segundo tipo de negocio exige al empresario activo y aporta su pack.
        let (status, flota) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            json!({
                "codigo": "taller_flota",
                "nombre": "Taller Flota",
                "vertical_id": "flota",
                "pack_codigo": "pack_flota"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let negocio_id = flota["data"]["id"]
            .as_str()
            .expect("negocio id")
            .to_string();
        assert_eq!(flota["data"]["vertical_id"], "flota");
        assert_eq!(flota["data"]["es_predeterminado"], false);

        // Cada negocio tiene su propio conjunto de capacidades.
        let (status, caps_flota) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/capacidades"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let caps_flota = caps_flota["data"].as_array().expect("caps flota");
        assert!(caps_flota
            .iter()
            .any(|cap| cap["capacidad_codigo"] == "logistica_rutas" && cap["activo"] == true));

        let (status, caps_principal) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/negocios/{principal_id}/capacidades"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let caps_principal = caps_principal["data"].as_array().expect("caps principal");
        assert!(!caps_principal
            .iter()
            .any(|cap| cap["capacidad_codigo"] == "logistica_rutas"));

        let (status, cap) = enviar(
            &ctx.app,
            "PATCH",
            &format!(
                "/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/capacidades/logistica_rutas"
            ),
            json!({ "activo": false }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cap["data"]["activo"], false);

        // Una capacidad que no aplica a la vertical del negocio se rechaza.
        let (status, _) = enviar(
            &ctx.app,
            "PATCH",
            &format!(
                "/api/v2/empresas/{empresa_id}/negocios/{principal_id}/capacidades/logistica_rutas"
            ),
            json!({ "activo": true }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        // El rol y la invitación quedan acotados a ese negocio.
        let (status, rol) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "regente_custom",
                "nombre": "Regente",
                "permisos": { "acciones": ["catalogo.leer"] },
                "negocio_id": negocio_id
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(rol["data"]["negocio_id"], negocio_id);
        let rol_id = rol["data"]["id"].as_str().expect("rol id").to_string();

        let (status, invitacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo(),
                "rol_empresa_id": rol_id,
                "negocio_id": negocio_id
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(invitacion["data"]["negocio_id"], negocio_id);

        // Un rol o puesto de otro negocio no puede mezclarse en la invitación.
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo(),
                "rol_empresa_id": rol_id,
                "negocio_id": Uuid::new_v4().to_string()
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(error["codigo"], "NO_ENCONTRADO");

        // Un gerente invitado con rol de negocio puede administrar solo su negocio.
        let (status, gerente_rol) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "gerente",
                "nombre": "Gerente",
                "permisos": { "acciones": ["personal.leer", "personal.gestionar"] },
                "negocio_id": negocio_id
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let gerente_rol_id = gerente_rol["data"]["id"]
            .as_str()
            .expect("rol gerente")
            .to_string();
        let correo_gerente = correo();
        let (status, invitacion_gerente) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_gerente,
                "rol_empresa_id": gerente_rol_id,
                "negocio_id": negocio_id
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let url_invitacion = invitacion_gerente["data"]["url_invitacion"]
            .as_str()
            .expect("url invitacion");
        let token = url_invitacion
            .rsplit('/')
            .next()
            .expect("token invitacion")
            .to_string();
        let (status, aceptada) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{token}/aceptar"),
            json!({ "nombre": "Gerente", "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let gerente_id = aceptada["data"]["usuario"]["id"]
            .as_str()
            .expect("gerente")
            .to_string();
        assert_eq!(aceptada["data"]["usuario"]["negocio_id"], negocio_id);

        // Al volver a iniciar sesión, el contexto conserva el negocio asignado.
        let (status, login_gerente) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo_gerente, "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(login_gerente["data"]["usuario"]["negocio_id"], negocio_id);

        let mut gerente_pares = autorizacion(&gerente_id, "operativo");
        gerente_pares.push(("x-tenant", empresa_id.clone()));
        gerente_pares.push(("x-negocio", negocio_id.clone()));
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "auxiliar",
                "nombre": "Auxiliar",
                "permisos": { "acciones": ["personal.leer"] },
                "negocio_id": negocio_id
            }),
            &headers(&gerente_pares),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "intruso",
                "nombre": "Intruso",
                "permisos": { "acciones": ["personal.gestionar"] },
                "negocio_id": principal_id
            }),
            &headers(&gerente_pares),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        // Un rol de empresa distinto de empresario no puede añadir negocios.
        let (status, vendedor) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/vendedores"),
            json!({
                "nombre": "Encargado",
                "correo": correo(),
                "contrasena": "ClaveSegura2026!"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let vendedor_id = vendedor["data"]["id"]
            .as_str()
            .expect("vendedor")
            .to_string();
        let mut vendedor_pares = autorizacion(&vendedor_id, "vendedor");
        vendedor_pares.push(("x-tenant", empresa_id.clone()));
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            json!({
                "codigo": "otro_negocio",
                "nombre": "Otro negocio",
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&vendedor_pares),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, auditoria) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/auditoria"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let eventos = auditoria["data"].as_array().expect("auditoria");
        assert!(eventos
            .iter()
            .any(|evento| evento["accion"] == "negocio.creado"));
        assert!(eventos
            .iter()
            .any(|evento| evento["accion"] == "rol.creado"));

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            json!({
                "codigo": "otro_fuera_alcance",
                "nombre": "Negocio no soportado",
                "vertical_id": "farmacia",
                "pack_codigo": "pack_farmacia"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VERTICAL_NO_SOPORTADA");

        let (status, plantillas) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/negocios/plantillas?vertical_id=retail",
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(plantillas["data"].as_array().expect("plantillas").len() >= 2);

        let (status, error) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/negocios/plantillas?vertical_id=farmacia",
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VERTICAL_NO_SOPORTADA");

        let (status, estado) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/estado"),
            json!({ "estado": "suspendido" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(estado["data"]["estado"], "suspendido");
    })
    .await
}

#[tokio::test]
async fn debe_usar_el_nombre_de_negocio_y_permitir_renombrarlo() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "TecnoWave S.A.",
                "negocio_nombre": "TecnoWave Retail",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("id").to_string();
        let mut actor_pares = actor.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor_headers = headers(&actor_pares);
        activar_suscripcion_plataforma(&ctx.app, &actor, &empresa_id).await;

        let (status, negocios) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let lista = negocios["data"].as_array().expect("negocios");
        assert_eq!(lista.len(), 1);
        assert_eq!(lista[0]["nombre"], "TecnoWave Retail");
        assert_eq!(lista[0]["codigo"], "principal");
        let negocio_id = lista[0]["id"].as_str().expect("negocio id").to_string();

        let (status, renombrado) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/negocios/{negocio_id}"),
            json!({ "nombre": "TecnoWave Comercial" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(renombrado["data"]["nombre"], "TecnoWave Comercial");

        let (status, auditoria) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/auditoria"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(auditoria["data"]
            .as_array()
            .expect("auditoria")
            .iter()
            .any(|evento| evento["accion"] == "negocio.renombrado"));

        let (status, error) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/negocios/{negocio_id}"),
            json!({ "nombre": "x" }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VALIDACION");
    })
    .await
}

#[tokio::test]
async fn debe_cambiar_y_conservar_el_negocio_activo_de_la_sesion() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let correo_owner = correo();
        let owner = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Dueño".into(),
                correo: correo_owner.clone(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("owner");
        let actor = autorizacion(&owner.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa multi negocio",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor_headers = headers(&actor_pares);
        activar_suscripcion_plataforma(&ctx.app, &actor, &empresa_id).await;

        let (status, segundo) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            json!({
                "codigo": "sucursal",
                "nombre": "Sucursal",
                "vertical_id": "flota",
                "pack_codigo": "pack_flota"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let negocio_id = segundo["data"]["id"].as_str().expect("negocio").to_string();

        let (status, negocios) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/auth/negocios",
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(negocios["data"].as_array().expect("negocios").len(), 2);

        let (status, login) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({ "correo": correo_owner, "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let refresh = login["data"]["refresh_token"]
            .as_str()
            .expect("refresh")
            .to_string();

        let (status, cambiada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/negocio-activo",
            json!({ "negocio_id": negocio_id, "refresh_token": refresh }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(cambiada["data"]["usuario"]["negocio_id"], negocio_id);
        let refresh_negocio = cambiada["data"]["refresh_token"]
            .as_str()
            .expect("refresh negocio")
            .to_string();

        let (status, refrescada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/refresh",
            json!({ "refresh_token": refresh_negocio }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(refrescada["data"]["usuario"]["negocio_id"], negocio_id);

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/negocio-activo",
            json!({
                "negocio_id": Uuid::new_v4().to_string(),
                "refresh_token": refresh_negocio
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    })
    .await
}

#[tokio::test]
async fn debe_aislar_roles_por_negocio_en_rls() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresa_id = Uuid::new_v4();
        let usuario_id = Uuid::new_v4();
        let negocio_a = Uuid::new_v4();
        let negocio_b = Uuid::new_v4();
        let correo = correo();
        sqlx::query(
            "INSERT INTO identity.usuarios (id, nombre, correo, contrasena_hash, rol)
             VALUES ($1, 'RLS', $2, 'x', 'empresario')",
        )
        .bind(usuario_id)
        .bind(&correo)
        .execute(ctx.db.pool())
        .await
        .expect("usuario rls");
        sqlx::query(
            "INSERT INTO identity.empresas
               (id, nombre, slug, vertical_id, pack_codigo, pack_version, creado_por)
             VALUES ($1, 'RLS', $2, 'retail', 'pack_retail', 1, $3)",
        )
        .bind(empresa_id)
        .bind(format!("rls-{}", &Uuid::new_v4().simple().to_string()[..8]))
        .bind(usuario_id)
        .execute(ctx.db.pool())
        .await
        .expect("empresa rls");
        for (id, codigo) in [(negocio_a, "negocio_a"), (negocio_b, "negocio_b")] {
            sqlx::query(
                "INSERT INTO identity.negocios
                   (id, empresa_id, codigo, nombre, vertical_id, pack_codigo,
                    pack_version, creado_por)
                 VALUES ($1, $2, $3, $4, 'retail', 'pack_retail', 1, $5)",
            )
            .bind(id)
            .bind(empresa_id)
            .bind(codigo)
            .bind(format!("Negocio {codigo}"))
            .bind(usuario_id)
            .execute(ctx.db.pool())
            .await
            .expect("negocio rls");
        }
        for (codigo, negocio) in [
            ("transversal", None),
            ("solo_a", Some(negocio_a)),
            ("solo_b", Some(negocio_b)),
        ] {
            sqlx::query(
                "INSERT INTO identity.roles_empresa
                   (empresa_id, codigo, nombre, permisos, negocio_id, creado_por)
                 VALUES ($1, $2, $2, '{}'::jsonb, $3, $4)",
            )
            .bind(empresa_id)
            .bind(codigo)
            .bind(negocio)
            .bind(usuario_id)
            .execute(ctx.db.pool())
            .await
            .expect("rol rls");
        }
        sqlx::query(
            "DO $$ BEGIN
               IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
                 CREATE ROLE authenticated NOLOGIN;
               END IF;
             END $$",
        )
        .execute(ctx.db.pool())
        .await
        .expect("rol authenticated");
        sqlx::query("GRANT USAGE ON SCHEMA identity TO authenticated")
            .execute(ctx.db.pool())
            .await
            .expect("grant schema rls");
        sqlx::query("GRANT SELECT ON identity.roles_empresa TO authenticated")
            .execute(ctx.db.pool())
            .await
            .expect("grant tabla rls");

        for (negocio, esperados) in [
            (Some(negocio_a), 2_i64),
            (Some(negocio_b), 2_i64),
            (None, 3_i64),
        ] {
            let mut tx = ctx.db.pool().begin().await.expect("tx rls");
            let claims = match negocio {
                Some(id) => json!({
                    "rol": "empresario",
                    "tenant_id": empresa_id.to_string(),
                    "negocio_id": id.to_string()
                }),
                None => json!({
                    "rol": "empresario",
                    "tenant_id": empresa_id.to_string()
                }),
            };
            sqlx::query("SELECT set_config('request.jwt.claims', $1, true)")
                .bind(claims.to_string())
                .execute(&mut *tx)
                .await
                .expect("claims rls");
            sqlx::query("SET LOCAL ROLE authenticated")
                .execute(&mut *tx)
                .await
                .expect("rol rls");
            let total: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM identity.roles_empresa")
                .fetch_one(&mut *tx)
                .await
                .expect("consulta rls");
            assert_eq!(total, esperados);
            tx.rollback().await.expect("rollback rls");
        }
    })
    .await
}

#[tokio::test]
async fn debe_generar_exportacion_asincrona_firmada() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario export async".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("export-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa export async",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "moneda": "nio"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("id").to_string();

        let admin = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Admin export async".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "super_admin".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("platform_admin");
        let admin = autorizacion(&admin.id, "super_admin");

        let (status, job) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/exportacion"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let job_id = job["data"]["job_id"].as_str().expect("job_id").to_string();
        assert_eq!(job["data"]["estado"], "pendiente");

        let mut completado = false;
        for _ in 0..60 {
            let (status, estado) = enviar(
                &ctx.app,
                "GET",
                &format!("/api/v2/empresas/{empresa_id}/exportacion/{job_id}"),
                Value::Null,
                &headers(&admin),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
            if estado["data"]["estado"] == "completado" {
                assert!(estado["data"]["sha256"].as_str().is_some());
                assert!(estado["data"]["firma"].as_str().is_some());
                completado = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        assert!(completado, "la exportación no terminó");

        let (status, archivo) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/exportaciones/{job_id}/descarga"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(archivo["formato"], "core-engine.tenant-export.v2");
        assert_eq!(archivo["empresa_id"], empresa_id);
        assert!(archivo["identidad"]["formato"].is_string());
        assert!(archivo["servicios"].is_array());
    })
    .await
}

#[tokio::test]
async fn debe_cobrar_el_plan_para_operar_mas_de_un_negocio() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario plan".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");

        let crear_empresa = |sufijo: &str| {
            json!({
                "nombre": format!("Empresa {sufijo}"),
                "slug": format!("plan-{sufijo}-{}", &Uuid::new_v4().simple().to_string()[..8]),
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "moneda": "nio"
            })
        };

        let (status, primera) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            crear_empresa("uno"),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = primera["data"]["id"].as_str().expect("empresa").to_string();

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            crear_empresa("dos"),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(error["codigo"], "SUSCRIPCION_REQUERIDA");
        assert_eq!(error["detalles"]["precio_cents"], 3500);

        let crear_negocio = json!({
            "codigo": format!("sucursal_{}", &Uuid::new_v4().simple().to_string()[..8]),
            "nombre": "Sucursal",
            "vertical_id": "retail",
            "pack_codigo": "pack_retail",
        });
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            crear_negocio.clone(),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(error["codigo"], "SUSCRIPCION_REQUERIDA");

        let (status, planes) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/plataforma/planes",
            Value::Null,
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(planes["data"]["planes"][0]["codigo"], "empresario_plus");
        assert_eq!(planes["data"]["planes"][0]["precio_cents"], 3500);
        assert_eq!(planes["data"]["planes"][0]["moneda"], "USD");

        let (status, solicitada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/plataforma/suscripciones",
            json!({ "empresa_id": empresa_id }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(solicitada["data"]["estado"], "pendiente");
        let suscripcion_id = solicitada["data"]["id"]
            .as_str()
            .expect("suscripcion")
            .to_string();

        let admin = autorizacion(&Uuid::new_v4().to_string(), "super_admin");
        let (status, confirmada) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/admin/plataforma/suscripciones/{suscripcion_id}/confirmar"),
            json!({ "referencia": "transferencia-001" }),
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(confirmada["data"]["estado"], "activa");
        assert_eq!(confirmada["data"]["referencia"], "transferencia-001");
        assert!(confirmada["data"]["fin_en"].is_string());

        let (status, actual) = enviar(
            &ctx.app,
            "GET",
            "/api/v2/plataforma/suscripciones/me",
            Value::Null,
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actual["data"]["suscripcion"]["vigente"], true);

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            crear_negocio,
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, segunda) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            crear_empresa("dos"),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            segunda["data"]["creado_por"].as_str(),
            Some(empresario.id.as_str())
        );

        let (status, cancelada) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/admin/plataforma/suscripciones/{suscripcion_id}/cancelar"),
            Value::Null,
            &headers(&admin),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cancelada["data"]["estado"], "cancelada");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            crear_empresa("tres"),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(
            error["codigo"],
            "SUSCRIPCION_REQUIERIDA".replace("REQUIERIDA", "REQUERIDA")
        );
    })
    .await
}

#[tokio::test]
async fn debe_exigir_plan_para_exceder_limites_de_tiendas_y_almacenes() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario tiendas".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let empresa = Uuid::new_v4().to_string();
        let mut tx = ctx.db.transaccion().await.expect("tx");
        sqlx::query(
            "INSERT INTO identity.empresas
               (id, nombre, slug, vertical_id, pack_codigo, pack_version, creado_por)
             VALUES ($1::uuid, 'Empresa tiendas', $2, 'retail', 'pack_retail', 1, $3::uuid)",
        )
        .bind(&empresa)
        .bind(format!("tiendas-{}", &empresa[..8]))
        .bind(&empresario.id)
        .execute(&mut *tx)
        .await
        .expect("empresa");
        tx.commit().await.expect("commit");
        let interno = [("x-internal-key", "clave-interna-test")];

        let (status, permitido) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/tiendas/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": 4 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(permitido["permitido"], true);

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/tiendas/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": 5 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(error["codigo"], "SUSCRIPCION_REQUERIDA");
        assert!(error["mensaje"]
            .as_str()
            .expect("mensaje")
            .contains("5 tiendas"));
        assert_eq!(error["detalles"]["plan"], "empresario_plus");
        assert_eq!(error["detalles"]["precio_cents"], 3500);
        assert_eq!(error["detalles"]["moneda"], "USD");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/tiendas/limite",
            json!({ "empresa_id": "no-es-uuid", "cantidad_actual": 5 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VALIDACION");
        assert_eq!(error["detalles"][0]["campo"], "empresa_id");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/tiendas/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": -1 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VALIDACION");
        assert_eq!(error["detalles"][0]["campo"], "cantidad_actual");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/tiendas/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": 5 }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["codigo"], "ACCESO_DENEGADO");

        let (status, permitido) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/almacenes/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": 1 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(permitido["permitido"], true);

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/almacenes/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": 2 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(error["codigo"], "SUSCRIPCION_REQUERIDA");
        assert!(error["mensaje"]
            .as_str()
            .expect("mensaje")
            .contains("2 almacenes"));

        let actor = autorizacion(&empresario.id, "empresario");
        activar_suscripcion_plataforma(&ctx.app, &actor, &empresa).await;
        let (status, permitido) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/almacenes/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": 25 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(permitido["permitido"], true);

        let (status, permitido) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/tiendas/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": 25 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(permitido["permitido"], true);

        sqlx::query(
            "UPDATE identity.suscripciones_plataforma
                SET estado = 'cancelada', fin_en = NOW()
              WHERE usuario_id = $1::uuid",
        )
        .bind(&empresario.id)
        .execute(ctx.db.pool())
        .await
        .expect("cancelar suscripcion");
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/tiendas/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": 5 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(error["codigo"], "SUSCRIPCION_REQUERIDA");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/internal/plataforma/almacenes/limite",
            json!({ "empresa_id": empresa, "cantidad_actual": 2 }),
            &interno,
        )
        .await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(error["codigo"], "SUSCRIPCION_REQUERIDA");
    })
    .await
}

#[tokio::test]
async fn debe_hacer_onboarding_idempotente_y_devolver_token_con_tenant() {
    __core_engine_en_contexto(async {

        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Onboarding".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let clave = format!("onboarding-{}", Uuid::new_v4());
        let slug = format!("onboarding-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let cuerpo = json!({
            "vertical": "retail",
            "pack": "pack_retail",
            "pack_version": 1,
            "empresa": {
                "nombre": "Empresa Onboarding",
                "slug": slug,
                "moneda": "nio",
                "plantilla": "minimal",
                "tema": { "color_primario": "#112233" }
            }
        });
        let mut pares = actor.clone();
        pares.push(("Idempotency-Key", clave.clone()));
        let con_clave = headers(&pares);

        let (status, creado) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/onboarding",
            cuerpo.clone(),
            &con_clave,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creado["data"]["empresa_id"]
            .as_str()
            .expect("empresa_id")
            .to_string();
        let negocio_id = creado["data"]["negocio_id"]
            .as_str()
            .expect("negocio_id")
            .to_string();
        assert_eq!(creado["data"]["estado"], "completado");
        assert_eq!(creado["data"]["slug"], slug);
        assert_eq!(creado["data"]["empresa"]["plantilla"], "minimal");
        assert!(creado["data"]["capacidades"]
            .as_array()
            .expect("capacidades")
            .iter()
            .any(|capacidad| capacidad == "catalogo_items"));

        let token = creado["data"]["access_token"]
            .as_str()
            .expect("access_token");
        let payload = identity_service::auth::verificar_token(
            token,
            &identity_service::jwt_keys::ClavesJwt::solo_legado("secreto-de-prueba"),
        )
        .expect("jwt");
        assert_eq!(payload.rol, "empresario");
        assert_eq!(payload.tenant_id.as_deref(), Some(empresa_id.as_str()));

        let (status, replay) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/onboarding",
            cuerpo.clone(),
            &con_clave,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(replay["data"]["empresa_id"], empresa_id);
        assert_eq!(replay["data"]["negocio_id"], negocio_id);
        let empresas: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM identity.empresas WHERE creado_por = $1::uuid")
                .bind(&empresario.id)
                .fetch_one(ctx.db.pool())
                .await
                .expect("empresas");
        assert_eq!(empresas, 1);

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/onboarding",
            json!({
                "vertical": "retail",
                "pack": "pack_retail",
                "empresa": { "nombre": "Otro nombre", "slug": slug }
            }),
            &con_clave,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(error["codigo"], "IDEMPOTENCIA_CLAVE_REUTILIZADA");

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/onboarding",
            cuerpo.clone(),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "IDEMPOTENCIA_REQUERIDA");

        let (status, estado) = enviar(
            &ctx.app,
            "GET",
            &format!(
                "/api/v2/onboarding/{}",
                creado["data"]["onboarding_id"]
                    .as_str()
                    .expect("onboarding_id")
            ),
            Value::Null,
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(estado["data"]["estado"], "completado");
        assert!(estado["data"]["access_token"].is_string());

        // El primer negocio/empresa ya existe: un segundo onboarding sin plan paga.
        let mut pares2 = actor.clone();
        pares2.push(("Idempotency-Key", format!("onboarding-{}", Uuid::new_v4())));
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/onboarding",
            json!({
                "vertical": "retail",
                "pack": "pack_retail",
                "empresa": { "nombre": "Segunda Empresa", "slug": format!("segunda-{}", &Uuid::new_v4().simple().to_string()[..8]) }
            }),
            &headers(&pares2),
        )
        .await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(error["codigo"], "SUSCRIPCION_REQUERIDA");

        })
        .await
}

#[tokio::test]
async fn debe_rechazar_vertical_no_soportada_en_empresa_y_onboarding() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa no soportada",
                "slug": slug,
                "vertical_id": "farmacia",
                "pack_codigo": "pack_farmacia"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VERTICAL_NO_SOPORTADA");

        let mut pares = actor.clone();
        pares.push(("Idempotency-Key", format!("onboarding-{}", Uuid::new_v4())));
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/onboarding",
            json!({
                "vertical": "belleza",
                "pack": "pack_belleza",
                "empresa": {
                    "nombre": "Empresa onboarding no soportada",
                    "slug": format!("onboarding-{}", &Uuid::new_v4().simple().to_string()[..8])
                }
            }),
            &headers(&pares),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VERTICAL_NO_SOPORTADA");

        // Con una empresa ya creada, la allowlist sigue respondiendo 400 antes que
        // el límite de plan (402 SUSCRIPCION_REQUERIDA).
        let slug_valida = format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, _) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa soportada",
                "slug": slug_valida,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail_ecommerce"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa no soportada 2",
                "slug": format!("empresa-{}", &Uuid::new_v4().simple().to_string()[..8]),
                "vertical_id": "farmacia",
                "pack_codigo": "pack_farmacia"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VERTICAL_NO_SOPORTADA");

        let mut pares2 = actor.clone();
        pares2.push(("Idempotency-Key", format!("onboarding-{}", Uuid::new_v4())));
        let (status, error) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/onboarding",
            json!({
                "vertical": "belleza",
                "pack": "pack_belleza",
                "empresa": {
                    "nombre": "Empresa onboarding no soportada 2",
                    "slug": format!("onboarding-{}", &Uuid::new_v4().simple().to_string()[..8])
                }
            }),
            &headers(&pares2),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "VERTICAL_NO_SOPORTADA");
    })
    .await
}

#[tokio::test]
async fn debe_habilitar_ofertas_y_manifiesto_para_el_cajero_invitado() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario cajero".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("cajero-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa con cajero",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail",
                "pack_version": 1
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{creada}");
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut pares = actor.clone();
        pares.push(("x-tenant", empresa_id.clone()));
        let actor_headers = headers(&pares);

        let (status, negocios) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let negocio_id = negocios["data"][0]["id"]
            .as_str()
            .expect("negocio principal")
            .to_string();

        let (status, roles) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let cajero = roles["data"]
            .as_array()
            .expect("roles")
            .iter()
            .find(|rol| rol["codigo"] == "cajero")
            .expect("rol cajero");
        let rol_id = cajero["id"].as_str().expect("rol id").to_string();
        let acciones = cajero["permisos"]["acciones"]
            .as_array()
            .expect("acciones cajero");
        for permiso in [
            "tiendas.leer",
            "tiendas.ofertas.leer",
            "tiendas.ofertas.gestionar",
        ] {
            assert!(
                acciones.iter().any(|accion| accion == permiso),
                "la plantilla cajero debe incluir {permiso}"
            );
        }

        let correo_cajero = correo();
        let (status, invitacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo_cajero,
                "nombre": "Cajero",
                "rol_empresa_id": rol_id,
                "negocio_id": negocio_id
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{invitacion}");
        let token = invitacion["data"]["url_invitacion"]
            .as_str()
            .expect("url invitacion")
            .rsplit('/')
            .next()
            .expect("token")
            .to_string();
        let (status, aceptada) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{token}/aceptar"),
            json!({ "nombre": "Cajero", "contrasena": "ClaveSegura2026!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{aceptada}");
        let cajero_id = aceptada["data"]["usuario"]["id"]
            .as_str()
            .expect("cajero id")
            .to_string();
        let permisos = aceptada["data"]["usuario"]["permisos"]
            .as_array()
            .expect("permisos sesion");
        for permiso in [
            "tiendas.leer",
            "tiendas.ofertas.leer",
            "tiendas.ofertas.gestionar",
        ] {
            assert!(
                permisos.iter().any(|accion| accion == permiso),
                "la sesión del cajero debe incluir {permiso}"
            );
        }

        let mut cajero_pares = autorizacion(&cajero_id, "operativo");
        cajero_pares.push(("x-tenant", empresa_id.clone()));
        cajero_pares.push(("x-negocio", negocio_id.clone()));
        let (status, manifiesto) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/negocios/{negocio_id}/features"),
            Value::Null,
            &headers(&cajero_pares),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{manifiesto}");
        let features = manifiesto["data"]["features"].as_array().expect("features");
        assert!(features.iter().any(|feature| feature == "catalogo.items"));

        let (status, _) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/features"),
            Value::Null,
            &headers(&cajero_pares),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    })
    .await
}

#[tokio::test]
async fn debe_crear_empresa_logistica_independiente_como_vendedor() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            eprintln!("TEST_DATABASE_URL no definida: se omite");
            return;
        };
        let vendedor = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Vendedor logístico".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "vendedor".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("vendedor");
        let actor = autorizacion(&vendedor.id, "vendedor");
        let slug = format!("rutas-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/logistics/companies",
            json!({
                "nombre": "Rutas del Pacífico",
                "slug": slug
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{creada}");
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        assert_eq!(creada["data"]["slug"], slug);
        assert_eq!(creada["data"]["vertical_id"], "flota");
        assert_eq!(creada["data"]["pack_codigo"], "pack_flota");
        let es_logistica: bool = sqlx::query_scalar(
            "SELECT es_empresa_logistica FROM identity.empresas WHERE id = $1::uuid",
        )
        .bind(&empresa_id)
        .fetch_one(ctx.db.pool())
        .await
        .expect("flag logistica");
        assert!(es_logistica);

        let actualizado = ctx
            .usuarios
            .encontrar_por_id(&vendedor.id)
            .await
            .expect("usuario")
            .expect("existe");
        assert_eq!(actualizado.tenant_id.as_deref(), Some(empresa_id.as_str()));
        assert_eq!(actualizado.rol, "empresario");
        assert_eq!(
            actualizado.logistics_company_id.as_deref(),
            Some(empresa_id.as_str())
        );
        let capacidades: Vec<String> = sqlx::query_scalar(
            "SELECT capacidad_codigo FROM identity.empresa_capacidades
              WHERE empresa_id = $1::uuid AND activo",
        )
        .bind(&empresa_id)
        .fetch_all(ctx.db.pool())
        .await
        .expect("capacidades");
        for requerida in ["operacion_campo", "logistica_rutas", "fulfillment_delivery"] {
            assert!(
                capacidades.iter().any(|capacidad| capacidad == requerida),
                "falta capacidad {requerida} en {capacidades:?}"
            );
        }

        let (status, sesion) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/auth/login",
            json!({
                "correo": actualizado.correo,
                "contrasena": "ClaveSegura2026!"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{sesion}");
        assert_eq!(
            sesion["data"]["usuario"]["logistics_company_id"],
            empresa_id
        );
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_invitaciones_tienda_y_reenviar_personal() {
    __core_engine_en_contexto(async {
        let Some(ctx) = preparar().await else {
            return;
        };
        let empresario = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Empresario".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "empresario".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("empresario");
        let actor = autorizacion(&empresario.id, "empresario");
        let slug = format!("empresa-tienda-{}", &Uuid::new_v4().simple().to_string()[..8]);
        let (status, creada) = enviar(
            &ctx.app,
            "POST",
            "/api/v2/empresas",
            json!({
                "nombre": "Empresa tienda",
                "slug": slug,
                "vertical_id": "retail",
                "pack_codigo": "pack_retail"
            }),
            &headers(&actor),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let empresa_id = creada["data"]["id"].as_str().expect("empresa").to_string();
        let mut actor_pares = actor.clone();
        actor_pares.push(("x-tenant", empresa_id.clone()));
        let actor_headers = headers(&actor_pares);

        let (status, negocios) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/negocios"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let negocio_id = negocios["data"][0]["id"]
            .as_str()
            .expect("negocio principal")
            .to_string();

        // El alta de empresa siembra el rol base vendedor con permisos de tienda.
        let (status, roles) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let rol_vendedor = roles["data"]
            .as_array()
            .expect("roles")
            .iter()
            .find(|rol| rol["codigo"] == "vendedor")
            .expect("rol base vendedor");
        assert!(rol_vendedor["permisos"]["acciones"]
            .as_array()
            .expect("permisos vendedor")
            .iter()
            .any(|accion| accion == "tiendas.gestionar"));
        let rol_vendedor_id = rol_vendedor["id"].as_str().expect("rol vendedor id");
        let (status, protegido) = enviar(
            &ctx.app,
            "PATCH",
            &format!("/api/v2/empresas/{empresa_id}/roles/{rol_vendedor_id}"),
            json!({ "activo": false }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(protegido["codigo"], "ROL_PROTEGIDO");

        // Enlace compartible para crear tienda.
        let (status, enlace) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/tienda"),
            json!({ "negocio_id": negocio_id }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{enlace}");
        let invitacion_tienda_id = enlace["data"]["id"]
            .as_str()
            .expect("id enlace tienda")
            .to_string();
        let url_tienda = enlace["data"]["url_invitacion"]
            .as_str()
            .expect("url tienda")
            .to_string();
        assert!(url_tienda.contains("/crear-tienda/"));
        let token_tienda = url_tienda
            .rsplit('/')
            .next()
            .expect("token tienda")
            .to_string();

        let (status, listado) = enviar(
            &ctx.app,
            "GET",
            &format!(
                "/api/v2/empresas/{empresa_id}/invitaciones/tienda?negocio_id={negocio_id}"
            ),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listado["data"].as_array().expect("lista").len(), 1);
        assert_eq!(listado["data"][0]["url_invitacion"], url_tienda);

        let (status, publica) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/incorporaciones/tienda/{token_tienda}"),
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(publica["data"]["valida"], true);
        assert_eq!(publica["data"]["empresa_nombre"], "Empresa tienda");

        let correo_nuevo = correo();
        let (status, sesion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/tienda/{token_tienda}/aceptar"),
            json!({
                "correo": correo_nuevo,
                "nombre": "Vendedor Nuevo",
                "contrasena": "ClaveSegura2026!"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{sesion}");
        assert_eq!(sesion["data"]["usuario"]["rol"], "vendedor");
        assert_eq!(sesion["data"]["usuario"]["tenant_id"], empresa_id);
        assert_eq!(sesion["data"]["usuario"]["negocio_id"], negocio_id);
        assert!(sesion["data"]["usuario"]["rol_empresa_id"].is_string());
        assert!(sesion["data"]["usuario"]["permisos"]
            .as_array()
            .is_some_and(|permisos| permisos.iter().any(|p| p == "tiendas.gestionar")));
        assert!(sesion["data"]["usuario"]["tienda_id"].is_null());

        // El mismo enlace es reutilizable para otra persona y el mismo correo
        // no puede duplicarse.
        let (status, duplicado) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/tienda/{token_tienda}/aceptar"),
            json!({
                "correo": correo_nuevo,
                "nombre": "Vendedor Nuevo",
                "contrasena": "ClaveSegura2026!"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(duplicado["codigo"], "CORREO_YA_REGISTRADO");

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/tienda/{token_tienda}/aceptar"),
            json!({
                "correo": correo(),
                "nombre": "Vendedor Dos",
                "contrasena": "ClaveSegura2026!"
            }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);

        let (status, _) = enviar(
            &ctx.app,
            "POST",
            &format!(
                "/api/v2/empresas/{empresa_id}/invitaciones/tienda/{invitacion_tienda_id}/revocar"
            ),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, revocada) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/incorporaciones/tienda/{token_tienda}"),
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::GONE);
        assert_eq!(revocada["codigo"], "INVITACION_NO_VALIDA");

        // Invitación personal: canal persistido, reenvío y aceptar-existente.
        let (status, rol) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/roles"),
            json!({
                "codigo": "operador_tienda",
                "nombre": "Operador de tienda",
                "permisos": {"acciones": ["catalogo.leer", "ordenes.leer"]},
                "negocio_id": negocio_id
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let rol_id = rol["data"]["id"].as_str().expect("rol").to_string();

        let existente = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Cuenta Existente".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "comprador".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("usuario existente");
        let (status, invitacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": existente.correo,
                "rol_empresa_id": rol_id,
                "negocio_id": negocio_id,
                "canal": "whatsapp",
                "whatsapp_phone": "50588881234"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{invitacion}");
        assert_eq!(invitacion["data"]["canal"], "whatsapp");
        assert_eq!(invitacion["data"]["whatsapp_phone"], "50588881234");
        let invitacion_personal_id = invitacion["data"]["id"]
            .as_str()
            .expect("id invitacion personal")
            .to_string();
        let (status, listado_personal) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(listado_personal["data"]
            .as_array()
            .expect("lista personal")
            .iter()
            .any(|item| item["id"] == invitacion_personal_id
                && item["canal"] == "whatsapp"
                && item["whatsapp_phone"] == "50588881234"));

        let (status, reenviada) = enviar(
            &ctx.app,
            "POST",
            &format!(
                "/api/v2/empresas/{empresa_id}/invitaciones/personal/{invitacion_personal_id}/reenviar"
            ),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{reenviada}");
        assert_eq!(reenviada["data"]["canal"], "whatsapp");
        assert_eq!(reenviada["data"]["whatsapp_phone"], "50588881234");
        let token_personal = reenviada["data"]["url_invitacion"]
            .as_str()
            .expect("url personal reenviada")
            .rsplit('/')
            .next()
            .expect("token personal")
            .to_string();

        let (status, otra_invitacion) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/personal"),
            json!({
                "correo": correo(),
                "rol_empresa_id": rol_id,
                "negocio_id": negocio_id,
                "canal": "email"
            }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{otra_invitacion}");
        let otro_token = otra_invitacion["data"]["url_invitacion"]
            .as_str()
            .expect("url otra invitacion")
            .rsplit('/')
            .next()
            .expect("token otra invitacion")
            .to_string();
        let (status, corta) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{otro_token}/aceptar"),
            json!({ "nombre": "Persona Nueva", "contrasena": "Corta1!" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(corta["codigo"], "VALIDACION");
        let (status, debil) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{otro_token}/aceptar"),
            json!({ "nombre": "Persona Nueva", "contrasena": "aaaaaaaaaaaa" }),
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(debil["codigo"], "CONTRASENA_DEBIL");

        let existente_headers = [
            ("x-user-id", existente.id.clone()),
            ("x-user-rol", "comprador".to_string()),
            ("x-user-email", existente.correo.clone()),
        ];
        let (status, sesion_existente) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/{token_personal}/aceptar-existente"),
            Value::Null,
            &headers(&existente_headers),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{sesion_existente}");
        assert_eq!(sesion_existente["data"]["usuario"]["tenant_id"], empresa_id);
        assert_eq!(
            sesion_existente["data"]["usuario"]["rol_empresa_id"],
            rol_id
        );

        // El token anterior al reenvío ya no es válido.
        let (status, anterior) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/incorporaciones/{}", {
                invitacion["data"]["url_invitacion"]
                    .as_str()
                    .expect("url original")
                    .rsplit('/')
                    .next()
                    .expect("token original")
            }),
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::GONE);
        assert_eq!(anterior["codigo"], "INVITACION_NO_VALIDA");

        // Enlace de tienda aceptado por una cuenta existente: asigna el rol
        // base de vendedor en la empresa y el negocio del enlace.
        let existente_tienda = ctx
            .usuarios
            .crear(CrearUsuario {
                nombre: "Cuenta Tienda".into(),
                correo: correo(),
                contrasena: "ClaveSegura2026!".into(),
                rol: "comprador".into(),
                tenant_id: None,
                personal_id: None,
            })
            .await
            .expect("usuario existente tienda");
        let (status, enlace_existente) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/tienda"),
            json!({ "negocio_id": negocio_id }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{enlace_existente}");
        let token_existente = enlace_existente["data"]["url_invitacion"]
            .as_str()
            .expect("url enlace existente")
            .rsplit('/')
            .next()
            .expect("token enlace existente")
            .to_string();
        let headers_existente = [
            ("x-user-id", existente_tienda.id.clone()),
            ("x-user-rol", "comprador".to_string()),
            ("x-user-email", existente_tienda.correo.clone()),
        ];
        let (status, sesion_tienda) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/incorporaciones/tienda/{token_existente}/aceptar-existente"),
            Value::Null,
            &headers(&headers_existente),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{sesion_tienda}");
        assert_eq!(sesion_tienda["data"]["usuario"]["rol"], "vendedor");
        assert_eq!(sesion_tienda["data"]["usuario"]["tenant_id"], empresa_id);
        assert_eq!(sesion_tienda["data"]["usuario"]["negocio_id"], negocio_id);
        assert!(sesion_tienda["data"]["usuario"]["rol_empresa_id"].is_string());
        assert!(sesion_tienda["data"]["usuario"]["permisos"]
            .as_array()
            .is_some_and(|permisos| permisos.iter().any(|p| p == "tiendas.gestionar")));

        // Regenerar el enlace revoca el anterior y deja un único activo.
        let (status, ultimo_enlace) = enviar(
            &ctx.app,
            "POST",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/tienda"),
            json!({ "negocio_id": negocio_id }),
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{ultimo_enlace}");
        let (status, anterior) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/incorporaciones/tienda/{token_existente}"),
            Value::Null,
            &[],
        )
        .await;
        assert_eq!(status, StatusCode::GONE);
        assert_eq!(anterior["codigo"], "INVITACION_NO_VALIDA");
        let (status, vigentes) = enviar(
            &ctx.app,
            "GET",
            &format!("/api/v2/empresas/{empresa_id}/invitaciones/tienda?negocio_id={negocio_id}"),
            Value::Null,
            &actor_headers,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let vigentes = vigentes["data"].as_array().expect("enlaces vigentes");
        assert_eq!(vigentes.len(), 1);
        assert_eq!(vigentes[0]["id"], ultimo_enlace["data"]["id"]);
    })
    .await
}

fn __core_engine_contexto_pruebas() -> identity_service::logs::ContextoCorrelacion {
    identity_service::logs::ContextoCorrelacion {
        request_id: "pruebas".to_string(),
        servicio: "pruebas".to_string(),
        usuario_id: Some("00000000-0000-0000-0000-000000000000".to_string()),
        rol: Some("super_admin".to_string()),
        tenant_id: None,
        negocio_id: None,
    }
}

async fn __core_engine_en_contexto<F, T>(futuro: F) -> T
where
    F: std::future::Future<Output = T>,
{
    identity_service::logs::ejecutar_con_contexto(__core_engine_contexto_pruebas(), futuro).await
}
