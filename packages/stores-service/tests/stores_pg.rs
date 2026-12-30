//! Pruebas de integración PostgreSQL (solo con `TEST_DATABASE_URL`).
//!
//! Provisionan su propio esquema `stores` para correr en CI.

mod common;

use common::*;
use serde_json::json;
use std::collections::HashMap;
use stores_service::consumidor::StockConsumer;
use stores_service::tiendas::contenido::ContenidoInput;
use stores_service::tiendas::media::BackgroundInput;
use stores_service::tiendas::personalizacion::PersonalizacionInput;
use stores_service::tiendas::Tiendas;
use tokio::sync::Mutex;

static DB_LOCK: Mutex<()> = Mutex::const_new(());

async fn preparar() -> (
    tokio::sync::MutexGuard<'static, ()>,
    std::sync::Arc<stores_service::db::Db>,
    std::sync::Arc<Tiendas>,
    std::sync::Arc<stores_service::ofertas::Ofertas>,
) {
    let url = url().expect("TEST_DATABASE_URL");
    let guard = DB_LOCK.lock().await;
    provisionar(&url).await;
    let db = db().await;
    let temas = temas(
        Some("boutique"),
        json!({"color_secundario": "#222222"}),
        Some("minimal"),
        json!({"color_primario": "#111111"}),
    );
    let storage = storage_vacio();
    let tiendas = std::sync::Arc::new(Tiendas::nueva(
        std::sync::Arc::clone(&db),
        temas,
        storage,
        suscripciones_ok(),
    ));
    let ofertas = std::sync::Arc::new(stores_service::ofertas::Ofertas::nueva(
        std::sync::Arc::clone(&db),
        catalogo("1000.00", Some(5), true),
    ));
    (guard, db, tiendas, ofertas)
}

fn actor(id: &str, rol: &str) -> stores_service::auth::UsuarioContexto {
    stores_service::auth::UsuarioContexto {
        user_id: id.to_string(),
        rol: rol.to_string(),
        tenant_id: Some(EMPRESA.to_string()),
        ..Default::default()
    }
}

async fn crear_tienda(tiendas: &Tiendas, nombre: &str, slug: Option<&str>) -> serde_json::Value {
    tiendas
        .crear(
            EMPRESA,
            None,
            USUARIO,
            nombre,
            Some("descripcion"),
            slug,
            Some(USUARIO),
        )
        .await
        .expect("tienda")
}

#[tokio::test]
async fn debe_crear_resolver_y_redirigir_el_slug_anterior() {
    __core_engine_en_contexto(async {
        let (_guard, _db, tiendas, _ofertas) = preparar().await;
        let tienda = crear_tienda(&tiendas, "Mi Tienda", Some("mi-tienda")).await;
        assert_eq!(tienda["slug"], "mi-tienda");
        assert_eq!(tienda["vendedor_id"], USUARIO);
        assert_eq!(tienda["background_overlay"], 35);
        assert_eq!(tienda["tema"]["color_primario"], "#111111");
        assert_eq!(tienda["tema"]["color_secundario"], "#222222");
        assert_eq!(tienda["plantilla"], "boutique");
        assert_eq!(
            tienda["origen_personalizacion"],
            json!({"plantilla": "empresa", "tema": "empresa"})
        );

        let resuelta = tiendas
            .resolver("mi-tienda")
            .await
            .expect("resolver")
            .expect("tienda");
        assert!(resuelta.redirigir_a.is_none());

        let actualizada = tiendas
            .actualizar_slug(USUARIO, "mi-tienda", "mi-tienda-nueva")
            .await
            .expect("slug");
        assert_eq!(actualizada["slug"], "mi-tienda-nueva");

        let anterior = tiendas
            .resolver("mi-tienda")
            .await
            .expect("resolver")
            .expect("tienda");
        assert_eq!(
            anterior.redirigir_a.as_deref(),
            Some("/api/v2/tiendas/mi-tienda-nueva")
        );

        let error = tiendas
            .actualizar_slug(OTRO_USUARIO, "mi-tienda-nueva", "otro-slug")
            .await
            .expect_err("propietario");
        assert_eq!(error.codigo, "ACCESO_DENEGADO");
    })
    .await
}

