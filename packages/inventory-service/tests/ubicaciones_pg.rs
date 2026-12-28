//! Pruebas PostgreSQL de ubicaciones, transferencias y movimientos.

mod common;

use common::*;
use inventory_service::logs::{ejecutar_con_contexto, ContextoCorrelacion};
use inventory_service::movimientos::Movimientos;
use inventory_service::outbox::Outbox;
use inventory_service::ubicaciones::Ubicaciones;
use serde_json::json;
use std::sync::Arc;

struct Contexto {
    _guard: DbLock,
    ubicaciones: Arc<Ubicaciones>,
    movimientos: Arc<Movimientos>,
    db: Arc<Db>,
}

async fn preparar() -> Contexto {
    let url = url().expect("TEST_DATABASE_URL");
    let guard = provisionar(&url).await;
    let db = db().await;
    let outbox = Arc::new(Outbox::nueva("inventory.outbox"));
    let ubicaciones = Arc::new(Ubicaciones::nueva(
        Arc::clone(&db),
        Some(Arc::clone(&outbox)),
    ));
    let movimientos = Arc::new(Movimientos::nueva(Arc::clone(&db), Some(outbox)));
    Contexto {
        _guard: guard,
        ubicaciones,
        movimientos,
        db,
    }
}

#[tokio::test]
async fn debe_absorber_stock_en_la_primera_ubicacion_y_transferir() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        let central = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "central", "nombre": "Bodega Central", "tipo": "bodega"}),
            )
            .await
            .expect("central");
        let central_id = central["id"].as_str().expect("id").to_string();

        let sucursal = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "sucursal", "nombre": "Sucursal Norte", "tipo": "sucursal"}),
            )
            .await
            .expect("sucursal");
        let sucursal_id = sucursal["id"].as_str().expect("id").to_string();

        crear_item(&ctx.db, ITEM, "SKU-UBI", 10, 1000).await;

        let detalle = ctx
            .ubicaciones
            .stock_por_item(EMPRESA, ITEM)
            .await
            .expect("stock item");
        assert_eq!(detalle["stock_total"], 10);
        assert_eq!(detalle["total_ubicaciones"], 10);
        assert_eq!(detalle["ubicaciones"][0]["stock"], 10);
        assert_eq!(
            detalle["ubicaciones"][0]["ubicacion_id"].as_str(),
            Some(central_id.as_str())
        );

        let traslado = ctx
            .ubicaciones
            .transferir(
                EMPRESA,
                None,
                &json!({
                    "item_id": ITEM,
                    "origen_id": central_id,
                    "destino_id": sucursal_id,
                    "cantidad": 4
                }),
            )
            .await
            .expect("traslado");
        assert_eq!(traslado["origen"]["stock"], 6);
        assert_eq!(traslado["destino"]["stock"], 4);

        let fijado = ctx
            .ubicaciones
            .fijar_stock(EMPRESA, &central_id, ITEM, &json!(20))
            .await
            .expect("fijar");
        assert_eq!(fijado["stock"], 20);
        assert_eq!(fijado["stock_total"], 24);

        let por_ubicacion = ctx
            .ubicaciones
            .stock_de_ubicacion(EMPRESA, &central_id)
            .await
            .expect("stock ubicacion");
        assert_eq!(por_ubicacion.len(), 1);
        assert_eq!(por_ubicacion[0]["sku"], "SKU-UBI");
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_un_traslado_sin_stock_suficiente() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        let a = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "bodega-a", "nombre": "Bodega A"}),
            )
            .await
            .expect("a");
        let b = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "bodega-b", "nombre": "Bodega B"}),
            )
            .await
            .expect("b");
        crear_item(&ctx.db, ITEM, "SKU-UBI-2", 2, 1000).await;
        let error = ctx
            .ubicaciones
            .transferir(
                EMPRESA,
                None,
                &json!({
                    "item_id": ITEM,
                    "origen_id": a["id"],
                    "destino_id": b["id"],
                    "cantidad": 3
                }),
            )
            .await
            .expect_err("stock");
        assert_eq!(error.codigo, "STOCK_UBICACION_INSUFICIENTE");
    })
    .await
}

