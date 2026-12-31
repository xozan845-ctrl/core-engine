//! Cobertura del catalogo de scopes sobre todo el contrato publico (ADR-0083,
//! R-GW-10). Cualquier ruta nueva sin scope falla aqui.

use std::collections::BTreeSet;

#[test]
fn todas_las_operaciones_del_openapi_publico_tienen_scope() {
    let documento: serde_json::Value =
        serde_json::from_str(include_str!("../../../docs/api/core-engine.openapi.json"))
            .expect("openapi publico valido");
    let paths = documento["paths"].as_object().expect("paths");
    let mut faltantes = Vec::new();
    let mut scopes_usados = BTreeSet::new();
    for (ruta, operaciones) in paths {
        for metodo in operaciones.as_object().expect("operaciones").keys() {
            let metodo = metodo.to_ascii_uppercase();
            if !matches!(
                metodo.as_str(),
                "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
            ) {
                continue;
            }
            let concreta = ruta.replace(['{', '}'], "");
            match api_scopes::scope_requerido(&metodo, &concreta) {
                Some(scope) => {
                    assert!(
                        api_scopes::scope_valido(scope),
                        "{metodo} {ruta} usa un scope fuera del catalogo: {scope}"
                    );
                    scopes_usados.insert(scope.to_string());
                }
                None => faltantes.push(format!("{metodo} {ruta}")),
            }
        }
    }
    assert!(
        faltantes.is_empty(),
        "Operaciones publicas sin scope asignado:\n{}",
        faltantes.join("\n")
    );
    assert!(
        scopes_usados.len() >= 10,
        "el catalogo de scopes deberia cubrir los dominios del contrato"
    );
}
