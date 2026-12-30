//! Contrato de roles gateway ↔ servicios y detección de políticas sombreadas
//! (R-GW-1, R-DS-3).

use api_gateway::policy::{encontrar_politica, politicas, Politica, ROLES};
use std::collections::BTreeSet;

const FUENTES: &[(&str, &str)] = &[
    (
        "orders-service",
        include_str!("../../orders-service/src/auth.rs"),
    ),
    (
        "stores-service",
        include_str!("../../stores-service/src/auth.rs"),
    ),
    (
        "inventory-service",
        include_str!("../../inventory-service/src/auth.rs"),
    ),
    (
        "item-service",
        include_str!("../../item-service/src/auth.rs"),
    ),
    (
        "pricing-service",
        include_str!("../../pricing-service/src/auth.rs"),
    ),
    (
        "finance-service",
        include_str!("../../finance-service/src/auth.rs"),
    ),
    (
        "logistics-service",
        include_str!("../../logistics-service/src/auth.rs"),
    ),
    (
        "field-service",
        include_str!("../../field-service/src/auth.rs"),
    ),
    (
        "identity-service",
        include_str!("../../identity-service/src/auth.rs"),
    ),
    (
        "analytics-service",
        include_str!("../../analytics-service/src/auth.rs"),
    ),
    (
        "commissions-service",
        include_str!("../../commissions-service/src/auth.rs"),
    ),
    (
        "market-intelligence-service",
        include_str!("../../market-intelligence-service/src/auth.rs"),
    ),
    (
        "storage-service",
        include_str!("../../storage-service/src/auth.rs"),
    ),
];

fn fuente(servicio: &str) -> &'static str {
    FUENTES
        .iter()
        .find(|(nombre, _)| *nombre == servicio)
        .map(|(_, texto)| *texto)
        .unwrap_or_else(|| panic!("servicio sin auth.rs en el contrato: {servicio}"))
}

/// Extrae los strings de un `pub const NOMBRE ... = [ ... ];` del fuente.
fn constante(servicio: &str, nombre: &str) -> BTreeSet<String> {
    let texto = fuente(servicio);
    let marca = format!("pub const {nombre}");
    let inicio = texto
        .find(&marca)
        .unwrap_or_else(|| panic!("no se encontro {marca} en {servicio}"));
    let resto = &texto[inicio + marca.len()..];
    let igual = resto.find('=').expect("constante sin =");
    let corchete = resto[igual..]
        .find('[')
        .unwrap_or_else(|| panic!("{marca} no es arreglo"));
    let desde = inicio + marca.len() + igual + corchete;
    let cierre = texto[desde..].find(']').expect("arreglo sin cierre") + desde;
    let mut roles = BTreeSet::new();
    let mut i = desde;
    while i < cierre {
        if let Some(rel) = texto[i..cierre].find('"') {
            let a = i + rel + 1;
            let b = a + texto[a..cierre].find('"').expect("string sin cierre");
            roles.insert(texto[a..b].to_string());
            i = b + 1;
        } else {
            break;
        }
    }
    assert!(!roles.is_empty(), "{marca} quedo vacia en {servicio}");
    roles
}

fn roles_efectivos(ruta: &str, metodo: &str) -> BTreeSet<String> {
    let politica = encontrar_politica(ruta, metodo)
        .unwrap_or_else(|| panic!("sin politica para {metodo} {ruta}"));
    assert_ne!(
        politica.patron.as_str(),
        "^/api/v2/",
        "{metodo} {ruta} cae en deny-by-default"
    );
    politica
        .roles
        .clone()
        .unwrap_or_else(|| panic!("{metodo} {ruta} es publica y se esperaba lista de roles"))
        .into_iter()
        .map(str::to_string)
        .collect()
}