#[tokio::test]
async fn debe_resolver_colisiones_de_slug_y_rechazar_duplicados() {
    __core_engine_en_contexto(async {
        let (_guard, _db, tiendas, _ofertas) = preparar().await;
        crear_tienda(&tiendas, "Mi Tienda", Some("mi-tienda")).await;
        let error = tiendas
            .crear(
                EMPRESA,
                None,
                USUARIO,
                "Otra Tienda",
                None,
                Some("mi-tienda"),
                Some(OTRO_USUARIO),
            )
            .await
            .expect_err("duplicado");
        assert_eq!(error.status, axum::http::StatusCode::CONFLICT);

        let segunda = tiendas
            .crear(
                EMPRESA,
                None,
                USUARIO,
                "Mi Tienda",
                None,
                None,
                Some(OTRO_USUARIO),
            )
            .await
            .expect("tienda");
        assert_eq!(segunda["slug"], "mi-tienda-2");
        assert_eq!(segunda["vendedor_id"], OTRO_USUARIO);
    })
    .await
}

#[tokio::test]
async fn debe_actualizar_fondo_personalizacion_y_contenido() {
    __core_engine_en_contexto(async {
        let (_guard, _db, tiendas, _ofertas) = preparar().await;
        let tienda = crear_tienda(&tiendas, "Mi Tienda", Some("mi-tienda")).await;
        let id = tienda["id"].as_str().expect("id");
        let usuario = actor(USUARIO, "vendedor");

        let fondo = BackgroundInput::desde_json(&json!({
            "background_alt": "  Portada  ",
            "background_overlay": 40,
            "background_position": "top",
            "background_activo": true
        }));
        let error = tiendas
            .actualizar_background(&usuario, id, &fondo)
            .await
            .expect_err("activo sin objeto");
        assert_eq!(error.codigo, "BACKGROUND_INVALIDO");

        let mut objetos = HashMap::new();
        objetos.insert(uuid_objeto(), objeto(EMPRESA, "video/mp4"));
        let storage = std::sync::Arc::new(StorageFijo(objetos));
        let tiendas = Tiendas::nueva(
            std::sync::Arc::clone(&_db),
            temas(None, json!({}), None, json!({})),
            storage,
            suscripciones_ok(),
        );
        let fondo = BackgroundInput::desde_json(&json!({
            "background_objeto_id": uuid_objeto(),
            "background_alt": "  Portada  ",
            "background_overlay": 40,
            "background_position": "top",
            "background_activo": true
        }));
        let tienda = tiendas
            .actualizar_background(&usuario, id, &fondo)
            .await
            .expect("fondo");
        assert_eq!(tienda["background_media_type"], "video");
        assert_eq!(tienda["background_alt"], "Portada");
        assert_eq!(
            tienda["background_url"],
            json!(format!("/api/v2/storage/public/objetos/{}", uuid_objeto()))
        );

        let personalizacion = PersonalizacionInput::desde_json(&json!({
            "plantilla": "minimal",
            "tema": {"color_acento": "#abc"},
            "hero_titulo": " Hola ",
            "hero_cta_url": "/tienda",
            "seo_imagen_objeto_id": null
        }));
        let tienda = tiendas
            .actualizar_personalizacion(&usuario, id, &personalizacion)
            .await
            .expect("personalizacion");
        assert_eq!(tienda["plantilla"], "minimal");
        assert_eq!(tienda["tema"]["color_acento"], "#ABC");
        assert_eq!(tienda["hero_titulo"], "Hola");
        assert!(tienda["personalizacion_actualizada_en"].is_string());

        let contenido = ContenidoInput::desde_json(&json!({
            "secciones": [
                {"tipo": "ofertas", "visible": false, "orden": 1},
                {"tipo": "hero", "visible": true, "orden": 0}
            ],
            "sobre_nosotros": " Sobre ",
            "politicas": {"envio": "24h"},
            "redes": [{"red": "instagram", "url": "https://instagram.com/x"}],
            "anuncio_texto": "Promo",
            "anuncio_enlace": "/promo",
            "anuncio_activo": true
        }));
        let tienda = tiendas
            .actualizar_contenido(&usuario, id, &contenido)
            .await
            .expect("contenido");
        assert_eq!(tienda["secciones"][0]["tipo"], "hero");
        assert_eq!(tienda["politicas"]["envio"], "24h");
        assert_eq!(tienda["redes"][0]["red"], "instagram");
        assert!(tienda["contenido_actualizado_en"].is_string());
    })
    .await
}