#[tokio::test]
async fn debe_registrar_un_movimiento_de_entrada_y_listarlo() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        ctx.ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "principal", "nombre": "Principal", "tipo": "bodega"}),
            )
            .await
            .expect("ubicacion");
        crear_item(&ctx.db, ITEM, "SKU-MOV", 10, 1000).await;
        let movimiento = ctx
            .movimientos
            .crear(
                EMPRESA,
                &json!({
                    "tipo": "entrada",
                    "motivo": "compra",
                    "referencia": "FAC-1",
                    "lineas": [{"sku": "SKU-MOV", "cantidad": 5}]
                }),
                Some("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"),
            )
            .await
            .expect("movimiento");
        assert_eq!(movimiento["tipo"], "entrada");
        assert_eq!(movimiento["motivo"], "compra");
        assert_eq!(movimiento["lineas"][0]["stock_anterior"], 10);
        assert_eq!(movimiento["lineas"][0]["stock_nuevo"], 15);

        let stock: (i64,) = sqlx::query_as(
            "SELECT COALESCE(SUM(stock), 0)::bigint
               FROM inventory.item_stock_ubicacion WHERE item_id = $1::uuid",
        )
        .bind(ITEM)
        .fetch_one(ctx.db.pool())
        .await
        .expect("stock");
        assert_eq!(stock.0, 15);

        let por_ubicacion: i32 = sqlx::query_scalar(
            "SELECT stock FROM inventory.item_stock_ubicacion
              WHERE item_id = $1::uuid",
        )
        .bind(ITEM)
        .fetch_one(ctx.db.pool())
        .await
        .expect("stock ubicacion");
        assert_eq!(por_ubicacion, 15);

        let eventos: Vec<(String, serde_json::Value)> =
            sqlx::query_as("SELECT tipo, payload FROM inventory.outbox ORDER BY creado_en")
                .fetch_all(ctx.db.pool())
                .await
                .expect("outbox");
        assert_eq!(eventos.len(), 1);
        assert_eq!(eventos[0].0, "stock.updated");
        assert_eq!(eventos[0].1["data"]["items"][0]["sku"], "SKU-MOV");
        assert_eq!(eventos[0].1["data"]["items"][0]["stock_restante"], 15);

        let pagina = ctx
            .movimientos
            .listar(EMPRESA, &json!({"pagina": 1, "limite": 20}))
            .await
            .expect("listar");
        assert_eq!(pagina["total"], 1);
        assert_eq!(pagina["items"][0]["tipo"], "entrada");
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_una_salida_sin_stock_suficiente() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        crear_item(&ctx.db, ITEM, "SKU-MOV-2", 1, 1000).await;
        let error = ctx
            .movimientos
            .crear(
                EMPRESA,
                &json!({
                    "tipo": "salida",
                    "lineas": [{"sku": "SKU-MOV-2", "cantidad": 5}]
                }),
                None,
            )
            .await
            .expect_err("stock");
        assert_eq!(error.codigo, "STOCK_INSUFICIENTE");
    })
    .await
}

#[tokio::test]
async fn debe_crear_stock_inicial_en_la_ubicacion_predeterminada() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        ctx.ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "principal", "nombre": "Principal", "tipo": "bodega"}),
            )
            .await
            .expect("ubicacion");

        crear_item(&ctx.db, ITEM, "SKU-INICIAL", 7, 1000).await;

        let ubicacion_stock: i32 = sqlx::query_scalar(
            "SELECT stock FROM inventory.item_stock_ubicacion WHERE item_id = $1::uuid",
        )
        .bind(ITEM)
        .fetch_one(ctx.db.pool())
        .await
        .expect("stock inicial");
        assert_eq!(ubicacion_stock, 7);
    })
    .await
}