/// Matriz mínima de contratos compartidos entre el borde y los servicios:
/// el gateway debe aplicar exactamente el mismo conjunto de roles base.
const MATRIZ: &[(&str, &str, &str, &str)] = &[
    (
        "/api/v2/catalog/items/abc/precio",
        "GET",
        "pricing-service",
        "ROLES_PRECIOS",
    ),
    (
        "/api/v2/catalog/items/abc/escalas",
        "PATCH",
        "pricing-service",
        "ROLES_PRECIOS",
    ),
    (
        "/api/v2/catalog/items/abc/tarifas",
        "POST",
        "pricing-service",
        "ROLES_PRECIOS",
    ),
    (
        "/api/v2/catalog/items/abc/cotizacion",
        "GET",
        "pricing-service",
        "ROLES_PRECIOS",
    ),
    (
        "/api/v2/catalog/listas-precio",
        "GET",
        "pricing-service",
        "ROLES_PRECIOS",
    ),
    (
        "/api/v2/catalog/promociones",
        "POST",
        "pricing-service",
        "ROLES_PRECIOS",
    ),
    (
        "/api/v2/catalog/cupones",
        "GET",
        "pricing-service",
        "ROLES_PRECIOS",
    ),
    (
        "/api/v2/catalog/series/abc",
        "PATCH",
        "item-service",
        "ROLES_CATALOGO",
    ),
    (
        "/api/v2/catalog/combos",
        "GET",
        "item-service",
        "ROLES_CATALOGO",
    ),
    (
        "/api/v2/admin/inventario",
        "GET",
        "inventory-service",
        "ROLES_INVENTARIO_ADMIN",
    ),
    (
        "/api/v2/admin/inventario/lotes",
        "POST",
        "inventory-service",
        "ROLES_INVENTARIO_ADMIN",
    ),
    (
        "/api/v2/admin/ubicaciones",
        "GET",
        "inventory-service",
        "ROLES_INVENTARIO",
    ),
    (
        "/api/v2/catalog/configuracion-inventario",
        "PUT",
        "inventory-service",
        "ROLES_INVENTARIO",
    ),
    (
        "/api/v2/comercio/gastos",
        "POST",
        "finance-service",
        "ROLES_COMERCIO",
    ),
    (
        "/api/v2/comercio/caja",
        "GET",
        "finance-service",
        "ROLES_COMERCIO",
    ),
    (
        "/api/v2/finanzas/kpis",
        "GET",
        "finance-service",
        "ROLES_FINANZAS",
    ),
    (
        "/api/v2/finanzas/asientos",
        "POST",
        "finance-service",
        "ROLES_FINANZAS",
    ),
    ("/api/v2/field/sync", "POST", "field-service", "ROLES_CAMPO"),
    (
        "/api/v2/empresarios/me/tiendas",
        "GET",
        "stores-service",
        "ROLES_TIENDAS_EMPRESA",
    ),
    (
        "/api/v2/vendedores/tienda",
        "POST",
        "stores-service",
        "ROLES_VENDEDOR",
    ),
];

#[test]
fn roles_canonicos_son_iguales_en_gateway_y_servicios() {
    let esperado: BTreeSet<String> = ROLES.iter().map(|rol| rol.to_string()).collect();
    for (servicio, texto) in FUENTES {
        if !texto.contains("pub const ROLES") {
            continue;
        }
        let roles = constante(servicio, "ROLES");
        assert_eq!(roles, esperado, "ROLES difiere en {servicio}");
    }
}

#[test]
fn constantes_compartidas_no_derivan_entre_servicios() {
    let compartidas: &[(&str, &[&str])] = &[
        (
            "ROLES_LOGISTICA",
            &[
                "identity-service",
                "logistics-service",
                "market-intelligence-service",
            ],
        ),
        (
            "ROLES_INVENTARIO_ADMIN",
            &["item-service", "inventory-service"],
        ),
        (
            "ROLES_AGENDA",
            &["analytics-service", "commissions-service"],
        ),
        (
            "ROLES_ORDEN",
            &["logistics-service", "market-intelligence-service"],
        ),
    ];
    for (nombre, servicios) in compartidas {
        let base = constante(servicios[0], nombre);
        for servicio in &servicios[1..] {
            assert_eq!(
                constante(servicio, nombre),
                base,
                "{nombre} difiere entre {} y {servicio}",
                servicios[0]
            );
        }
    }
    let logistica_gateway: BTreeSet<String> = api_gateway::policy::ROLES_LOGISTICA
        .iter()
        .map(|rol| rol.to_string())
        .collect();
    assert_eq!(
        logistica_gateway,
        constante("identity-service", "ROLES_LOGISTICA"),
        "ROLES_LOGISTICA del gateway difiere de identity-service"
    );
}

#[test]
fn matriz_gateway_coincide_con_constantes_roles_de_servicios() {
    for (ruta, metodo, servicio, nombre) in MATRIZ {
        assert_eq!(
            roles_efectivos(ruta, metodo),
            constante(servicio, nombre),
            "{metodo} {ruta} debe usar {servicio}::{nombre}"
        );
    }
}

