//! Políticas de acceso por ruta/rol en el borde (R-GW-1, R-GW-3).
//!
//! Deny-by-default: toda ruta `/api/v2/*` no declarada exige un token válido
//! pero no concede roles. Las rutas públicas declaran `roles: None`.

use regex::Regex;
use std::sync::OnceLock;

pub const SUPER_ADMIN: &str = "super_admin";
pub const PLATFORM_ADMIN: &str = "platform_admin";
pub const EMPRESARIO: &str = "empresario";
pub const VENDEDOR: &str = "vendedor";
pub const COMPRADOR: &str = "comprador";
pub const LOGISTICA: &str = "logistica";
pub const COORDINADOR: &str = "coordinador";
pub const SUPERVISOR: &str = "supervisor";
pub const OPERATIVO: &str = "operativo";

pub const ROLES: [&str; 9] = [
    SUPER_ADMIN,
    PLATFORM_ADMIN,
    EMPRESARIO,
    VENDEDOR,
    COMPRADOR,
    LOGISTICA,
    COORDINADOR,
    SUPERVISOR,
    OPERATIVO,
];
pub const ROLES_LOGISTICA: [&str; 6] = [
    EMPRESARIO,
    PLATFORM_ADMIN,
    LOGISTICA,
    COORDINADOR,
    SUPERVISOR,
    OPERATIVO,
];

#[derive(Debug)]
pub struct Politica {
    pub patron: Regex,
    pub metodos: Vec<&'static str>,
    /// `None` = pública; `Some(lista)` = roles permitidos.
    pub roles: Option<Vec<&'static str>>,
}