#[tokio::test]
async fn debe_fijar_stock_por_ubicacion_y_publicar_evento() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        let ubicacion = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "principal", "nombre": "Principal", "tipo": "bodega"}),
            )
            .await
            .expect("ubicacion");
        let ubicacion_id = ubicacion["id"].as_str().expect("id").to_string();
        crear_item(&ctx.db, ITEM, "SKU-AJUSTE", 0, 1000).await;

        ctx.ubicaciones
            .fijar_stock(EMPRESA, &ubicacion_id, ITEM, &json!(12))
            .await
            .expect("ajuste");

        let stock: (i64,) = sqlx::query_as(
            "SELECT COALESCE(SUM(stock), 0)::bigint
               FROM inventory.item_stock_ubicacion WHERE item_id = $1::uuid",
        )
        .bind(ITEM)
        .fetch_one(ctx.db.pool())
        .await
        .expect("stock");
        assert_eq!(stock.0, 12);

        let ubicacion_stock: i32 = sqlx::query_scalar(
            "SELECT stock FROM inventory.item_stock_ubicacion
              WHERE item_id = $1::uuid AND ubicacion_id = $2::uuid",
        )
        .bind(ITEM)
        .bind(&ubicacion_id)
        .fetch_one(ctx.db.pool())
        .await
        .expect("stock ubicacion");
        assert_eq!(ubicacion_stock, 12);

        let evento: (String, serde_json::Value) = sqlx::query_as(
            "SELECT tipo, payload FROM inventory.outbox ORDER BY creado_en DESC LIMIT 1",
        )
        .fetch_one(ctx.db.pool())
        .await
        .expect("evento");
        assert_eq!(evento.0, "stock.updated");
        assert_eq!(evento.1["data"]["tipo"], "ajuste_ubicacion");
        assert_eq!(evento.1["data"]["items"][0]["stock_restante"], 12);

        // Un lote vacío no debe publicar nada.
        let outbox = Outbox::nueva("inventory.outbox");
        let mut tx = ctx.db.transaccion().await.expect("tx");
        outbox
            .insertar_stock_updated(&mut tx, "sin-items", "ajuste", vec![])
            .await
            .expect("sin items");
        tx.commit().await.expect("commit");
        let eventos: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM inventory.outbox")
            .fetch_one(ctx.db.pool())
            .await
            .expect("eventos");
        assert_eq!(eventos, 1);
    })
    .await
}

#[tokio::test]
async fn debe_filtrar_movimientos_por_negocio() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        let negocio = "22222222-2222-4222-8222-222222222222";
        ctx.ubicaciones
            .crear(
                EMPRESA,
                Some(negocio),
                &json!({"codigo": "principal", "nombre": "Principal", "tipo": "bodega"}),
            )
            .await
            .expect("ubicacion");
        crear_item(&ctx.db, ITEM, "SKU-MOV-NEG", 10, 1000).await;
        sqlx::query("UPDATE item.items SET negocio_id = $1::uuid WHERE id = $2::uuid")
            .bind(negocio)
            .bind(ITEM)
            .execute(ctx.db.pool())
            .await
            .expect("negocio");
        ctx.movimientos
            .crear(
                EMPRESA,
                &json!({"tipo": "entrada", "lineas": [{"sku": "SKU-MOV-NEG", "cantidad": 2}]}),
                None,
            )
            .await
            .expect("movimiento");

        let pagina = ctx
            .movimientos
            .listar(EMPRESA, &json!({"negocio_id": negocio}))
            .await
            .expect("listar negocio");
        assert_eq!(pagina["total"], 1);

        let otro = ctx
            .movimientos
            .listar(
                EMPRESA,
                &json!({"negocio_id": "33333333-3333-4333-8333-333333333333"}),
            )
            .await
            .expect("listar otro");
        assert_eq!(otro["total"], 0);
    })
    .await
}