#[tokio::test]
async fn debe_publicar_oferta_cambiar_precio_y_sincronizar_stock() {
    __core_engine_en_contexto(async {
        let (_guard, db, tiendas, ofertas) = preparar().await;
        let tienda = crear_tienda(&tiendas, "Mi Tienda", Some("mi-tienda")).await;
        let tienda_id = tienda["id"].as_str().expect("id");

        let oferta = ofertas
            .publicar_item(USUARIO, tienda_id, ITEM, Some("1200.00"), "nio", None)
            .await
            .expect("oferta");
        assert_eq!(oferta["precio_base"], "1000.00");
        assert_eq!(oferta["precio_venta"], "1200.00");
        assert_eq!(oferta["stock"], 5);
        assert_eq!(oferta["moneda"], "NIO");
        assert_eq!(oferta["atributos"]["talla"], "M");

        let duplicada = ofertas
            .publicar_item(USUARIO, tienda_id, ITEM, Some("1150.00"), "NIO", None)
            .await
            .expect_err("duplicada");
        assert_eq!(duplicada.status, axum::http::StatusCode::CONFLICT);

        let oferta_id = oferta["id"].as_str().expect("oferta id");
        let propia = ofertas
            .activa_de_empresa_por_item(EMPRESA, ITEM)
            .await
            .expect("oferta empresa")
            .expect("existe");
        assert_eq!(propia["id"], oferta_id);
        assert!(ofertas
            .activa_de_empresa_por_item("99999999-9999-4999-8999-999999999999", ITEM)
            .await
            .expect("sin oferta")
            .is_none());

        let error = ofertas
            .cambiar_precio(oferta_id, USUARIO, "1149.99", None)
            .await
            .expect_err("no permitir precio bajo el mínimo");
        assert_eq!(error.codigo, "PRECIO_REVENTA_INFERIOR_AL_MINIMO");

        let actualizada = ofertas
            .cambiar_precio(oferta_id, USUARIO, "1300.00", None)
            .await
            .expect("margen");
        assert_eq!(actualizada["precio_venta"], "1300.00");

        let historico: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM stores.historico_precios WHERE oferta_id = $1::uuid",
        )
        .bind(oferta_id)
        .fetch_one(db.pool())
        .await
        .expect("historico");
        assert_eq!(historico, 2);

        let pagina = ofertas
            .de_vendedor(USUARIO, Some("1"), Some("20"))
            .await
            .expect("pagina");
        assert_eq!(pagina["total"], 1);
        assert_eq!(pagina["paginas"], 1);
        assert_eq!(
            ofertas
                .contar_activas_por_producto(ITEM)
                .await
                .expect("cuenta"),
            1
        );

        ofertas
            .sincronizar_stock_de_oferta(EMPRESA, "sku-1", 0)
            .await
            .expect("stock 0");
        let agotada = ofertas
            .encontrar_por_id(oferta_id)
            .await
            .expect("oferta")
            .expect("existe");
        assert_eq!(agotada["stock"], 0);
        assert_eq!(agotada["estado"], "agotada");

        ofertas
            .sincronizar_stock_de_oferta(EMPRESA, "SKU-1", 7)
            .await
            .expect("stock 7");
        let activa = ofertas
            .encontrar_por_id(oferta_id)
            .await
            .expect("oferta")
            .expect("existe");
        assert_eq!(activa["stock"], 7);
        assert_eq!(activa["estado"], "activa");
    })
    .await
}