fn p(patron: &str, metodos: &[&'static str], roles: Option<Vec<&'static str>>) -> Politica {
    Politica {
        patron: Regex::new(patron).expect("regex de politica"),
        metodos: metodos.to_vec(),
        roles,
    }
}

pub fn politicas() -> &'static [Politica] {
    static POLITICAS: OnceLock<Vec<Politica>> = OnceLock::new();
    POLITICAS.get_or_init(|| {
        let todos = ROLES.to_vec();
        vec![
            p(r"^/api/v2/auth/registro$", &["POST"], None),
            p(r"^/api/v2/auth/login$", &["POST"], None),
            p(r"^/api/v2/auth/refresh$", &["POST"], None),
            p(r"^/api/v2/auth/token$", &["POST"], None),
            p(r"^/api/v2/auth/restablecer-contrasena$", &["POST"], None),
            p(r"^/api/v2/auth/restablecer-contrasena/confirmar$", &["POST"], None),
            p(r"^/api/v2/auth/verificar-correo$", &["POST"], None),
            p(r"^/api/v2/auth/reenviar-verificacion$", &["POST"], None),
            p(r"^/api/v2/pagos/webhook$", &["POST"], None),
            p(r"^/api/v2/pagos/(tilopay|pagadito)/webhook$", &["POST"], None),
            p(r"^/api/v2/auth/mfa(/|$)", &["POST"], Some(todos.clone())),
            p(r"^/api/v2/auth/sesiones(/|$)", &["GET", "DELETE"], Some(todos.clone())),
            p(r"^/api/v2/packs(/|$)", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/packs/[^/]+/[^/]+/regiones$", &["PUT"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/packs$", &["POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(
                r"^/api/v2/regiones-tributarias$",
                &["GET"],
                Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR]),
            ),
            p(r"^/api/v2/packs/(modelos-operacion|verticales)(/|$)", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            // ADR-0059: POST /packs/verticales está retirado; solo queda el alta de modelos.
            p(r"^/api/v2/packs/modelos-operacion(/|$)", &["POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/configuracion/sitio$", &["GET"], None),
            p(r"^/api/v2/configuracion/sitio$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/catalog/items(/|$)", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/catalog/(configuracion-inventario|escanear|combos|inventario)(/|$)", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/catalog/(listas-precio|promociones)(/|$)", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/catalog/series(/|$)", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/catalog/items/[^/]+/(precio|escalas|tarifas|cotizacion)(/|$)", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/tiendas/[^/]+/slug$", &["PATCH"], Some(vec![VENDEDOR, EMPRESARIO])),
            p(r"^/api/v2/tiendas/[^/]+/logo$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, VENDEDOR, EMPRESARIO])),
            p(r"^/api/v2/tiendas/[^/]+/background$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, VENDEDOR, EMPRESARIO])),
            p(r"^/api/v2/tiendas/[^/]+/personalizacion$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, VENDEDOR, EMPRESARIO])),
            p(r"^/api/v2/tiendas/[^/]+/contenido$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, VENDEDOR, EMPRESARIO])),
            p(r"^/api/v2/tiendas/[^/]+/tema\.css$", &["GET"], None),
            p(r"^/api/v2/tiendas/[^/]+$", &["GET"], None),
            p(r"^/api/v2/tiendas/[^/]+$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, VENDEDOR, EMPRESARIO])),
            p(r"^/api/v2/usuarios/[^/]+/avatar$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR])),
            p(r"^/api/v2/usuarios/[^/]+$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR])),
            p(r"^/api/v2/usuarios(/|$)", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/auth/crear-usuario$", &["POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/empresas$", &["POST"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/logistics/companies$", &["POST"], Some(vec![EMPRESARIO, VENDEDOR])),
            p(r"^/api/v2/empresas/[^/]+/partes(/|$)", &["GET", "POST", "PATCH", "DELETE"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/empresas/[^/]+/extensiones(/|$)", &["GET", "POST", "PATCH", "PUT", "DELETE"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/empresas/[^/]+/logistica$", &["PATCH"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/empresas/[^/]+/perfil$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/admin/proveedores-pago(/|$)", &["GET", "POST", "PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/empresas/[^/]+/configuracion-pagos$", &["GET", "PUT"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/empresas/[^/]+/estado$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/empresas/[^/]+/exportacion$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/empresas/[^/]+/eliminacion/purgar$", &["POST"], Some(vec![SUPER_ADMIN])),
            p(r"^/api/v2/empresas/[^/]+/eliminacion$", &["GET", "POST", "DELETE"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/empresas/[^/]+/tipo$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/empresas/[^/]+/vendedores$", &["POST", "GET"], Some(vec![EMPRESARIO])),
            // El manifiesto de features es necesario para la navegación del
            // personal invitado; identity-service valida la membresía activa.
            p(r"^/api/v2/empresas/[^/]+/features$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/empresas/[^/]+/negocios/[^/]+/features$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            // La capacidad fina por negocio se valida en identity-service.
            p(r"^/api/v2/empresas/[^/]+/negocios/[^/]+/capacidades(/|$)", &["GET", "PATCH"], Some(todos.clone())),
            p(r"^/api/v2/empresas/[^/]+/negocios(/|$)", &["GET", "POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/empresas/[^/]+/negocios/[^/]+/plantillas$", &["POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/empresas/[^/]+/negocios/[^/]+/estado$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/empresas/[^/]+/negocios/[^/]+$", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/negocios/plantillas$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/empresas/[^/]+/personal/[^/]+/transferir$", &["POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            // La autorización fina de roles, puestos e invitaciones vive en
            // identity-service: un rol de negocio puede administrar su negocio
            // aunque su rol global no sea `empresario`.
            p(r"^/api/v2/empresas/[^/]+/(roles|puestos|permisos|asignaciones-personal|invitaciones/personal)(/|$)", &["GET", "POST", "PATCH", "DELETE"], Some(todos.clone())),
            p(r"^/api/v2/empresas/[^/]+/invitaciones/tienda(/|$)", &["GET", "POST"], Some(todos.clone())),
            p(r"^/api/v2/incorporaciones/tienda/[^/]+$", &["GET"], None),
            p(r"^/api/v2/incorporaciones/tienda/[^/]+/aceptar$", &["POST"], None),
            p(r"^/api/v2/incorporaciones/tienda/[^/]+/aceptar-existente$", &["POST"], Some(todos.clone())),
            p(r"^/api/v2/incorporaciones/[^/]+$", &["GET"], None),
            p(r"^/api/v2/incorporaciones/[^/]+/aceptar$", &["POST"], None),
            p(r"^/api/v2/incorporaciones/[^/]+/aceptar-existente$", &["POST"], Some(todos.clone())),
            p(r"^/api/v2/tienda/items/[^/]+/resenas$", &["GET"], None),
            p(r"^/api/v2/comprador/(resenas|favoritos)(/|$)", &["GET", "POST", "PATCH", "DELETE"], Some(vec![COMPRADOR])),
            p(r"^/api/v2/empresas/[^/]+/slug$", &["PATCH"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/empresas/", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR])),
            p(r"^/api/v2/auth/me$", &["GET"], None),
            p(r"^/api/v2/auth/logout$", &["POST"], Some(todos.clone())),
            p(r"^/api/v2/auth/negocio-activo$", &["POST"], Some(todos.clone())),
            p(r"^/api/v2/auth/negocios$", &["GET"], Some(todos.clone())),
            p(r"^/api/v2/auth/(cambiar-contrasena|vincular-personal)$", &["POST"], Some(todos.clone())),
            p(r"^/api/v2/vendedores/(me/ventas|me/liquidaciones)$", &["GET"], Some(vec![VENDEDOR])),
            p(r"^/api/v2/vendedores/me/dispersion$", &["GET"], Some(vec![VENDEDOR])),
            p(r"^/api/v2/empresarios/me/liquidaciones$", &["GET"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/empresarios/me/dispersion$", &["GET"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/admin/dispersion(/|$)", &["GET", "POST", "PATCH", "PUT"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/empresarios/me/reportes/negocios$", &["GET"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/analytics/plataforma$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/analytics(/|$)", &["GET", "POST", "PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/admin/notifications/webhooks(/|$)", &["GET", "POST", "PATCH", "DELETE"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/admin/notifications(/|$)", &["GET", "PUT", "POST", "PATCH", "DELETE"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/empresarios/me/ventas$", &["GET"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/empresarios/me/tiendas$", &["GET"], Some(vec![EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/empresarios/me/envios(/|$)", &["GET", "POST"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/logistica/reportes$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(
                r"^/api/v2/logistica/configuracion$",
                &["GET", "PATCH"],
                Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO]),
            ),
            p(
                r"^/api/v2/logistica/zonas(/|$)",
                &["GET", "POST", "PATCH", "DELETE"],
                Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO]),
            ),
            p(r"^/api/v2/envios/[^/]+/estado$", &["PATCH"], Some(vec![SUPER_ADMIN, EMPRESARIO, PLATFORM_ADMIN, LOGISTICA, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/envios/[^/]+/prueba-entrega$", &["POST"], Some(vec![SUPER_ADMIN, EMPRESARIO, PLATFORM_ADMIN, LOGISTICA, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/vendedores/tienda$", &["POST"], Some(vec![VENDEDOR, EMPRESARIO])),
            p(r"^/api/v2/vendedores/", &["GET", "POST", "PATCH", "PUT", "DELETE"], Some(vec![VENDEDOR, EMPRESARIO, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/orders$", &["POST"], Some(vec![COMPRADOR])),
            p(r"^/api/v2/orders$", &["GET"], Some(vec![COMPRADOR])),
            p(r"^/api/v2/orders/cotizaciones$", &["POST"], Some(vec![EMPRESARIO, VENDEDOR])),
            p(r"^/api/v2/orders/vendedor$", &["POST"], Some(vec![EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/orders/[^/]+/estado$", &["PATCH", "POST"], Some(vec![SUPER_ADMIN, EMPRESARIO, VENDEDOR, PLATFORM_ADMIN, LOGISTICA, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/orders/[^/]+/cotizacion/enviar$", &["POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR])),
            p(r"^/api/v2/orders/[^/]+/cotizacion/(aceptar|rechazar)$", &["POST"], Some(vec![COMPRADOR])),
            p(r"^/api/v2/orders/admin/todas$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/orders/vendedor/mis-ventas$", &["GET"], Some(vec![VENDEDOR])),
            p(r"^/api/v2/orders/vendedor/comisiones$", &["GET"], Some(vec![SUPER_ADMIN, VENDEDOR, PLATFORM_ADMIN])),
            p(r"^/api/v2/orders/tienda/[^/]+$", &["GET"], Some(vec![SUPER_ADMIN, EMPRESARIO, VENDEDOR, PLATFORM_ADMIN, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/orders/empresa/resumen$", &["GET"], Some(vec![SUPER_ADMIN, EMPRESARIO, PLATFORM_ADMIN])),
            p(r"^/api/v2/orders/empresa$", &["GET"], Some(vec![SUPER_ADMIN, EMPRESARIO, PLATFORM_ADMIN])),
            p(r"^/api/v2/orders/empresa$", &["POST"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/orders/[^/]+/timeline$", &["GET"], Some(vec![SUPER_ADMIN, EMPRESARIO, COMPRADOR, VENDEDOR, PLATFORM_ADMIN, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/orders/[^/]+$", &["GET"], Some(vec![SUPER_ADMIN, EMPRESARIO, COMPRADOR, VENDEDOR, PLATFORM_ADMIN, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/carrito", &["GET", "POST", "PATCH", "DELETE"], Some(vec![COMPRADOR])),
            p(r"^/api/v2/storage/public/objetos/[^/]+$", &["GET", "HEAD"], None),
            p(r"^/api/v2/storage/bucket$", &["POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/storage/", &["*"], Some(todos.clone())),
            p(r"^/api/v2/api-keys(/|$)", &["GET", "POST", "DELETE"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/onboarding(/|$)", &["GET", "POST"], Some(vec![EMPRESARIO])),
            p(r"^/api/v2/plataforma(/|$)", &["GET", "POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/admin/plataforma(/|$)", &["GET", "POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/admin/inventario(/|$)", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/admin/ubicaciones(/|$)", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/admin/", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            // Cartera de clientes del POS: el personal de tienda con
            // `ordenes.leer` opera sobre el ámbito de su tienda (finance-service).
            p(r"^/api/v2/comercio/clientes(/|$)", &["GET", "POST", "PATCH", "DELETE"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/comercio/", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR])),
            p(r"^/api/v2/finanzas/comprobantes$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/finanzas/comprobantes$", &["POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/finanzas/comprobantes/[^/]+/pdf$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/finanzas/", &["*"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/field/", &["*"], Some(vec![SUPER_ADMIN, EMPRESARIO, PLATFORM_ADMIN, LOGISTICA, COORDINADOR, SUPERVISOR, OPERATIVO])),
            p(r"^/api/v2/inteligencia/me/", &["GET"], Some(vec![VENDEDOR, PLATFORM_ADMIN])),
            p(r"^/api/v2/inteligencia/", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/inteligencia/ventas/registrar$", &["POST"], Some(vec![VENDEDOR, EMPRESARIO, SUPER_ADMIN, PLATFORM_ADMIN])),
            // Superficies que ya existían en los servicios pero no tenían
            // política de borde.
            p(r"^/api/v2/fidelizacion/mis-", &["GET", "POST"], Some(vec![COMPRADOR])),
            p(r"^/api/v2/fidelizacion(/|$)", &["GET", "PUT", "POST", "PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/contratos(/|$)", &["GET", "POST", "PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/suscripciones(/|$)", &["GET", "POST"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/mesas(/|$)", &["GET", "POST", "PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR])),
            p(r"^/api/v2/comandas(/|$)", &["GET", "POST", "PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO, VENDEDOR])),
            p(r"^/api/v2/pedidos/[^/]+/entregas-digitales$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, COMPRADOR])),
            p(r"^/api/v2/entregas-digitales/[^/]+$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, COMPRADOR])),
            p(r"^/api/v2/orders/[^/]+/devoluciones$", &["GET", "POST"], Some(vec![SUPER_ADMIN, COMPRADOR, EMPRESARIO, PLATFORM_ADMIN])),
            p(r"^/api/v2/admin/devoluciones(/|$)", &["GET", "POST", "PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/catalog/cupones(/|$)", &["GET", "POST", "PATCH", "DELETE"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            p(r"^/api/v2/admin/resenas(/|$)", &["PATCH"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN])),
            p(r"^/api/v2/exportaciones/[^/]+/descarga$", &["GET"], Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])),
            // Deny-by-default.
            p(r"^/api/v2/", &["*"], Some(Vec::new())),
        ]
    })
}

/// Especificidad estática de una política: más caracteres literales de ruta
/// gana sobre patrones genéricos (independientemente del orden del arreglo).
/// Ante empate se conserva la primera declarada, pero el test de contrato
/// impide empates con roles distintos.
fn especificidad(politica: &Politica) -> (usize, usize) {
    let patron = politica.patron.as_str();
    let literales = patron
        .chars()
        .filter(|caracter| {
            caracter.is_ascii_alphanumeric() || matches!(caracter, '/' | '-' | '_' | '.')
        })
        .count();
    (literales, patron.len())
}

/// Política más específica que coincide con ruta+método; `None` si no aplica.
/// Evalúa todas las coincidencias en lugar de quedarse con la primera para que
/// una regla específica nunca quede sombreada por una general.
pub fn encontrar_politica(ruta: &str, metodo: &str) -> Option<&'static Politica> {
    let metodo_mayuscula = metodo.to_uppercase();
    politicas()
        .iter()
        .enumerate()
        .filter(|(_, politica)| {
            politica.patron.is_match(ruta)
                && (politica.metodos.contains(&metodo_mayuscula.as_str())
                    || politica.metodos.contains(&"*"))
        })
        .max_by_key(|(indice, politica)| (especificidad(politica), std::cmp::Reverse(*indice)))
        .map(|(_, politica)| politica)
}

fn regex_a_etiqueta(patron: &str) -> String {
    static GRUPO: OnceLock<Regex> = OnceLock::new();
    let mut etiqueta = patron.trim_start_matches('^').to_string();
    etiqueta = etiqueta.replace("(/|$)", "/*");
    if let Some(sin_fin) = etiqueta.strip_suffix('$') {
        etiqueta = sin_fin.to_string();
    }
    etiqueta = etiqueta.replace("[^/]+", ":id");
    let grupo = GRUPO.get_or_init(|| Regex::new(r"\([^()]*\)").expect("regex de grupo"));
    etiqueta = grupo.replace_all(&etiqueta, ":param").to_string();
    etiqueta = etiqueta.replace("\\.", ".");
    if etiqueta.ends_with('/') {
        etiqueta.push('*');
    }
    etiqueta
}

/// Etiqueta canónica de una política explícita. El catch-all deny-by-default
/// devuelve `None` para que el borde use un label fijo.
pub fn etiqueta_de_politica(politica: &Politica) -> Option<String> {
    if politica.patron.as_str() == "^/api/v2/" {
        return None;
    }
    Some(regex_a_etiqueta(politica.patron.as_str()))
}

/// Etiqueta estable de una ruta `/api/v2/**` que coincide con una política
/// explícita; `None` si cae en el catch-all o no pertenece a `/api/v2`.
pub fn etiqueta_ruta(ruta: &str, metodo: &str) -> Option<String> {
    let politica = encontrar_politica(ruta, metodo)?;
    etiqueta_de_politica(politica)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_marcar_publicas_y_denegar_por_defecto() {
        assert!(encontrar_politica("/api/v2/auth/login", "POST")
            .expect("login")
            .roles
            .is_none());
        assert!(encontrar_politica("/api/v2/pagos/webhook", "POST")
            .expect("webhook")
            .roles
            .is_none());
        assert_eq!(
            encontrar_politica("/api/v2/ruta-inexistente", "GET")
                .expect("deny")
                .roles
                .as_ref()
                .map(Vec::len),
            Some(0)
        );
        assert_eq!(
            encontrar_politica("/api/v2/scheduling/citas", "GET")
                .expect("deny")
                .roles
                .as_ref()
                .map(Vec::len),
            Some(0)
        );
    }

    #[test]
    fn debe_generar_etiquetas_de_ruta_estables_y_acotadas() {
        let uuid = "123e4567-e89b-12d3-a456-426614174000";
        for ruta in [
            "/api/v2/orders/123/estado".to_string(),
            "/api/v2/orders/abc/estado".to_string(),
            format!("/api/v2/orders/{uuid}/estado"),
        ] {
            assert_eq!(
                etiqueta_ruta(&ruta, "PATCH").as_deref(),
                Some("/api/v2/orders/:id/estado")
            );
        }
        assert_eq!(
            etiqueta_ruta("/api/v2/tiendas/mi-tienda", "GET").as_deref(),
            Some("/api/v2/tiendas/:id")
        );
        assert_eq!(
            etiqueta_ruta("/api/v2/tiendas/mi-tienda/tema.css", "GET").as_deref(),
            Some("/api/v2/tiendas/:id/tema.css")
        );
        assert_eq!(
            etiqueta_ruta("/api/v2/catalog/items/abc", "GET").as_deref(),
            Some("/api/v2/catalog/items/*")
        );
        assert_eq!(
            etiqueta_ruta("/api/v2/empresas/e-1/negocios", "GET").as_deref(),
            Some("/api/v2/empresas/:id/negocios/*")
        );
        assert_eq!(etiqueta_ruta("/api/v2/ruta-inexistente", "GET"), None);
        for indice in 0..10_000 {
            let ruta = format!("/api/v2/desconocido-{indice}/{:x}", indice * 7919);
            assert_eq!(etiqueta_ruta(&ruta, "GET"), None);
        }
        for politica in politicas() {
            if let Some(etiqueta) = etiqueta_de_politica(politica) {
                for prohibido in ["[^/]", "(", ")", "^", "$", "\\"] {
                    assert!(
                        !etiqueta.contains(prohibido),
                        "etiqueta con sintaxis regex: {etiqueta}"
                    );
                }
            }
        }
    }

    #[test]
    fn debe_respetar_el_metodo() {
        // `GET /auth/login` no está declarada: cae en deny-by-default (sin roles).
        let por_defecto = encontrar_politica("/api/v2/auth/login", "GET").expect("deny");
        assert_eq!(por_defecto.roles.as_ref().map(Vec::len), Some(0));
        assert!(encontrar_politica("/api/v2/orders", "POST").is_some());
    }

    #[test]
    fn debe_denegar_por_defecto_y_asignar_roles() {
        let spec: serde_json::Value =
            serde_json::from_str(include_str!("../../../docs/api/core-engine.openapi.json"))
                .expect("openapi publico");
        let mut sin_politica = Vec::new();
        let mut en_catch_all = Vec::new();
        for (ruta, operaciones) in spec["paths"].as_object().expect("paths") {
            for metodo in operaciones.as_object().expect("metodos").keys() {
                let politica =
                    encontrar_politica(ruta, metodo.to_uppercase().as_str()).expect("politica");
                if matches!(&politica.roles, Some(roles) if roles.is_empty()) {
                    sin_politica.push(format!("{} {}", metodo.to_uppercase(), ruta));
                }
                if politica.patron.as_str() == "^/api/v2/" {
                    en_catch_all.push(format!("{} {}", metodo.to_uppercase(), ruta));
                }
            }
        }
        assert!(
            sin_politica.is_empty(),
            "operaciones publicas sin politica de rol:\n{}",
            sin_politica.join("\n")
        );
        assert!(
            en_catch_all.is_empty(),
            "operaciones OpenAPI que solo caen en el catch-all:\n{}",
            en_catch_all.join("\n")
        );
    }

    #[test]
    fn debe_asignar_los_roles_esperados() {
        let politica = encontrar_politica("/api/v2/finanzas/resumen", "GET").expect("finanzas");
        assert_eq!(
            politica.roles,
            Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])
        );
        let media = encontrar_politica("/api/v2/storage/public/objetos/abc", "GET").expect("media");
        assert!(media.roles.is_none());
        let series = encontrar_politica("/api/v2/catalog/series/abc", "PATCH").expect("series");
        assert_eq!(
            series.roles,
            Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])
        );
        let negocios =
            encontrar_politica("/api/v2/empresas/e-1/negocios", "POST").expect("negocios");
        assert_eq!(
            negocios.roles,
            Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])
        );
        let renombrar =
            encontrar_politica("/api/v2/empresas/e-1/negocios/n-1", "PATCH").expect("renombrar");
        assert_eq!(
            renombrar.roles,
            Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])
        );
        let estado = encontrar_politica("/api/v2/empresas/e-1/estado", "PATCH").expect("estado");
        assert_eq!(estado.roles, Some(vec![SUPER_ADMIN, PLATFORM_ADMIN]));
        let purgar =
            encontrar_politica("/api/v2/empresas/e-1/eliminacion/purgar", "POST").expect("purgar");
        assert_eq!(purgar.roles, Some(vec![SUPER_ADMIN]));
        let capacidades =
            encontrar_politica("/api/v2/empresas/e-1/negocios/n-1/capacidades", "PATCH")
                .expect("capacidades negocio");
        assert_eq!(capacidades.roles.as_ref().map(Vec::len), Some(ROLES.len()));
        let features_empresa =
            encontrar_politica("/api/v2/empresas/e-1/features", "GET").expect("features empresa");
        assert!(features_empresa
            .roles
            .as_deref()
            .unwrap_or(&[])
            .contains(&OPERATIVO));
        let features_negocio =
            encontrar_politica("/api/v2/empresas/e-1/negocios/n-1/features", "GET")
                .expect("features negocio");
        assert!(features_negocio
            .roles
            .as_deref()
            .unwrap_or(&[])
            .contains(&OPERATIVO));
        let plan =
            encontrar_politica("/api/v2/plataforma/suscripciones", "POST").expect("plataforma");
        assert_eq!(
            plan.roles,
            Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])
        );
        let admin_plan = encontrar_politica("/api/v2/admin/plataforma/suscripciones", "GET")
            .expect("admin plataforma");
        assert_eq!(admin_plan.roles, Some(vec![SUPER_ADMIN, PLATFORM_ADMIN]));
        let webhooks =
            encontrar_politica("/api/v2/admin/notifications/webhooks", "POST").expect("webhooks");
        assert_eq!(
            webhooks.roles,
            Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])
        );
        let dispersion =
            encontrar_politica("/api/v2/admin/dispersion/payouts", "GET").expect("dispersion");
        assert_eq!(dispersion.roles, Some(vec![SUPER_ADMIN, PLATFORM_ADMIN]));
        let plantillas = encontrar_politica("/api/v2/admin/notifications/plantillas", "PUT")
            .expect("plantillas");
        assert_eq!(plantillas.roles, Some(vec![SUPER_ADMIN, PLATFORM_ADMIN]));
        let negocio_activo =
            encontrar_politica("/api/v2/auth/negocio-activo", "POST").expect("negocio-activo");
        assert_eq!(
            negocio_activo.roles.as_ref().map(Vec::len),
            Some(ROLES.len())
        );
        let cotizacion =
            encontrar_politica("/api/v2/orders/cotizaciones", "POST").expect("cotizaciones");
        assert_eq!(cotizacion.roles, Some(vec![EMPRESARIO, VENDEDOR]));
        let venta_vendedor =
            encontrar_politica("/api/v2/orders/vendedor", "POST").expect("venta vendedor");
        assert_eq!(
            venta_vendedor.roles,
            Some(vec![
                EMPRESARIO,
                VENDEDOR,
                COORDINADOR,
                SUPERVISOR,
                OPERATIVO
            ])
        );
        let comprobantes =
            encontrar_politica("/api/v2/finanzas/comprobantes", "GET").expect("comprobantes");
        assert!(comprobantes.roles.as_ref().unwrap().contains(&OPERATIVO));
        let comprobante_pdf = encontrar_politica("/api/v2/finanzas/comprobantes/c-1/pdf", "GET")
            .expect("comprobante PDF");
        assert!(comprobante_pdf.roles.as_ref().unwrap().contains(&OPERATIVO));
        let factura_directa =
            encontrar_politica("/api/v2/finanzas/comprobantes", "POST").expect("emitir");
        assert!(factura_directa.roles.as_ref().unwrap().contains(&OPERATIVO));
        let anular =
            encontrar_politica("/api/v2/finanzas/comprobantes/c-1/anular", "POST").expect("anular");
        assert_eq!(
            anular.roles,
            Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])
        );
        let venta_empresa =
            encontrar_politica("/api/v2/orders/empresa", "POST").expect("venta empresa");
        assert_eq!(venta_empresa.roles, Some(vec![EMPRESARIO]));
        let consulta_empresa =
            encontrar_politica("/api/v2/orders/empresa", "GET").expect("consulta empresa");
        assert_eq!(
            consulta_empresa.roles,
            Some(vec![SUPER_ADMIN, EMPRESARIO, PLATFORM_ADMIN])
        );
        let estado_orden =
            encontrar_politica("/api/v2/orders/o-1/estado", "PATCH").expect("estado orden");
        assert!(estado_orden
            .roles
            .as_deref()
            .unwrap_or(&[])
            .contains(&VENDEDOR));
        let verticales = encontrar_politica("/api/v2/packs/verticales", "GET").expect("verticales");
        assert_eq!(
            verticales.roles,
            Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, EMPRESARIO])
        );
        let modelos =
            encontrar_politica("/api/v2/packs/modelos-operacion", "POST").expect("modelos");
        assert_eq!(modelos.roles, Some(vec![SUPER_ADMIN, PLATFORM_ADMIN]));
        let alta_vertical =
            encontrar_politica("/api/v2/packs/verticales", "POST").expect("deny verticales");
        assert_eq!(alta_vertical.roles.as_ref().map(Vec::len), Some(0));
        let datos_tienda =
            encontrar_politica("/api/v2/tiendas/t-1", "PATCH").expect("datos tienda");
        assert_eq!(
            datos_tienda.roles,
            Some(vec![SUPER_ADMIN, PLATFORM_ADMIN, VENDEDOR, EMPRESARIO])
        );
        let tienda_publica =
            encontrar_politica("/api/v2/tiendas/t-1", "GET").expect("tienda pública");
        assert!(tienda_publica.roles.is_none());
    }

    #[test]
    fn debe_habilitar_cartera_pos_y_detalle_de_pedido_para_personal_de_tienda() {
        let clientes =
            encontrar_politica("/api/v2/comercio/clientes", "GET").expect("cartera de clientes");
        for rol in [COORDINADOR, SUPERVISOR, OPERATIVO] {
            assert!(clientes
                .roles
                .as_deref()
                .is_some_and(|roles| roles.contains(&rol)));
        }
        for ruta in [
            "/api/v2/orders/o-1",
            "/api/v2/orders/o-1/timeline",
            "/api/v2/orders/o-1/estado",
        ] {
            let metodo = if ruta.ends_with("/estado") {
                "PATCH"
            } else {
                "GET"
            };
            let politica = encontrar_politica(ruta, metodo).expect("pedido");
            assert!(politica
                .roles
                .as_deref()
                .is_some_and(|roles| roles.contains(&OPERATIVO)));
        }
    }

    #[test]
    fn debe_permitir_operar_personal_delegado_y_aceptar_existente() {
        for ruta in [
            "/api/v2/empresas/e-1/roles/r-1",
            "/api/v2/empresas/e-1/puestos/p-1",
            "/api/v2/empresas/e-1/asignaciones-personal/a-1",
            "/api/v2/empresas/e-1/invitaciones/personal/i-1",
        ] {
            let delete = encontrar_politica(ruta, "DELETE").expect("delete personal");
            assert_eq!(
                delete.roles.as_ref().map(Vec::len),
                Some(ROLES.len()),
                "DELETE {ruta} debe habilitar todos los roles y validar en identity"
            );
            assert!(delete.roles.as_ref().expect("roles").contains(&OPERATIVO));
        }
        let permisos = encontrar_politica("/api/v2/empresas/e-1/permisos", "GET")
            .expect("catálogo de permisos");
        assert!(permisos.roles.as_ref().expect("roles").contains(&OPERATIVO));
        let reenviar = encontrar_politica(
            "/api/v2/empresas/e-1/invitaciones/personal/i-1/reenviar",
            "POST",
        )
        .expect("reenviar invitación");
        assert!(reenviar.roles.as_ref().expect("roles").contains(&OPERATIVO));
        let existente =
            encontrar_politica("/api/v2/incorporaciones/token/aceptar-existente", "POST")
                .expect("aceptar existente");
        assert!(existente
            .roles
            .as_ref()
            .expect("roles")
            .contains(&OPERATIVO));
        let publica = encontrar_politica("/api/v2/incorporaciones/token/aceptar", "POST")
            .expect("aceptar público");
        assert!(publica.roles.is_none());
    }
    #[test]
    fn debe_permitir_gestionar_enlaces_de_tienda_y_listar_tiendas_de_empresa() {
        let tiendas_empresa =
            encontrar_politica("/api/v2/empresarios/me/tiendas", "GET").expect("tiendas empresa");
        for rol in [EMPRESARIO, VENDEDOR, COORDINADOR, SUPERVISOR, OPERATIVO] {
            assert!(tiendas_empresa
                .roles
                .as_deref()
                .is_some_and(|roles| roles.contains(&rol)));
        }
        for (ruta, metodo) in [
            ("/api/v2/incorporaciones/tienda/token", "GET"),
            ("/api/v2/incorporaciones/tienda/token/aceptar", "POST"),
        ] {
            let politica = encontrar_politica(ruta, metodo).expect("incorporacion tienda");
            assert!(politica.roles.is_none());
        }
        let existente = encontrar_politica(
            "/api/v2/incorporaciones/tienda/token/aceptar-existente",
            "POST",
        )
        .expect("incorporacion tienda existente");
        assert_eq!(existente.roles.as_ref().map(Vec::len), Some(ROLES.len()));
        let gestion = encontrar_politica("/api/v2/empresas/e-1/invitaciones/tienda", "POST")
            .expect("invitaciones tienda");
        assert_eq!(gestion.roles.as_ref().map(Vec::len), Some(ROLES.len()));
        assert!(!politicas()
            .iter()
            .any(|politica| politica.patron.as_str().contains("invitaciones/vendedores")));
    }
}