#[tokio::test]
async fn debe_actualizar_ubicaciones_respetando_el_negocio() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        let negocio = "22222222-2222-4222-8222-222222222222";
        let otra = "33333333-3333-4333-8333-333333333333";
        let ubicacion = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                Some(negocio),
                &json!({"codigo": "norte", "nombre": "Norte", "tipo": "bodega"}),
            )
            .await
            .expect("ubicacion");
        let id = ubicacion["id"].as_str().expect("id").to_string();
        crear_item(&ctx.db, ITEM, "SKU-UPD", 10, 1000).await;
        ctx.ubicaciones
            .fijar_stock(EMPRESA, &id, ITEM, &json!(5))
            .await
            .expect("stock");

        let error = ctx
            .ubicaciones
            .actualizar(EMPRESA, Some(otra), &id, &json!({"nombre": "Otra"}))
            .await
            .expect_err("otro negocio");
        assert_eq!(error.codigo, "NO_ENCONTRADO");

        let error = ctx
            .ubicaciones
            .actualizar(EMPRESA, Some(negocio), &id, &json!({"activo": false}))
            .await
            .expect_err("con stock");
        assert_eq!(error.codigo, "CONFLICTO");

        let actualizada = ctx
            .ubicaciones
            .actualizar(
                EMPRESA,
                Some(negocio),
                &id,
                &json!({"nombre": "Norte 2", "predeterminada": true}),
            )
            .await
            .expect("actualizar");
        assert_eq!(actualizada["nombre"], "Norte 2");
        assert_eq!(actualizada["predeterminada"], true);
    })
    .await
}

#[tokio::test]
async fn debe_actualizar_ubicaciones_y_rechazar_cambios_invalidos() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        let negocio = "22222222-2222-4222-8222-222222222222";
        let otra = "33333333-3333-4333-8333-333333333333";
        let ubicacion = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                Some(negocio),
                &json!({"codigo": "norte", "nombre": "Norte", "tipo": "bodega"}),
            )
            .await
            .expect("ubicacion");
        let id = ubicacion["id"].as_str().expect("id").to_string();
        crear_item(&ctx.db, ITEM, "SKU-UPD", 5, 1000).await;
        ctx.ubicaciones
            .fijar_stock(EMPRESA, &id, ITEM, &json!(5))
            .await
            .expect("stock");

        let error = ctx
            .ubicaciones
            .actualizar(EMPRESA, Some(otra), &id, &json!({"nombre": "Otra"}))
            .await
            .expect_err("otro negocio");
        assert_eq!(error.codigo, "NO_ENCONTRADO");

        let error = ctx
            .ubicaciones
            .actualizar(EMPRESA, Some(negocio), &id, &json!({"activo": false}))
            .await
            .expect_err("con stock");
        assert_eq!(error.codigo, "CONFLICTO");

        let actualizada = ctx
            .ubicaciones
            .actualizar(
                EMPRESA,
                Some(negocio),
                &id,
                &json!({"nombre": "Norte 2", "predeterminada": true}),
            )
            .await
            .expect("actualizar");
        assert_eq!(actualizada["nombre"], "Norte 2");

        let listado = ctx
            .ubicaciones
            .listar(EMPRESA, Some(negocio))
            .await
            .expect("listar negocio");
        assert_eq!(listado.len(), 1);
        let todas = ctx
            .ubicaciones
            .listar(EMPRESA, None)
            .await
            .expect("listar todas");
        assert!(!todas.is_empty());
    })
    .await
}