#[tokio::test]
async fn debe_gestionar_ofertas_del_empresario_propietario_de_la_tienda() {
    __core_engine_en_contexto(async {
        let (_guard, _db, tiendas, ofertas) = preparar().await;
        let tienda = tiendas
            .crear(
                EMPRESA,
                None,
                USUARIO,
                "Tienda Empresario",
                None,
                Some("tienda-empresario"),
                None,
            )
            .await
            .expect("tienda");
        let tienda_id = tienda["id"].as_str().expect("id");

        let oferta = ofertas
            .publicar_item(USUARIO, tienda_id, ITEM, Some("1200.00"), "NIO", None)
            .await
            .expect("oferta");
        let oferta_id = oferta["id"].as_str().expect("oferta id");
        let error = ofertas
            .cambiar_precio(oferta_id, USUARIO, "1149.99", None)
            .await
            .expect_err("no permitir precio bajo el mínimo");
        assert_eq!(error.codigo, "PRECIO_REVENTA_INFERIOR_AL_MINIMO");

        let actualizada = ofertas
            .cambiar_precio(oferta_id, USUARIO, "1300.00", None)
            .await
            .expect("margen propietario");
        assert_eq!(actualizada["precio_venta"], "1300.00");

        let pagina = ofertas
            .de_vendedor(USUARIO, Some("1"), Some("20"))
            .await
            .expect("pagina propietario");
        assert_eq!(pagina["total"], 1);
        assert_eq!(pagina["items"][0]["id"], oferta_id);
    })
    .await
}

#[tokio::test]
async fn debe_asegurar_oferta_empresa_sin_publicacion_previa() {
    __core_engine_en_contexto(async {
        let (_guard, _db, tiendas, ofertas) = preparar().await;
        let tienda = tiendas
            .crear(
                EMPRESA,
                None,
                USUARIO,
                "Tienda Auto",
                None,
                Some("tienda-auto"),
                None,
            )
            .await
            .expect("tienda");
        let tienda_2 = tiendas
            .crear(
                EMPRESA,
                None,
                USUARIO,
                "Tienda Auto 2",
                None,
                Some("tienda-auto-2"),
                None,
            )
            .await
            .expect("tienda 2");

        let oferta = ofertas
            .asegurar_oferta_empresa(EMPRESA, ITEM)
            .await
            .expect("oferta");
        assert!(oferta.get("margen").is_none());
        assert_eq!(oferta["precio_base"], "1000.00");
        assert_eq!(oferta["precio_venta"], "1150.00");
        assert_eq!(oferta["moneda"], "NIO");

        let ofertas_1 = ofertas
            .de_tienda(tienda["id"].as_str().expect("id"))
            .await
            .expect("ofertas tienda 1");
        assert_eq!(ofertas_1.len(), 1);
        assert_eq!(ofertas_1[0]["precio_venta"], "1150.00");
        let ofertas_2 = ofertas
            .de_tienda(tienda_2["id"].as_str().expect("id 2"))
            .await
            .expect("ofertas tienda 2");
        assert_eq!(ofertas_2.len(), 1);
        assert_eq!(ofertas_2[0]["precio_venta"], "1150.00");

        let existente = ofertas
            .asegurar_oferta_empresa(EMPRESA, ITEM)
            .await
            .expect("reutiliza");
        assert_eq!(existente["id"], oferta["id"]);
        assert_eq!(
            ofertas
                .de_tienda(tienda["id"].as_str().expect("id"))
                .await
                .expect("sigue una")
                .len(),
            1
        );
    })
    .await
}

