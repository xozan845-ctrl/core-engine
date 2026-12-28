// Soporte compartido para pruebas HTTP de aislamiento multi-tenant con RLS.
//
// Provisiona el esquema completo (init + 99_rls + 99z_hardening + migraciones)
// en TEST_DATABASE_URL, crea un rol de login NOSUPERUSER/NOBYPASSRLS con
// privilegios sobre las tablas de aplicación y devuelve la URL de ese rol.
// Las pruebas emiten JWT HS256 de dos tenants, verifican su firma y traducen
// los claims a las cabeceras que inyectaría el API Gateway.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use hmac::{Hmac, KeyInit, Mac};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use sha2::Sha256;
use std::path::{Path, PathBuf};
use tower::ServiceExt;

const APP_SCHEMAS: [&str; 16] = [
    "identity",
    "stores",
    "orders",
    "catalog",
    "item",
    "inventory",
    "pricing",
    "commissions",
    "finance",
    "logistics",
    "scheduling",
    "field",
    "notifications",
    "storage",
    "analytics",
    "intelligence",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("raiz del repositorio")
}

fn sql_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("directorio {}: {error}", dir.display()))
        .filter_map(|entrada| entrada.ok().map(|entrada| entrada.path()))
        .filter(|ruta| ruta.extension().is_some_and(|ext| ext == "sql"))
        .collect();
    files.sort();
    files
}

async fn ejecutar_sql_robusto(pool: &sqlx::PgPool, sql: &str, contexto: &str) {
    let mut ultimo = None;
    for intento in 0..6 {
        let mut conn = pool.acquire().await.expect("conexion de pruebas");
        match sqlx::raw_sql(sql).execute(&mut *conn).await {
            Ok(_) => return,
            Err(error) => {
                // Si el script abrió una transacción y falló, limpiarla antes
                // de reintentar o devolver la conexión al pool.
                let _ = sqlx::query("ROLLBACK").execute(&mut *conn).await;
                let transitorio = error.to_string().contains("tuple concurrently updated")
                    || error.to_string().contains("deadlock detected");
                if transitorio && intento < 5 {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        100 * (intento as u64 + 1),
                    ))
                    .await;
                    ultimo = Some(error);
                    continue;
                }
                panic!("{contexto}: {error}");
            }
        }
    }
    panic!("{contexto}: {:?}", ultimo);
}

async fn ejecutar_archivo(pool: &sqlx::PgPool, archivo: &Path) {
    let sql = std::fs::read_to_string(archivo)
        .unwrap_or_else(|error| panic!("leer {}: {error}", archivo.display()));
    let sql = sql.trim_start_matches('\u{feff}');
    // El cluster de pruebas local puede compartirse entre servicios; el
    // `ALTER ROLE` global de core_engine_app no es necesario para el rol
    // restringido propio de cada test y evita contención de catálogo.
    let sql = sql.replace(
        "EXECUTE 'ALTER ROLE core_engine_app NOSUPERUSER NOBYPASSRLS';",
        "NULL;",
    );
    ejecutar_sql_robusto(pool, &sql, &format!("aplicar {}", archivo.display())).await;
}

fn url_con_credenciales(base: &str, usuario: &str, password: &str, db: &str) -> String {
    let Some((esquema, resto)) = base.split_once("://") else {
        panic!("TEST_DATABASE_URL invalida");
    };
    let host = resto.rsplit_once('@').map_or(resto, |(_, host)| host);
    let host = host.split('/').next().unwrap_or(host);
    format!("{esquema}://{usuario}:{password}@{host}/{db}")
}

fn url_con_base(base: &str, db: &str) -> String {
    let Some((esquema, resto)) = base.split_once("://") else {
        panic!("TEST_DATABASE_URL invalida");
    };
    let host = resto.split('/').next().unwrap_or(resto);
    format!("{esquema}://{host}/{db}")
}