#[tokio::test]
async fn debe_rechazar_operaciones_invalidas_de_ubicaciones() {
    __core_engine_en_contexto(async {

        let ctx = preparar().await;
        let vacia = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "vacia", "nombre": "Vacía", "tipo": "bodega"}),
            )
            .await
            .expect("ubicacion");
        let vacia_id = vacia["id"].as_str().expect("id").to_string();
        crear_item(&ctx.db, ITEM, "SKU-INV", 5, 1000).await;

        let error = ctx
            .ubicaciones
            .transferir(
                EMPRESA,
                None,
                &json!({
                    "item_id": ITEM,
                    "origen_id": vacia_id,
                    "destino_id": vacia_id,
                    "cantidad": 1
                }),
            )
            .await
            .expect_err("mismo destino");
        assert_eq!(error.codigo, "TRASLADO_INVALIDO");

        let error = ctx
            .ubicaciones
            .stock_por_item(EMPRESA, "00000000-0000-4000-8000-000000000000")
            .await
            .expect_err("item inexistente");
        assert_eq!(error.codigo, "NO_ENCONTRADO");

        let error = ctx
            .ubicaciones
            .stock_de_ubicacion(EMPRESA, "00000000-0000-4000-8000-000000000000")
            .await
            .expect_err("ubicacion inexistente");
        assert_eq!(error.codigo, "NO_ENCONTRADO");

        sqlx::query(
            "INSERT INTO item.items (id, empresa_id, tipo, codigo, nombre, track_inventory, estado)
             VALUES ('33333333-3333-4333-8333-333333333333', $1::uuid, 'producto', 'SIN-INV', 'Sin inventario', false, 'activo')",
        )
        .bind(EMPRESA)
        .execute(ctx.db.pool())
        .await
        .expect("item sin inventario");
        let error = ctx
            .ubicaciones
            .fijar_stock(
                EMPRESA,
                &vacia_id,
                "33333333-3333-4333-8333-333333333333",
                &json!(1),
            )
            .await
            .expect_err("sin inventario");
        assert_eq!(error.codigo, "INVENTARIO_NO_APLICA");

        })
        .await
}

#[tokio::test]
async fn debe_revalidar_el_cupo_al_reactivar_una_ubicacion() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        let principal = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "principal-cupo", "nombre": "Principal", "tipo": "bodega"}),
            )
            .await
            .expect("principal");
        assert_eq!(principal["activo"], true);
        let bod02 = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "bod-02", "nombre": "Bodega 02", "tipo": "bodega"}),
            )
            .await
            .expect("bodega 02");
        let bod02_id = bod02["id"].as_str().expect("id").to_string();

        let desactivada = ctx
            .ubicaciones
            .actualizar(EMPRESA, None, &bod02_id, &json!({"activo": false}))
            .await
            .expect("desactivar bodega 02");
        assert_eq!(desactivada["activo"], false);

        // Con bodega 02 inactiva queda un cupo libre: se permite una tercera.
        let bod03 = ctx
            .ubicaciones
            .crear(
                EMPRESA,
                None,
                &json!({"codigo": "bod-03", "nombre": "Bodega 03", "tipo": "bodega"}),
            )
            .await
            .expect("bodega 03");
        let bod03_id = bod03["id"].as_str().expect("id").to_string();

        // Reactivar bodega 02 superaría el cupo gratuito de 2 almacenes activos.
        let error = ctx
            .ubicaciones
            .actualizar(EMPRESA, None, &bod02_id, &json!({"activo": true}))
            .await
            .expect_err("reactivación fuera de cupo");
        assert_eq!(error.codigo, "SUSCRIPCION_REQUERIDA");

        let activas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM inventory.ubicaciones WHERE empresa_id = $1::uuid AND activo",
        )
        .bind(EMPRESA)
        .fetch_one(ctx.db.pool())
        .await
        .expect("contar activas tras rechazo");
        assert_eq!(activas, 2);
        let sigue_inactiva: bool =
            sqlx::query_scalar("SELECT NOT activo FROM inventory.ubicaciones WHERE id = $1::uuid")
                .bind(&bod02_id)
                .fetch_one(ctx.db.pool())
                .await
                .expect("estado bodega 02");
        assert!(sigue_inactiva);

        // Si se libera cupo, la reactivación vuelve a permitirse.
        ctx.ubicaciones
            .actualizar(EMPRESA, None, &bod03_id, &json!({"activo": false}))
            .await
            .expect("desactivar bodega 03");
        let reactivada = ctx
            .ubicaciones
            .actualizar(EMPRESA, None, &bod02_id, &json!({"activo": true}))
            .await
            .expect("reactivar con cupo libre");
        assert_eq!(reactivada["activo"], true);
        let activas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM inventory.ubicaciones WHERE empresa_id = $1::uuid AND activo",
        )
        .bind(EMPRESA)
        .fetch_one(ctx.db.pool())
        .await
        .expect("contar activas final");
        assert_eq!(activas, 2);
    })
    .await
}