#[tokio::test]
async fn debe_sincronizar_ofertas_automaticas_al_crear_tienda() {
    __core_engine_en_contexto(async {
        let (_guard, db, tiendas, _ofertas) = preparar().await;
        let tienda = tiendas
            .crear(
                EMPRESA,
                None,
                USUARIO,
                "Tienda Sync",
                None,
                Some("tienda-sync"),
                None,
            )
            .await
            .expect("tienda");
        let item_2 = "ffffffff-ffff-4fff-8fff-ffffffffffff";
        let item_inactivo = "12121212-1212-4212-8212-121212121212";
        let catalogo = std::sync::Arc::new(ListaCatalogo {
            items: vec![
                item_externo(ITEM, "SKU-1", "1000.00", 5, "activo"),
                item_externo(item_2, "SKU-2", "600.00", 0, "activo"),
                item_externo(item_inactivo, "SKU-3", "200.00", 5, "inactivo"),
            ],
        });
        let ofertas = stores_service::ofertas::Ofertas::nueva(std::sync::Arc::clone(&db), catalogo);
        let tienda_id = tienda["id"].as_str().expect("id");
        ofertas.sincronizar_tienda(tienda_id).await.expect("sync");
        let lista = ofertas.de_tienda(tienda_id).await.expect("de tienda");
        assert_eq!(lista.len(), 1);
        assert_eq!(lista[0]["precio_venta"], "1150.00");
        let precios: Vec<(String, String)> = sqlx::query_as(
            "SELECT precio_venta_cents::text, estado FROM stores.ofertas
              WHERE tienda_id = $1::uuid ORDER BY precio_venta_cents::int",
        )
        .bind(tienda_id)
        .fetch_all(db.pool())
        .await
        .expect("ofertas");
        assert_eq!(
            precios,
            vec![
                ("69000".to_string(), "agotada".to_string()),
                ("115000".to_string(), "activa".to_string())
            ]
        );

        // Idempotente: no duplica al volver a sincronizar.
        ofertas.sincronizar_tienda(tienda_id).await.expect("sync 2");
        let filas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM stores.ofertas WHERE tienda_id = $1::uuid",
        )
        .bind(tienda_id)
        .fetch_one(db.pool())
        .await
        .expect("conteo");
        assert_eq!(filas, 2);

        // La oferta sin stock nace agotada.
        let agotada: String = sqlx::query_scalar(
            "SELECT estado FROM stores.ofertas
              WHERE tienda_id = $1::uuid AND item_id = $2::uuid",
        )
        .bind(tienda_id)
        .bind(item_2)
        .fetch_one(db.pool())
        .await
        .expect("estado");
        assert_eq!(agotada, "agotada");
    })
    .await
}

fn item_externo(
    item_id: &str,
    codigo: &str,
    precio: &str,
    stock: i64,
    estado: &str,
) -> stores_service::clients::ItemExterno {
    stores_service::clients::ItemExterno {
        item_id: item_id.to_string(),
        empresa_id: EMPRESA.to_string(),
        negocio_id: None,
        tipo: "producto".to_string(),
        codigo: codigo.to_string(),
        nombre: format!("Producto {codigo}"),
        precio: precio.to_string(),
        stock: Some(stock),
        track_inventory: true,
        duration_minutes: None,
        atributos: json!({}),
        estado: estado.to_string(),
    }
}

struct ListaCatalogo {
    items: Vec<stores_service::clients::ItemExterno>,
}

#[async_trait::async_trait]
impl stores_service::clients::Catalogo for ListaCatalogo {
    async fn item(&self, item_id: &str) -> Option<stores_service::clients::ItemExterno> {
        self.items
            .iter()
            .find(|item| item.item_id == item_id)
            .cloned()
    }

    async fn productos_activos(
        &self,
        _empresa_id: &str,
        _negocio_id: Option<&str>,
    ) -> Option<Vec<stores_service::clients::ItemExterno>> {
        Some(
            self.items
                .iter()
                .filter(|item| item.estado == "activo")
                .cloned()
                .collect(),
        )
    }
}

#[tokio::test]
async fn debe_personalizar_participacion_empresarial_en_oferta() {
    __core_engine_en_contexto(async {
        let (_guard, _db, tiendas, ofertas) = preparar().await;
        let tienda = crear_tienda(&tiendas, "Mi Tienda", Some("mi-tienda")).await;
        let tienda_id = tienda["id"].as_str().expect("id");

        let oferta = ofertas
            .publicar_item(USUARIO, tienda_id, ITEM, Some("1200.00"), "NIO", Some(22))
            .await
            .expect("oferta con participación");
        assert_eq!(oferta["participacion_empresa_porcentaje"], 22);
        let oferta_id = oferta["id"].as_str().expect("oferta id");

        let actualizada = ofertas
            .cambiar_precio(oferta_id, USUARIO, "1200.00", Some(Some(14)))
            .await
            .expect("participación manual");
        assert_eq!(actualizada["participacion_empresa_porcentaje"], 14);

        let automatica = ofertas
            .cambiar_precio(oferta_id, USUARIO, "1200.00", Some(None))
            .await
            .expect("participación automática");
        assert!(automatica["participacion_empresa_porcentaje"].is_null());

        let invalida = ofertas
            .cambiar_precio(oferta_id, USUARIO, "1200.00", Some(Some(36)))
            .await
            .expect_err("participación fuera de rango");
        assert_eq!(invalida.codigo, "PARTICIPACION_EMPRESA_INVALIDA");
    })
    .await
}