/// Provisiona un esquema completo y aislado en una base de datos propia del
/// test (para no interferir con las fixtures de otros tests del servicio).
/// Devuelve `(url_owner_de_la_base, url_rol_restringido)`.
pub async fn preparar_rls(url: &str, rol: &str, password: &str) -> (String, String) {
    let db_prueba = format!("rls_ep_{rol}");
    let admin = sqlx::PgPool::connect(url)
        .await
        .expect("conectar admin de pruebas");
    sqlx::query(&format!("DROP DATABASE IF EXISTS {db_prueba} WITH (FORCE)"))
        .execute(&admin)
        .await
        .expect("eliminar base de pruebas RLS previa");
    sqlx::query(&format!("CREATE DATABASE {db_prueba}"))
        .execute(&admin)
        .await
        .expect("crear base de pruebas RLS");
    admin.close().await;
    let owner_url = url_con_base(url, &db_prueba);
    let pool = sqlx::PgPool::connect(&owner_url)
        .await
        .expect("conectar owner de la base de pruebas");
    let schemas = APP_SCHEMAS
        .iter()
        .map(|schema| format!("DROP SCHEMA IF EXISTS {schema} CASCADE;"))
        .collect::<Vec<_>>()
        .join("\n");
    sqlx::raw_sql(&format!("{schemas}\nDROP SCHEMA IF EXISTS auth CASCADE;"))
        .execute(&pool)
        .await
        .expect("limpiar esquemas de pruebas");

    let root = repo_root();
    let init_dir = root.join("infra/db/init");
    for archivo in sql_files(&init_dir) {
        ejecutar_archivo(&pool, &archivo).await;
    }
    let supabase = root.join("infra/db/supabase");
    ejecutar_archivo(&pool, &supabase.join("99_rls.sql")).await;
    ejecutar_archivo(&pool, &supabase.join("99z_rls_hardening.sql")).await;
    for archivo in sql_files(&supabase.join("migrations")) {
        ejecutar_archivo(&pool, &archivo).await;
    }
    // Reaplicar el endurecimiento tras las migraciones, como hace `apply.sh`.
    ejecutar_archivo(&pool, &supabase.join("99z_rls_hardening.sql")).await;

    let existe: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1)")
            .bind(rol)
            .fetch_one(&pool)
            .await
            .expect("consultar rol");
    if existe {
        sqlx::raw_sql(&format!(
            "ALTER ROLE {rol} LOGIN PASSWORD '{password}' NOSUPERUSER NOBYPASSRLS;"
        ))
        .execute(&pool)
        .await
        .expect("actualizar rol de prueba");
    } else {
        sqlx::raw_sql(&format!(
            "CREATE ROLE {rol} LOGIN PASSWORD '{password}' NOSUPERUSER NOBYPASSRLS;"
        ))
        .execute(&pool)
        .await
        .expect("crear rol de prueba");
    }
    ejecutar_sql_robusto(
        &pool,
        &format!(
            "GRANT authenticated TO {rol};
             GRANT USAGE ON SCHEMA auth TO {rol};
             GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA auth TO {rol};"
        ),
        "grants base del rol de prueba",
    )
    .await;
    for schema in APP_SCHEMAS {
        let existe_esquema: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM information_schema.schemata WHERE schema_name = $1)",
        )
        .bind(schema)
        .fetch_one(&pool)
        .await
        .expect("consultar esquema");
        if !existe_esquema {
            continue;
        }
        ejecutar_sql_robusto(
            &pool,
            &format!(
                "GRANT USAGE ON SCHEMA {schema} TO {rol};
                 GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {schema} TO {rol};
                 GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA {schema} TO {rol};
                 GRANT EXECUTE ON ALL FUNCTIONS IN SCHEMA {schema} TO {rol};"
            ),
            &format!("grants en {schema}"),
        )
        .await;
    }
    pool.close().await;
    (
        owner_url,
        url_con_credenciales(url, rol, password, &db_prueba),
    )
}

fn b64url(bytes: &[u8]) -> String {
    const TABLA: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut salida = String::new();
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        salida.push(TABLA[((triple >> 18) & 0x3f) as usize] as char);
        salida.push(TABLA[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            salida.push(TABLA[((triple >> 6) & 0x3f) as usize] as char);
        }
        if chunk.len() > 2 {
            salida.push(TABLA[(triple & 0x3f) as usize] as char);
        }
    }
    salida
}

