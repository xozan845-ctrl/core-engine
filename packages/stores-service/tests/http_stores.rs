//! Pruebas HTTP completas del router (envelope, guardas y rutas internas).

mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use common::*;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use stores_service::auth::CapacidadActiva;
use stores_service::clients::Suscripciones;
use stores_service::config::Config;
use stores_service::errors::ApiError;
use stores_service::http::{build_router, estado_de_prueba};
use stores_service::metrics::Metrics;
use stores_service::ofertas::Ofertas;
use stores_service::state::AppState;
use stores_service::tiendas::Tiendas;
use tokio::sync::Mutex;
use tower::ServiceExt;

static DB_LOCK: Mutex<()> = Mutex::const_new(());

fn estado_completo(db: Arc<stores_service::db::Db>) -> AppState {
    estado_completo_con(db, suscripciones_ok())
}

fn estado_completo_con(
    db: Arc<stores_service::db::Db>,
    suscripciones: Arc<dyn Suscripciones>,
) -> AppState {
    let config = Config::from_pairs([
        ("SERVICIO", "stores-service"),
        ("INTERNAL_API_KEY_STORES", "secreta"),
    ])
    .expect("config");
    let temas = temas(None, json!({}), None, json!({}));
    let storage = storage_vacio();
    let catalogo = catalogo("1000.00", Some(5), true);
    let tiendas = Arc::new(Tiendas::nueva(
        Arc::clone(&db),
        Arc::clone(&temas),
        Arc::clone(&storage),
        suscripciones,
    ));
    let ofertas = Arc::new(Ofertas::nueva(Arc::clone(&db), Arc::clone(&catalogo)));
    AppState::con_dependencias(
        config,
        Arc::new(Metrics::nueva("stores-service")),
        capacidades_ok(),
        temas,
        storage,
        catalogo,
        Arc::new(stores_service::clients::OrdenesSinConexion),
        Arc::clone(&db),
        tiendas,
        ofertas,
    )
}

fn estado_con_storage(
    db: Arc<stores_service::db::Db>,
    storage: Arc<dyn stores_service::clients::ObjetosStorage>,
) -> AppState {
    let config = Config::from_pairs([
        ("SERVICIO", "stores-service"),
        ("INTERNAL_API_KEY_STORES", "secreta"),
    ])
    .expect("config");
    let temas = temas(None, json!({}), None, json!({}));
    let catalogo = catalogo("1000.00", Some(5), true);
    let tiendas = Arc::new(Tiendas::nueva(
        Arc::clone(&db),
        Arc::clone(&temas),
        Arc::clone(&storage),
        suscripciones_ok(),
    ));
    let ofertas = Arc::new(Ofertas::nueva(Arc::clone(&db), Arc::clone(&catalogo)));
    AppState::con_dependencias(
        config,
        Arc::new(Metrics::nueva("stores-service")),
        capacidades_ok(),
        temas,
        storage,
        catalogo,
        Arc::new(stores_service::clients::OrdenesSinConexion),
        db,
        tiendas,
        ofertas,
    )
}

struct OrdenesFijo(bool);

#[async_trait::async_trait]
impl stores_service::clients::Ordenes for OrdenesFijo {
    async fn compra_verificada(
        &self,
        _order_id: &str,
        _comprador_id: &str,
        _item_id: &str,
    ) -> bool {
        self.0
    }
}

fn estado_completo_verificado(db: Arc<stores_service::db::Db>, orden_valida: bool) -> AppState {
    let config = Config::from_pairs([
        ("SERVICIO", "stores-service"),
        ("INTERNAL_API_KEY_STORES", "secreta"),
    ])
    .expect("config");
    let temas = temas(None, json!({}), None, json!({}));
    let storage = storage_vacio();
    let catalogo = catalogo("1000.00", Some(5), true);
    let tiendas = Arc::new(Tiendas::nueva(
        Arc::clone(&db),
        Arc::clone(&temas),
        Arc::clone(&storage),
        suscripciones_ok(),
    ));
    let ofertas = Arc::new(Ofertas::nueva(Arc::clone(&db), Arc::clone(&catalogo)));
    let capacidades: Arc<dyn stores_service::auth::Capacidades> = Arc::new(CapacidadesFijas(vec![
        CapacidadActiva {
            empresa_id: EMPRESA.to_string(),
            capacidad_codigo: "catalogo_items".to_string(),
            activo: true,
        },
        CapacidadActiva {
            empresa_id: EMPRESA.to_string(),
            capacidad_codigo: "resenas_verificadas".to_string(),
            activo: true,
        },
    ]));
    AppState::con_dependencias(
        config,
        Arc::new(Metrics::nueva("stores-service")),
        capacidades,
        temas,
        storage,
        catalogo,
        Arc::new(OrdenesFijo(orden_valida)),
        Arc::clone(&db),
        tiendas,
        ofertas,
    )
}