#[tokio::test]
async fn debe_consumir_stock_updated_una_sola_vez() {
    __core_engine_en_contexto(async {
        let (_guard, db, tiendas, ofertas) = preparar().await;
        let tienda = crear_tienda(&tiendas, "Mi Tienda", Some("mi-tienda")).await;
        let oferta = ofertas
            .publicar_item(
                USUARIO,
                tienda["id"].as_str().expect("id"),
                ITEM,
                Some("1200.00"),
                "NIO",
                None,
            )
            .await
            .expect("oferta");
        let oferta_id = oferta["id"].as_str().expect("oferta id");
        let consumidor =
            StockConsumer::nuevo(std::sync::Arc::clone(&db), std::sync::Arc::clone(&ofertas));
        let evento = json!({
            "event_id": "130c07c6-7e10-4f91-9c13-e17ca6be6eea",
            "tipo": "stock.updated",
            "data": {"items": [{"empresa_id": EMPRESA, "sku": "SKU-1", "stock_restante": 3}]}
        });
        consumidor.manejar(evento.clone()).await.expect("consumo");

        let despues = ofertas
            .encontrar_por_id(oferta_id)
            .await
            .expect("oferta")
            .expect("existe");
        assert_eq!(despues["stock"], 3);

        sqlx::query("UPDATE stores.ofertas SET stock = 9 WHERE id = $1::uuid")
            .bind(oferta_id)
            .execute(db.pool())
            .await
            .expect("stock manual");
        consumidor.manejar(evento).await.expect("reintento");
        let sin_cambio = ofertas
            .encontrar_por_id(oferta_id)
            .await
            .expect("oferta")
            .expect("existe");
        assert_eq!(sin_cambio["stock"], 9);

        let otro = json!({
            "event_id": "230c07c6-7e10-4f91-9c13-e17ca6be6eea",
            "tipo": "stock.updated",
            "data": {"items": [{"empresa_id": EMPRESA, "sku": "SKU-1", "stock_restante": 0}]}
        });
        consumidor.manejar(otro).await.expect("segundo evento");
        let agotada = ofertas
            .encontrar_por_id(oferta_id)
            .await
            .expect("oferta")
            .expect("existe");
        assert_eq!(agotada["estado"], "agotada");
    })
    .await
}

#[tokio::test]
async fn debe_asignar_y_desasignar_vendedor_y_listar_por_ids() {
    __core_engine_en_contexto(async {
        let (_guard, _db, tiendas, _ofertas) = preparar().await;
        let tienda = tiendas
            .crear(
                EMPRESA,
                None,
                USUARIO,
                "Tienda Libre",
                None,
                Some("libre"),
                None,
            )
            .await
            .expect("tienda");
        let id = tienda["id"].as_str().expect("id");
        assert!(tienda["vendedor_id"].is_null());

        tiendas
            .asignar_vendedor(id, EMPRESA, OTRO_USUARIO)
            .await
            .expect("asignar");
        let asignada = tiendas.de_vendedor(OTRO_USUARIO).await.expect("vendedor");
        assert_eq!(
            asignada.expect("tienda")["vendedor_id"],
            serde_json::json!(OTRO_USUARIO)
        );
        let error = tiendas
            .asignar_vendedor(id, EMPRESA, USUARIO)
            .await
            .expect_err("ya asignada");
        assert_eq!(error.codigo, "TIENDA_YA_ASIGNADA");

        let lote = tiendas.por_ids(&[id.to_string()]).await.expect("lote");
        assert_eq!(lote.len(), 1);
        let empresa = tiendas.de_empresa(EMPRESA, None).await.expect("empresa");
        assert_eq!(empresa.len(), 1);

        tiendas
            .desasignar_vendedor(id, OTRO_USUARIO)
            .await
            .expect("desasignar");
        assert!(tiendas
            .de_vendedor(OTRO_USUARIO)
            .await
            .expect("vendedor")
            .is_none());
    })
    .await
}