#[test]
fn politicas_delegadas_documentadas_son_superconjunto_del_rol_base() {
    // El gateway es borde, no autorización de negocio: en estas familias el
    // servicio exige además permisos/capacidades o pertenencia; el gateway
    // solo garantiza que el rol base siempre pase y que los roles extra sean
    // los roles operativos con permiso posibles.
    let casos: &[(&str, &str, &str, &str)] = &[
        (
            "/api/v2/catalog/items",
            "GET",
            "item-service",
            "ROLES_CATALOGO",
        ),
        (
            "/api/v2/finanzas/comprobantes",
            "GET",
            "finance-service",
            "ROLES_FINANZAS",
        ),
        (
            "/api/v2/vendedores/me/ofertas",
            "GET",
            "stores-service",
            "ROLES_VENDEDOR",
        ),
        (
            // El personal de tienda con `ordenes.leer` accede a la cartera de
            // clientes en el ámbito de su tienda; finance-service conserva la
            // autorización fina en `Comercio::ambito`.
            "/api/v2/comercio/clientes",
            "GET",
            "finance-service",
            "ROLES_COMERCIO",
        ),
        (
            // El personal de tienda solo avanza estados si logistics-service
            // valida el permiso `logistica.ordenes.actualizar`.
            "/api/v2/orders/abc/estado",
            "PATCH",
            "logistics-service",
            "ROLES_ORDEN",
        ),
    ];
    for (ruta, metodo, servicio, nombre) in casos {
        let gateway = roles_efectivos(ruta, metodo);
        let base = constante(servicio, nombre);
        assert!(
            base.is_subset(&gateway),
            "{metodo} {ruta}: el gateway debe permitir al menos {servicio}::{nombre}"
        );
    }
    let capacidades = roles_efectivos("/api/v2/empresas/abc/negocios/def/capacidades", "GET");
    let todos: BTreeSet<String> = ROLES.iter().map(|rol| rol.to_string()).collect();
    assert_eq!(
        capacidades, todos,
        "capacidades se delega a identity con todos los roles"
    );
}

#[test]
fn reglas_especificas_no_quedan_sombreadas_por_reglas_generales() {
    let admin_devoluciones = roles_efectivos("/api/v2/admin/devoluciones/abc/aprobar", "POST");
    assert_eq!(
        admin_devoluciones,
        ["platform_admin", "super_admin"]
            .into_iter()
            .map(str::to_string)
            .collect()
    );
    let devoluciones = roles_efectivos("/api/v2/orders/abc/devoluciones", "GET");
    assert!(devoluciones.contains("super_admin"));
    assert!(devoluciones.contains("comprador"));
}

fn expandir(patron: &str) -> Vec<String> {
    let mut base = patron.trim_start_matches('^').to_string();
    if base.ends_with('$') {
        base.pop();
    }
    let mut variantes = Vec::new();
    for reemplazo in ["/x", "/x/y", "/"] {
        let mut s = base.replace("(/|$)", reemplazo);
        // Alternancias simples: tomar la primera opción.
        while let Some(ini) = s.find('(') {
            let Some(fin_rel) = s[ini..].find(')') else {
                break;
            };
            let fin = ini + fin_rel;
            let primera = s[ini + 1..fin].split('|').next().unwrap_or("").to_string();
            s.replace_range(ini..=fin, &primera);
        }
        s = s.replace("[^/]+", "abc").replace("\\.", ".");
        if !variantes.contains(&s) {
            variantes.push(s);
        }
    }
    variantes
}

#[test]
fn ninguna_politica_explicita_es_inalcanzable() {
    let mut inalcanzables = Vec::new();
    for (indice, politica) in politicas().iter().enumerate() {
        if politica.patron.as_str() == "^/api/v2/" {
            continue;
        }
        let metodos: Vec<String> = if politica.metodos.contains(&"*") {
            ["GET", "POST", "PATCH", "PUT", "DELETE"]
                .into_iter()
                .map(str::to_string)
                .collect()
        } else {
            politica.metodos.iter().map(|m| m.to_string()).collect()
        };
        let mut alcanzada = false;
        'outer: for ruta in expandir(politica.patron.as_str()) {
            for metodo in &metodos {
                if let Some(encontrada) = encontrar_politica(&ruta, metodo) {
                    if std::ptr::eq(encontrada, politica as &Politica) {
                        alcanzada = true;
                        break 'outer;
                    }
                }
            }
        }
        if !alcanzada {
            inalcanzables.push(format!("#{indice} {}", politica.patron.as_str()));
        }
    }
    assert!(
        inalcanzables.is_empty(),
        "politicas explicitas inalcanzables/sombreadas:\n{}",
        inalcanzables.join("\n")
    );
}