async fn enviar(
    app: &axum::Router,
    metodo: &str,
    ruta: &str,
    cabeceras: &[(&str, &str)],
    cuerpo: Option<Value>,
) -> (StatusCode, Value, Option<String>) {
    let mut constructor = Request::builder().method(metodo).uri(ruta);
    for (clave, valor) in cabeceras {
        constructor = constructor.header(*clave, *valor);
    }
    let cuerpo = match cuerpo {
        Some(valor) => Body::from(valor.to_string()),
        None => Body::empty(),
    };
    let respuesta = app
        .clone()
        .oneshot(constructor.body(cuerpo).expect("request"))
        .await
        .expect("response");
    let status = respuesta.status();
    let location = respuesta
        .headers()
        .get("location")
        .and_then(|valor| valor.to_str().ok())
        .map(str::to_string);
    let bytes = respuesta
        .into_body()
        .collect()
        .await
        .expect("cuerpo")
        .to_bytes();
    let valor = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, valor, location)
}

#[tokio::test]
async fn debe_exigir_contexto_validacion_y_clave_interna() {
    __core_engine_en_contexto(async {
        let app = build_router(estado_de_prueba(
            Config::from_pairs([
                ("SERVICIO", "stores-service"),
                ("INTERNAL_API_KEY_STORES", "secreta"),
            ])
            .expect("config"),
        ));

        let (status, valor, _) =
            enviar(&app, "GET", "/api/v2/vendedores/me/tienda", &[], None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(valor["codigo"], "NO_AUTORIZADO");

        let (status, valor, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/tienda",
            &[
                ("x-user-id", USUARIO),
                ("x-user-rol", "empresario"),
                ("x-tenant", EMPRESA),
            ],
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(valor["codigo"], "VALIDACION");
        assert_eq!(valor["detalles"][0]["campo"], "nombre");

        let (status, valor, _) = enviar(&app, "GET", "/internal/tiendas", &[], None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(valor["codigo"], "ACCESO_DENEGADO");

        let (status, valor, _) =
            enviar(&app, "GET", "/api/v2/tiendas/desconocida", &[], None).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(valor["codigo"], "ERROR_INTERNO");
    })
    .await
}

#[tokio::test]
async fn debe_recorrer_el_flujo_de_tienda_y_oferta_por_http() {
    __core_engine_en_contexto(async {
        let url = url().expect("TEST_DATABASE_URL");
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let app = build_router(estado_completo(db().await));
        let vendedor = [
            ("x-user-id", USUARIO),
            ("x-user-rol", "vendedor"),
            ("x-tenant", EMPRESA),
        ];

        let (status, valor, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/tienda",
            &vendedor,
            Some(json!({"nombre": "Mi Tienda", "slug": "mi-tienda"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(valor["data"]["slug"], "mi-tienda");
        assert_eq!(valor["meta"]["statusCode"], 201);
        let tienda_id = valor["data"]["id"].as_str().expect("id").to_string();

        let (status, valor, _) =
            enviar(&app, "GET", "/api/v2/vendedores/me/tienda", &vendedor, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(valor["data"]["id"], tienda_id);

        let (status, valor, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/productos",
            &vendedor,
            Some(json!({
                "tienda_id": tienda_id,
                "item_id": ITEM,
                "precio_venta": "1150.00",
                "moneda": "nio"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(valor["data"]["precio_base"], "1000.00");
        assert_eq!(valor["data"]["precio_venta"], "1150.00");
        let oferta_id = valor["data"]["id"].as_str().expect("oferta").to_string();

        let (status, valor, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/vendedores/productos/{oferta_id}"),
            &vendedor,
            Some(json!({"precio_venta": "1200.00"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(valor["data"]["precio_venta"], "1200.00");

        let (status, valor, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/tiendas/{tienda_id}/slug"),
            &vendedor,
            Some(json!({"slug": "mi-tienda-nueva"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(valor["data"]["slug"], "mi-tienda-nueva");

        let (status, valor, location) =
            enviar(&app, "GET", "/api/v2/tiendas/mi-tienda", &[], None).await;
        assert_eq!(status, StatusCode::MOVED_PERMANENTLY);
        assert_eq!(location.as_deref(), Some("/api/v2/tiendas/mi-tienda-nueva"));
        assert!(valor.get("meta").is_none());
        assert_eq!(valor["tienda"]["slug"], "mi-tienda-nueva");

        let (status, valor, _) =
            enviar(&app, "GET", "/api/v2/tiendas/mi-tienda-nueva", &[], None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(valor["data"]["tienda"]["slug"], "mi-tienda-nueva");
        assert_eq!(
            valor["data"]["ofertas"].as_array().expect("ofertas").len(),
            1
        );
        assert!(valor["data"]["ofertas"][0].get("margen").is_none());

        let (status, valor, _) = enviar(
            &app,
            "GET",
            &format!("/internal/tiendas/{tienda_id}"),
            &[("x-internal-key", "secreta")],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(valor["id"], tienda_id);
        assert!(valor.get("meta").is_none());

        let (status, valor, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/tienda",
            &[
                ("x-user-id", USUARIO),
                ("x-user-rol", "empresario"),
                ("x-tenant", EMPRESA),
            ],
            Some(json!({"nombre": "Tienda Libre", "slug": "libre"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let libre_id = valor["data"]["id"].as_str().expect("libre").to_string();

        let (status, valor, _) = enviar(
            &app,
            "POST",
            &format!("/internal/tiendas/{libre_id}/asignar-vendedor"),
            &[("x-internal-key", "secreta")],
            Some(json!({"usuario_id": OTRO_USUARIO})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(valor["ok"], true);
    })
    .await
}

#[tokio::test]
async fn debe_actualizar_datos_y_contacto_publico_de_la_tienda() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let app = build_router(estado_completo(db().await));
        let vendedor = [
            ("x-user-id", USUARIO),
            ("x-user-rol", "vendedor"),
            ("x-tenant", EMPRESA),
        ];

        let (status, creada, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/tienda",
            &vendedor,
            Some(json!({"nombre": "Mi Tienda", "slug": "mi-tienda", "descripcion": "Inicial"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let tienda_id = creada["data"]["id"].as_str().expect("id").to_string();

        let (status, actualizada, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/tiendas/{tienda_id}"),
            &vendedor,
            Some(json!({
                "nombre": "  Mi Tienda Nueva  ",
                "descripcion": "  Descripción pública  ",
                "correo_contacto": "  hola@tienda.test  ",
                "telefono": "  +505 8888-0000  ",
                "direccion": "  Calle 1 #100  ",
                "ciudad": "  Managua  ",
                "departamento": "  Managua  ",
                "pais": "  Nicaragua  ",
                "latitud": 12.1364,
                "longitud": -86.2514
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizada["data"]["nombre"], "Mi Tienda Nueva");
        assert_eq!(actualizada["data"]["descripcion"], "Descripción pública");
        assert_eq!(actualizada["data"]["correo_contacto"], "hola@tienda.test");
        assert_eq!(actualizada["data"]["telefono"], "+505 8888-0000");
        assert_eq!(actualizada["data"]["direccion"], "Calle 1 #100");
        assert_eq!(actualizada["data"]["ciudad"], "Managua");
        assert_eq!(actualizada["data"]["departamento"], "Managua");
        assert_eq!(actualizada["data"]["pais"], "Nicaragua");
        assert_eq!(actualizada["data"]["latitud"], 12.1364);
        assert_eq!(actualizada["data"]["longitud"], -86.2514);

        let (status, publica, _) =
            enviar(&app, "GET", "/api/v2/tiendas/mi-tienda", &[], None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(publica["data"]["tienda"]["nombre"], "Mi Tienda Nueva");
        assert_eq!(
            publica["data"]["tienda"]["descripcion"],
            "Descripción pública"
        );
        assert_eq!(
            publica["data"]["tienda"]["correo_contacto"],
            "hola@tienda.test"
        );
        assert_eq!(publica["data"]["tienda"]["telefono"], "+505 8888-0000");
        assert_eq!(publica["data"]["tienda"]["direccion"], "Calle 1 #100");
        assert_eq!(publica["data"]["tienda"]["ciudad"], "Managua");
        assert_eq!(publica["data"]["tienda"]["departamento"], "Managua");
        assert_eq!(publica["data"]["tienda"]["pais"], "Nicaragua");
        assert_eq!(publica["data"]["tienda"]["latitud"], 12.1364);
        assert_eq!(publica["data"]["tienda"]["longitud"], -86.2514);

        let (status, limpiada, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/tiendas/{tienda_id}"),
            &vendedor,
            Some(json!({
                "telefono": "",
                "latitud": null,
                "longitud": null
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(limpiada["data"]["telefono"], "");
        assert!(limpiada["data"]["latitud"].is_null());
        assert!(limpiada["data"]["longitud"].is_null());
        assert_eq!(limpiada["data"]["correo_contacto"], "hola@tienda.test");

        let (status, invalida, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/tiendas/{tienda_id}"),
            &vendedor,
            Some(json!({"correo_contacto": "no-es-correo"})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(invalida["codigo"], "VALIDACION");
        assert_eq!(invalida["detalles"][0]["campo"], "correo_contacto");

        let (status, invalida, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/tiendas/{tienda_id}"),
            &vendedor,
            Some(json!({"latitud": 91})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(invalida["detalles"][0]["campo"], "latitud");

        let (status, _, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/tiendas/{tienda_id}"),
            &[("x-user-id", OTRO_USUARIO), ("x-user-rol", "comprador")],
            Some(json!({"nombre": "No autorizado"})),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    })
    .await
}

fn headers_comprador() -> [(&'static str, &'static str); 3] {
    [
        ("x-user-id", "99999999-9999-4999-8999-999999999999"),
        ("x-user-rol", "comprador"),
        ("x-user-email", "comprador@test.dev"),
    ]
}

struct SuscripcionesConLimite {
    maximo: i64,
    llamadas: std::sync::Mutex<Vec<(String, i64)>>,
}

#[async_trait::async_trait]
impl Suscripciones for SuscripcionesConLimite {
    async fn exigir_tienda_extra(
        &self,
        empresa_id: &str,
        cantidad_actual: i64,
    ) -> Result<(), ApiError> {
        self.llamadas
            .lock()
            .expect("llamadas")
            .push((empresa_id.to_string(), cantidad_actual));
        if cantidad_actual < self.maximo {
            return Ok(());
        }
        Err(ApiError::nueva(
            "SUSCRIPCION_REQUERIDA",
            format!(
                "Para operar más de {} tiendas en la capa gratuita se requiere la suscripción mensual de la plataforma.",
                self.maximo
            ),
            StatusCode::PAYMENT_REQUIRED,
        )
        .con_detalles(json!({
            "plan": "empresario_plus",
            "precio_cents": 3500,
            "moneda": "USD",
        })))
    }
}

#[tokio::test]
async fn debe_aplicar_el_limite_de_cinco_tiendas_en_la_capa_gratuita() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = db().await;
        let suscripciones = Arc::new(SuscripcionesConLimite {
            maximo: 5,
            llamadas: std::sync::Mutex::new(Vec::new()),
        });
        let app = build_router(estado_completo_con(Arc::clone(&db), suscripciones.clone()));
        let empresario = [
            ("x-user-id", USUARIO),
            ("x-user-rol", "empresario"),
            ("x-tenant", EMPRESA),
        ];

        for indice in 1..=5 {
            let (status, valor, _) = enviar(
                &app,
                "POST",
                "/api/v2/vendedores/tienda",
                &empresario,
                Some(json!({
                    "nombre": format!("Tienda {indice}"),
                    "slug": format!("tienda-{indice}"),
                })),
            )
            .await;
            assert_eq!(status, StatusCode::CREATED, "{valor}");
        }

        let (status, error, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/tienda",
            &empresario,
            Some(json!({"nombre": "Tienda 6", "slug": "tienda-6"})),
        )
        .await;
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED);
        assert_eq!(error["codigo"], "SUSCRIPCION_REQUERIDA");
        assert_eq!(error["detalles"]["plan"], "empresario_plus");
        assert_eq!(error["detalles"]["precio_cents"], 3500);

        let llamadas = suscripciones.llamadas.lock().expect("llamadas").clone();
        assert_eq!(llamadas.len(), 6);
        assert_eq!(llamadas[0], (EMPRESA.to_string(), 0));
        assert_eq!(llamadas[5], (EMPRESA.to_string(), 5));
        let total: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM stores.tiendas WHERE empresa_id = $1::uuid")
                .bind(EMPRESA)
                .fetch_one(db.pool())
                .await
                .expect("count tiendas");
        assert_eq!(total, 5);
    })
    .await
}

#[tokio::test]
async fn debe_crear_moderar_resenas_y_gestionar_favoritos() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let app = build_router(estado_completo(db().await));

        let (status, resena, _) = enviar(
            &app,
            "POST",
            "/api/v2/comprador/resenas",
            &headers_comprador(),
            Some(json!({
                "item_id": ITEM,
                "calificacion": 5,
                "titulo": "Excelente",
                "comentario": "Muy buen producto"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{resena}");
        assert_eq!(resena["data"]["estado"], "pendiente");
        let resena_id = resena["data"]["id"].as_str().expect("id");

        let (status, propias, _) = enviar(
            &app,
            "GET",
            "/api/v2/comprador/resenas",
            &headers_comprador(),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(propias["data"].as_array().expect("propias").len(), 1);

        let (status, actualizada, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/comprador/resenas/{resena_id}"),
            &headers_comprador(),
            Some(json!({ "titulo": "Excelente v2" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(actualizada["data"]["titulo"], "Excelente v2");

        let (status, _, _) = enviar(
            &app,
            "POST",
            "/api/v2/comprador/resenas",
            &headers_comprador(),
            Some(json!({ "item_id": ITEM, "calificacion": 4 })),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);

        let (status, publicas, _) = enviar(
            &app,
            "GET",
            &format!("/api/v2/tienda/items/{ITEM}/resenas"),
            &[],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(publicas["data"]["total"], 0);

        let (status, _, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/admin/resenas/{resena_id}"),
            &headers_comprador(),
            Some(json!({ "estado": "publicada" })),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);

        let (status, moderada, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/admin/resenas/{resena_id}"),
            &[("x-user-id", USUARIO), ("x-user-rol", "platform_admin")],
            Some(json!({ "estado": "publicada" })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(moderada["data"]["estado"], "publicada");

        let (status, publicas, _) = enviar(
            &app,
            "GET",
            &format!("/api/v2/tienda/items/{ITEM}/resenas"),
            &[],
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(publicas["data"]["total"], 1);
        assert_eq!(publicas["data"]["promedio"], 5.0);

        let (status, _, _) = enviar(
            &app,
            "DELETE",
            &format!("/api/v2/comprador/resenas/{resena_id}"),
            &headers_comprador(),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);

        let (status, _, _) = enviar(
            &app,
            "POST",
            "/api/v2/comprador/favoritos",
            &headers_comprador(),
            Some(json!({ "item_id": ITEM })),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, favoritos, _) = enviar(
            &app,
            "GET",
            "/api/v2/comprador/favoritos",
            &headers_comprador(),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(favoritos["data"].as_array().expect("favoritos").len(), 1);
        let (status, _, _) = enviar(
            &app,
            "DELETE",
            &format!("/api/v2/comprador/favoritos/{ITEM}"),
            &headers_comprador(),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    })
    .await
}

#[tokio::test]
async fn debe_publicar_urls_del_fondo_movil_y_css_sin_envelope() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;

        let movil = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeee1";
        let poster = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeee2";
        let mut objetos = HashMap::new();
        objetos.insert(
            movil.to_string(),
            stores_service::clients::ObjetoExterno {
                id: movil.to_string(),
                tenant_id: EMPRESA.to_string(),
                estado: "activo".to_string(),
                publico: true,
                content_type: "video/mp4".to_string(),
            },
        );
        objetos.insert(
            poster.to_string(),
            stores_service::clients::ObjetoExterno {
                id: poster.to_string(),
                tenant_id: EMPRESA.to_string(),
                estado: "activo".to_string(),
                publico: true,
                content_type: "image/jpeg".to_string(),
            },
        );
        let storage: Arc<dyn stores_service::clients::ObjetosStorage> =
            Arc::new(StorageFijo(objetos));
        let app = build_router(estado_con_storage(db().await, storage));
        let vendedor = [
            ("x-user-id", USUARIO),
            ("x-user-rol", "vendedor"),
            ("x-tenant", EMPRESA),
        ];

        let (status, valor, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/tienda",
            &vendedor,
            Some(json!({"nombre": "Tienda Móvil", "slug": "tienda-movil"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        let tienda_id = valor["data"]["id"].as_str().expect("id").to_string();

        let (status, valor, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/tiendas/{tienda_id}/background"),
            &vendedor,
            Some(json!({
                "background_movil_objeto_id": movil,
                "background_movil_poster_objeto_id": poster,
                "background_movil_alt": "Fondo móvil",
                "background_movil_activo": true
            })),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(valor["data"]["background_movil_media_type"], "video");
        assert_eq!(
            valor["data"]["background_movil_url"],
            json!(format!("/api/v2/storage/public/objetos/{movil}"))
        );
        assert_eq!(
            valor["data"]["background_movil_poster_url"],
            json!(format!("/api/v2/storage/public/objetos/{poster}"))
        );

        let (status, publica, _) =
            enviar(&app, "GET", "/api/v2/tiendas/tienda-movil", &[], None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            publica["data"]["tienda"]["background_movil_url"],
            json!(format!("/api/v2/storage/public/objetos/{movil}"))
        );
        assert_eq!(
            publica["data"]["tienda"]["background_movil_poster_url"],
            json!(format!("/api/v2/storage/public/objetos/{poster}"))
        );

        let request = Request::builder()
            .method("GET")
            .uri(format!("/api/v2/tiendas/{tienda_id}/tema.css"))
            .body(Body::empty())
            .expect("request css");
        let respuesta = app.clone().oneshot(request).await.expect("response css");
        assert_eq!(respuesta.status(), StatusCode::OK);
        assert_eq!(
            respuesta
                .headers()
                .get("content-type")
                .and_then(|valor| valor.to_str().ok()),
            Some("text/css; charset=utf-8")
        );
        let bytes = respuesta
            .into_body()
            .collect()
            .await
            .expect("cuerpo css")
            .to_bytes();
        let css = String::from_utf8(bytes.to_vec()).expect("css utf8");
        assert!(css.contains(":root"));
        assert!(!css.trim_start().starts_with("{\"data\""));
    })
    .await
}

#[tokio::test]
async fn debe_exigir_compra_verificada_solo_si_la_capacidad_esta_activa() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let app = build_router(estado_completo_verificado(db().await, false));

        let (status, error, _) = enviar(
            &app,
            "POST",
            "/api/v2/comprador/resenas",
            &headers_comprador(),
            Some(json!({ "item_id": ITEM, "calificacion": 5 })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "ORDER_ID_REQUERIDO");

        let (status, error, _) = enviar(
            &app,
            "POST",
            "/api/v2/comprador/resenas",
            &headers_comprador(),
            Some(json!({
                "item_id": ITEM,
                "calificacion": 5,
                "order_id": "11111111-1111-4111-8111-111111111111"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["codigo"], "COMPRA_NO_VERIFICADA");
    })
    .await
}

#[tokio::test]
async fn debe_marcar_la_resena_como_verificada_cuando_la_compra_existe() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let app = build_router(estado_completo_verificado(db().await, true));

        let (status, resena, _) = enviar(
            &app,
            "POST",
            "/api/v2/comprador/resenas",
            &headers_comprador(),
            Some(json!({
                "item_id": ITEM,
                "calificacion": 5,
                "order_id": "11111111-1111-4111-8111-111111111111"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(resena["data"]["compra_verificada"], true);
        assert_eq!(
            resena["data"]["order_id"],
            "11111111-1111-4111-8111-111111111111"
        );
    })
    .await
}

#[tokio::test]
async fn debe_permitir_al_personal_asignado_gestionar_ofertas_de_su_tienda() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let db = db().await;
        let app = build_router(estado_completo(Arc::clone(&db)));

        // El empresario crea la tienda como propietario (vendedor_id NULL).
        let (status, creada, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/tienda",
            &[
                ("x-user-id", USUARIO),
                ("x-user-rol", "empresario"),
                ("x-tenant", EMPRESA),
            ],
            Some(json!({"nombre": "Tienda con cajero", "slug": "tienda-cajero"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{creada}");
        let tienda_id = creada["data"]["id"].as_str().expect("id").to_string();

        sqlx::query(
            "INSERT INTO identity.asignaciones_personal (usuario_id, tienda_id, estado)
             VALUES ($1::uuid, $2::uuid, 'activa')",
        )
        .bind(OTRO_USUARIO)
        .bind(&tienda_id)
        .execute(db.pool())
        .await
        .expect("asignacion");

        let cajero = [
            ("x-user-id", OTRO_USUARIO),
            ("x-user-rol", "operativo"),
            ("x-tenant", EMPRESA),
            (
                "x-user-permisos",
                "catalogo.leer,tiendas.leer,tiendas.ofertas.leer,tiendas.ofertas.gestionar",
            ),
        ];

        let (status, tienda, _) =
            enviar(&app, "GET", "/api/v2/vendedores/me/tienda", &cajero, None).await;
        assert_eq!(status, StatusCode::OK, "{tienda}");
        assert_eq!(tienda["data"]["id"], tienda_id);

        let (status, oferta, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/productos",
            &cajero,
            Some(json!({
                "tienda_id": tienda_id,
                "item_id": ITEM,
                "precio_venta": "1150.00",
                "moneda": "NIO"
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{oferta}");
        let oferta_id = oferta["data"]["id"].as_str().expect("oferta").to_string();

        let (status, actualizada, _) = enviar(
            &app,
            "PATCH",
            &format!("/api/v2/vendedores/productos/{oferta_id}"),
            &cajero,
            Some(json!({"precio_venta": "1300.00"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{actualizada}");
        assert_eq!(actualizada["data"]["precio_venta"], "1300.00");

        let (status, listado, _) =
            enviar(&app, "GET", "/api/v2/vendedores/me/ofertas", &cajero, None).await;
        assert_eq!(status, StatusCode::OK, "{listado}");
        assert_eq!(listado["data"]["total"], 1);

        // Otra persona sin asignación no puede publicar en la tienda.
        let (status, error, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/productos",
            &[
                ("x-user-id", "99999999-9999-4999-8999-999999999999"),
                ("x-user-rol", "operativo"),
                ("x-tenant", EMPRESA),
                ("x-user-permisos", "catalogo.leer,tiendas.ofertas.gestionar"),
            ],
            Some(json!({
                "tienda_id": tienda_id,
                "item_id": ITEM,
                "precio_venta": "1150.00",
                "moneda": "NIO"
            })),
        )
        .await;
        assert_ne!(status, StatusCode::CREATED);
        assert_eq!(error["codigo"], "TIENDA_REQUERIDA");
    })
    .await
}

#[tokio::test]
async fn debe_permitir_listar_tiendas_de_empresa_a_personal_delegado() {
    __core_engine_en_contexto(async {
        let Some(url) = url() else { return };
        let _guard = DB_LOCK.lock().await;
        provisionar(&url).await;
        let app = build_router(estado_completo(db().await));

        let (status, creada, _) = enviar(
            &app,
            "POST",
            "/api/v2/vendedores/tienda",
            &[
                ("x-user-id", USUARIO),
                ("x-user-rol", "empresario"),
                ("x-tenant", EMPRESA),
            ],
            Some(json!({"nombre": "Tienda lista", "slug": "tienda-lista"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{creada}");

        let delegado = [
            ("x-user-id", OTRO_USUARIO),
            ("x-user-rol", "operativo"),
            ("x-tenant", EMPRESA),
            ("x-user-permisos", "personal.leer"),
        ];
        let (status, listado, _) = enviar(
            &app,
            "GET",
            "/api/v2/empresarios/me/tiendas",
            &delegado,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{listado}");
        assert_eq!(listado["data"].as_array().expect("tiendas").len(), 1);
        assert_eq!(listado["data"][0]["nombre"], "Tienda lista");

        let sin_permiso = [
            ("x-user-id", OTRO_USUARIO),
            ("x-user-rol", "operativo"),
            ("x-tenant", EMPRESA),
        ];
        let (status, error, _) = enviar(
            &app,
            "GET",
            "/api/v2/empresarios/me/tiendas",
            &sin_permiso,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["codigo"], "ACCESO_DENEGADO");
    })
    .await
}

fn __core_engine_contexto_pruebas() -> stores_service::logs::ContextoCorrelacion {
    stores_service::logs::ContextoCorrelacion {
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
    stores_service::logs::ejecutar_con_contexto(__core_engine_contexto_pruebas(), futuro).await
}