#[tokio::test]
async fn debe_exportar_y_purgar_el_tenant() {
    __core_engine_en_contexto(async {
        let (_guard, db, _tiendas, _ofertas) = preparar().await;
        let req = stores_service::lifecycle::TenantRequest {
            empresa_id: EMPRESA.to_string(),
            negocio_ids: vec![],
            usuario_ids: vec![],
        };
        let datos = stores_service::lifecycle::exportar(db.as_ref(), &req)
            .await
            .expect("exportar");
        assert!(datos["tiendas"].is_array());
        stores_service::lifecycle::purgar(db.as_ref(), &req)
            .await
            .expect("purgar");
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

#[tokio::test]
async fn no_debe_actualizar_stock_si_falla_el_registro_de_idempotencia() {
    __core_engine_en_contexto(async {
        let (_guard, db, tiendas, ofertas) = preparar().await;
        let tienda = crear_tienda(&tiendas, "Mi Tienda Rollback", Some("mi-tienda-rollback")).await;
        let oferta = ofertas
            .publicar_item(
                USUARIO,
                tienda["id"].as_str().expect("id"),
                ITEM,
                Some("1200.00"),
                "NIO",
                None,
            )
            .await
            .expect("oferta");
        let oferta_id = oferta["id"].as_str().expect("oferta id").to_string();
        let stock_inicial = ofertas
            .encontrar_por_id(&oferta_id)
            .await
            .expect("oferta")
            .expect("existe")["stock"]
            .as_i64()
            .unwrap_or(0);
        let event_id = "430c07c6-7e10-4f91-9c13-e17ca6be6eea";
        let trigger = format!(
            "CREATE OR REPLACE FUNCTION stores.fn_test_fallar_evento_procesado()
             RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN
               IF NEW.event_id = '{event_id}'::uuid THEN
                 RAISE EXCEPTION 'fallo simulado al registrar event_id';
               END IF;
               RETURN NEW;
             END;
             $$;
             DROP TRIGGER IF EXISTS fail_evento_procesado ON stores.eventos_procesados;
             CREATE TRIGGER fail_evento_procesado
               BEFORE INSERT ON stores.eventos_procesados
               FOR EACH ROW EXECUTE FUNCTION stores.fn_test_fallar_evento_procesado();"
        );
        sqlx::raw_sql(&trigger)
            .execute(db.pool())
            .await
            .expect("trigger de fallo");
        let consumidor =
            StockConsumer::nuevo(std::sync::Arc::clone(&db), std::sync::Arc::clone(&ofertas));
        let evento = json!({
            "event_id": event_id,
            "tipo": "stock.updated",
            "data": {"items": [{"empresa_id": EMPRESA, "sku": "SKU-1", "stock_restante": 3}]}
        });
        let error = consumidor
            .manejar(evento.clone())
            .await
            .expect_err("el claim debe fallar");
        assert!(
            error.contains("fallo simulado"),
            "error inesperado: {error}"
        );
        let tras_error = ofertas
            .encontrar_por_id(&oferta_id)
            .await
            .expect("oferta")
            .expect("existe");
        assert_eq!(
            tras_error["stock"].as_i64().unwrap_or(0),
            stock_inicial,
            "el stock no debe cambiar si falla la marca de idempotencia"
        );
        sqlx::raw_sql(
            "DROP TRIGGER fail_evento_procesado ON stores.eventos_procesados;
             DROP FUNCTION stores.fn_test_fallar_evento_procesado();",
        )
        .execute(db.pool())
        .await
        .expect("limpiar trigger");
        consumidor
            .manejar(evento)
            .await
            .expect("reintento tras limpiar fallo");
        let tras_reintento = ofertas
            .encontrar_por_id(&oferta_id)
            .await
            .expect("oferta")
            .expect("existe");
        assert_eq!(tras_reintento["stock"], 3);
    })
    .await
}