#[tokio::test]
async fn debe_aplicar_el_cupo_de_dos_almacenes_a_creaciones_concurrentes() {
    __core_engine_en_contexto(async {
        let ctx = preparar().await;
        let existentes_iniciales: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM inventory.ubicaciones WHERE empresa_id = $1::uuid AND activo",
        )
        .bind(EMPRESA)
        .fetch_one(ctx.db.pool())
        .await
        .expect("contar almacenes iniciales");
        let entrada_a = json!({"codigo": "simultanea-a", "nombre": "Bodega A", "tipo": "bodega"});
        let entrada_b = json!({"codigo": "simultanea-b", "nombre": "Bodega B", "tipo": "bodega"});
        let entrada_c = json!({"codigo": "simultanea-c", "nombre": "Bodega C", "tipo": "bodega"});
        let (a, b, c) = tokio::join!(
            ctx.ubicaciones.crear(EMPRESA, None, &entrada_a),
            ctx.ubicaciones.crear(EMPRESA, None, &entrada_b),
            ctx.ubicaciones.crear(EMPRESA, None, &entrada_c),
        );
        let resultados = [a, b, c];
        let creadas = resultados
            .iter()
            .filter(|resultado| resultado.is_ok())
            .count();
        let errores = resultados
            .iter()
            .filter_map(|resultado| resultado.as_ref().err())
            .map(|error| error.codigo.clone())
            .collect::<Vec<_>>();
        assert_eq!(
            creadas, 2,
            "existentes iniciales={existentes_iniciales}; errores={errores:?}"
        );
        assert_eq!(
            resultados
                .iter()
                .filter_map(|resultado| resultado.as_ref().err())
                .filter(|error| error.codigo == "SUSCRIPCION_REQUERIDA")
                .count(),
            1
        );

        let activas: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM inventory.ubicaciones WHERE empresa_id = $1::uuid AND activo",
        )
        .bind(EMPRESA)
        .fetch_one(ctx.db.pool())
        .await
        .expect("contar almacenes");
        assert_eq!(activas, 2);
    })
    .await
}

fn url_con_rol(url: &str, rol: &str, clave: &str) -> String {
    let (esquema, resto) = url.split_once("://").expect("url postgres");
    let (_, host_y_db) = resto.split_once('@').expect("credenciales en url");
    format!("{esquema}://{rol}:{clave}@{host_y_db}")
}

async fn preparar_rls_de_outbox(admin: &Db) {
    sqlx::raw_sql(
        r#"
        CREATE SCHEMA IF NOT EXISTS auth;
        CREATE OR REPLACE FUNCTION auth.jwt() RETURNS jsonb
          LANGUAGE sql STABLE
          AS $fn$ SELECT COALESCE(NULLIF(current_setting('request.jwt.claims', true), ''), '{}')::jsonb $fn$;
        CREATE OR REPLACE FUNCTION auth.rol() RETURNS text
          LANGUAGE sql STABLE
          AS $fn$ SELECT COALESCE(auth.jwt() ->> 'rol', 'anon') $fn$;
        DO $$
        BEGIN
          IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'inventory_rls_app') THEN
            CREATE ROLE inventory_rls_app LOGIN PASSWORD 'rls_only_pw' NOSUPERUSER NOBYPASSRLS;
          END IF;
          IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
            CREATE ROLE authenticated NOLOGIN;
          END IF;
        END $$;
        GRANT authenticated TO inventory_rls_app;
        GRANT USAGE ON SCHEMA auth, item, inventory TO inventory_rls_app;
        GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA item, inventory
          TO inventory_rls_app;
        GRANT USAGE ON SCHEMA auth TO authenticated;
        ALTER TABLE inventory.outbox ENABLE ROW LEVEL SECURITY;
        DROP POLICY IF EXISTS outbox_test_service ON inventory.outbox;
        CREATE POLICY outbox_test_service ON inventory.outbox
          FOR ALL TO authenticated
          USING (auth.rol() IN ('super_admin', 'admin'))
          WITH CHECK (auth.rol() IN ('super_admin', 'admin'));
        "#,
    )
    .execute(admin.pool())
    .await
    .expect("rls outbox");
}