fn b64url_decode(texto: &str) -> Vec<u8> {
    let valor = |c: u8| -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'-' => Some(62),
            b'_' => Some(63),
            _ => None,
        }
    };
    let mut bits: u32 = 0;
    let mut cantidad = 0u32;
    let mut salida = Vec::new();
    for byte in texto.as_bytes() {
        if let Some(v) = valor(*byte) {
            bits = (bits << 6) | v as u32;
            cantidad += 6;
            if cantidad >= 8 {
                cantidad -= 8;
                salida.push(((bits >> cantidad) & 0xff) as u8);
            }
        }
    }
    salida
}

fn hmac_sha256(secreto: &str, datos: &[u8]) -> [u8; 32] {
    let mut mac = Hmac::<Sha256>::new_from_slice(secreto.as_bytes()).expect("hmac sha256");
    mac.update(datos);
    let resultado = mac.finalize().into_bytes();
    let mut salida = [0u8; 32];
    salida.copy_from_slice(&resultado);
    salida
}

/// Firma un JWT HS256 con los claims indicados.
pub fn firmar_jwt(secreto: &str, claims: &Value) -> String {
    let header = b64url(json!({"alg": "HS256", "typ": "JWT"}).to_string().as_bytes());
    let payload = b64url(claims.to_string().as_bytes());
    let firma = b64url(&hmac_sha256(secreto, format!("{header}.{payload}").as_bytes()));
    format!("{header}.{payload}.{firma}")
}

/// Verifica la firma y decodifica los claims de un JWT HS256.
pub fn verificar_jwt(secreto: &str, token: &str) -> Value {
    let partes: Vec<&str> = token.split('.').collect();
    assert_eq!(partes.len(), 3, "JWT con tres segmentos");
    let esperada = b64url(&hmac_sha256(
        secreto,
        format!("{}.{}", partes[0], partes[1]).as_bytes(),
    ));
    assert_eq!(partes[2], esperada, "firma JWT invalida");
    let payload = b64url_decode(partes[1]);
    serde_json::from_slice(&payload).expect("claims JSON")
}

/// Cabeceras de identidad que el gateway inyecta a partir de un JWT válido.
pub fn cabeceras_desde_jwt(secreto: &str, token: &str) -> Vec<(String, String)> {
    let claims = verificar_jwt(secreto, token);
    let mut headers = Vec::new();
    let campo = |clave: &str| {
        claims
            .get(clave)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    headers.push(("authorization".to_string(), format!("Bearer {token}")));
    if let Some(sub) = campo("sub") {
        headers.push(("x-user-id".to_string(), sub));
    }
    if let Some(rol) = campo("rol") {
        headers.push(("x-user-rol".to_string(), rol));
    }
    if let Some(email) = campo("email") {
        headers.push(("x-user-email".to_string(), email));
    }
    if let Some(tenant) = campo("tenant_id") {
        headers.push(("x-tenant".to_string(), tenant));
    }
    if let Some(negocio) = campo("negocio_id") {
        headers.push(("x-negocio".to_string(), negocio));
    }
    if let Some(rol_empresa) = campo("rol_empresa_id") {
        headers.push(("x-user-rol-empresa".to_string(), rol_empresa));
    }
    if let Some(tienda) = campo("tienda_id") {
        headers.push(("x-user-tienda".to_string(), tienda));
    }
    headers
}

/// Ejecuta una petición HTTP contra el router del servicio y devuelve
/// `(status, cuerpo_json)`.
pub async fn pedir(
    router: &axum::Router,
    metodo: &str,
    ruta: &str,
    headers: &[(String, String)],
    cuerpo: Option<Value>,
) -> (StatusCode, Value) {
    let mut constructor = Request::builder().method(metodo).uri(ruta);
    if cuerpo.is_some() {
        constructor = constructor.header("content-type", "application/json");
    }
    for (clave, valor) in headers {
        constructor = constructor.header(clave.as_str(), valor.as_str());
    }
    let body = cuerpo
        .map(|valor| Body::from(valor.to_string()))
        .unwrap_or_else(Body::empty);
    let response = router
        .clone()
        .oneshot(constructor.body(body).expect("request"))
        .await
        .expect("response");
    let status = response.status();
    let bytes = response
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    let valor = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            Value::String(String::from_utf8_lossy(&bytes).into_owned())
        })
    };
    (status, valor)
}
