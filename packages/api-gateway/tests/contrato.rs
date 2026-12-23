//! Invariantes de contrato entre OpenAPI, políticas de borde y destinos del proxy.

use api_gateway::config::Config;
use api_gateway::policy::{encontrar_politica, etiqueta_de_politica, politicas};
use api_gateway::proxy::{destinos, encontrar_destino};
use serde_json::Value;

fn operaciones_openapi() -> Vec<(String, String)> {
    let spec: Value =
        serde_json::from_str(include_str!("../../../docs/api/core-engine.openapi.json"))
            .expect("openapi publico");
    let mut operaciones = Vec::new();
    for (ruta, metodos) in spec["paths"].as_object().expect("paths") {
        for metodo in metodos.as_object().expect("metodos").keys() {
            operaciones.push((ruta.clone(), metodo.to_uppercase()));
        }
    }
    operaciones
}

/// Sustituye cada parámetro de plantilla `{...}` por un valor concreto para
/// evaluar las regex reales de política y destino como lo haría una petición.
fn ruta_ejemplo(ruta: &str) -> String {
    ruta.split('/')
        .map(|segmento| {
            if segmento.starts_with('{') && segmento.ends_with('}') {
                "abc"
            } else {
                segmento
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

#[test]
fn debe_alinear_openapi_con_politica_explicita_y_destino() {
    let config = Config::from_pairs(Vec::<(&str, &str)>::new()).expect("config");
    let destinos = destinos(&config);
    let mut errores = Vec::new();
    let operaciones = operaciones_openapi();
    assert!(!operaciones.is_empty());

    for (ruta, metodo) in &operaciones {
        let ejemplo = ruta_ejemplo(ruta);
        let politica = encontrar_politica(&ejemplo, metodo);
        match politica {
            Some(politica) => {
                if politica.patron.as_str() == "^/api/v2/" {
                    errores.push(format!("{metodo} {ruta}: cae en el catch-all"));
                }
                if !politica.patron.is_match(&ejemplo) {
                    errores.push(format!("{metodo} {ruta}: patrón no coincide con {ejemplo}"));
                }
                if etiqueta_de_politica(politica).is_none() {
                    errores.push(format!("{metodo} {ruta}: política sin etiqueta canónica"));
                }
            }
            None => errores.push(format!("{metodo} {ruta}: sin política")),
        }
        if encontrar_destino(&destinos, &ejemplo, metodo).is_none() {
            errores.push(format!("{metodo} {ruta}: sin destino en el proxy"));
        }
    }

    assert!(
        errores.is_empty(),
        "drift OpenAPI/política/destino:\n{}",
        errores.join("\n")
    );
}

/// Webhooks externos que el gateway ya enruta pero que el OpenAPI público de
/// orders-service no documenta todavía; se declaran aparte para que cualquier
/// otra política pública huérfana falle el contrato.
const WEBHOOKS_EXTERNOS: [(&str, &str, &str); 2] = [
    ("^/api/v2/pagos/webhook$", "/api/v2/pagos/webhook", "POST"),
    (
        "^/api/v2/pagos/(tilopay|pagadito)/webhook$",
        "/api/v2/pagos/tilopay/webhook",
        "POST",
    ),
];

#[test]
fn debe_cubrir_las_politicas_publicas_en_openapi() {
    let config = Config::from_pairs(Vec::<(&str, &str)>::new()).expect("config");
    let destinos = destinos(&config);
    let operaciones = operaciones_openapi()
        .into_iter()
        .map(|(ruta, metodo)| (ruta_ejemplo(&ruta), metodo))
        .collect::<Vec<_>>();
    let mut huerfanas = Vec::new();
    for politica in politicas() {
        assert!(
            politica.patron.as_str().starts_with("^/api/v2/"),
            "política fuera de /api/v2/: {}",
            politica.patron.as_str()
        );
        assert!(
            !politica.metodos.is_empty(),
            "política sin métodos: {}",
            politica.patron.as_str()
        );
        if politica.roles.is_some() || politica.patron.as_str() == "^/api/v2/" {
            continue;
        }
        if let Some((_, ejemplo, metodo)) = WEBHOOKS_EXTERNOS
            .iter()
            .find(|(patron, _, _)| *patron == politica.patron.as_str())
        {
            assert!(politica.patron.is_match(ejemplo));
            assert!(
                encontrar_destino(&destinos, ejemplo, metodo).is_some(),
                "webhook sin destino: {ejemplo}"
            );
            continue;
        }
        let cubierta = etiqueta_de_politica(politica).is_some()
            && operaciones.iter().any(|(ruta, metodo)| {
                politica.patron.is_match(ruta)
                    && (politica.metodos.contains(&metodo.as_str())
                        || politica.metodos.contains(&"*"))
            });
        if !cubierta {
            huerfanas.push(politica.patron.as_str().to_string());
        }
    }
    assert!(
        huerfanas.is_empty(),
        "políticas públicas sin operación OpenAPI:\n{}",
        huerfanas.join("\n")
    );
}