#[tokio::test]
async fn debe_fijar_stock_con_contexto_empresario_bajo_rls_de_outbox() {
    __core_engine_en_contexto(async {
        let url = url().expect("TEST_DATABASE_URL");
        let _guard = provisionar(&url).await;
        let admin = db().await;
        preparar_rls_de_outbox(&admin).await;
        let app = Arc::new(
            Db::conectar(&url_con_rol(&url, "inventory_rls_app", "rls_only_pw"))
                .await
                .expect("db rls"),
        );
        let outbox = Arc::new(Outbox::nueva("inventory.outbox"));
        let ubicaciones = Arc::new(Ubicaciones::nueva(
            Arc::clone(&app),
            Some(Arc::clone(&outbox)),
        ));
        crear_item(&app, ITEM, "SKU-RLS-OUTBOX", 0, 1000).await;
        let ubicacion_id: String = sqlx::query_scalar(
            "SELECT id::text FROM inventory.ubicaciones
              WHERE empresa_id = $1::uuid AND activo ORDER BY predeterminada DESC LIMIT 1",
        )
        .bind(EMPRESA)
        .fetch_one(app.pool())
        .await
        .expect("ubicacion");

        let contexto = ContextoCorrelacion {
            request_id: "req-rls-outbox".to_string(),
            servicio: "inventory-service".to_string(),
            usuario_id: Some("aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa".to_string()),
            rol: Some("empresario".to_string()),
            tenant_id: Some(EMPRESA.to_string()),
            negocio_id: None,
        };
        let fijado = ejecutar_con_contexto(
            contexto.clone(),
            ubicaciones.fijar_stock(EMPRESA, &ubicacion_id, ITEM, &json!(7)),
        )
        .await
        .expect("fijar stock bajo rls");
        assert_eq!(fijado["stock"], 7);
        let eventos: i64 = sqlx::query_scalar(
            "SELECT COUNT(*)::bigint FROM inventory.outbox
              WHERE tipo = 'stock.updated'
                AND payload->'data'->'items'->0->>'sku' = 'SKU-RLS-OUTBOX'",
        )
        .fetch_one(app.pool())
        .await
        .expect("eventos");
        assert_eq!(eventos, 1);

        // El helper de outbox sólo eleva claims durante el INSERT y restaura los
        // del usuario para el resto de la transacción.
        let claims_tras_insert = ejecutar_con_contexto(contexto, async {
            let mut tx = app.transaccion().await.expect("tx");
            outbox
                .insertar_en_transaccion(&mut tx, "prueba", json!({}))
                .await
                .expect("outbox insert");
            let claims: String =
                sqlx::query_scalar("SELECT current_setting('request.jwt.claims', true)")
                    .fetch_one(&mut *tx)
                    .await
                    .expect("claims");
            tx.commit().await.expect("commit");
            claims
        })
        .await;
        assert!(
            claims_tras_insert.contains("\"rol\":\"empresario\""),
            "claims restaurados: {claims_tras_insert}"
        );
    })
    .await
}

fn __core_engine_contexto_pruebas() -> inventory_service::logs::ContextoCorrelacion {
    inventory_service::logs::ContextoCorrelacion {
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
    inventory_service::logs::ejecutar_con_contexto(__core_engine_contexto_pruebas(), futuro).await
}
