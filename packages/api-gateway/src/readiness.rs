//! Readiness agregada del gateway (R-CD-12).
//!
//! La lista de servicios y sus URLs se derivan de los mismos destinos
//! configurados para el proxy, de modo que no exista una segunda lista que se
//! desincronice. Cada sondeo consulta `GET <url>/ready` en paralelo.

use crate::config::Config;
use crate::proxy::destinos;
use futures_util::future::join_all;
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Servicio {
    pub nombre: &'static str,
    pub url: String,
}

/// Etiqueta pública de readiness para el destino `intelligence` del proxy.
fn nombre_readiness(nombre: &'static str) -> &'static str {
    if nombre == "intelligence" {
        "market-intelligence"
    } else {
        nombre
    }
}

/// Servicios downstream únicos derivados de la tabla de destinos del proxy.
pub fn servicios(config: &Config) -> Vec<Servicio> {
    let mut vistos = HashSet::new();
    destinos(config)
        .into_iter()
        .filter_map(|destino| {
            if !vistos.insert(destino.nombre) {
                return None;
            }
            Some(Servicio {
                nombre: nombre_readiness(destino.nombre),
                url: format!("{}/ready", destino.url.trim_end_matches('/')),
            })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct EstadoReadiness {
    pub status: String,
    pub servicios: BTreeMap<String, String>,
}

pub async fn evaluar(
    config: &Config,
    cliente: &reqwest::Client,
    timeout_ms: u64,
) -> EstadoReadiness {
    let sondeos = servicios(config).into_iter().map(|servicio| {
        let cliente = cliente.clone();
        async move {
            let valor = match cliente
                .get(&servicio.url)
                .timeout(Duration::from_millis(timeout_ms))
                .send()
                .await
            {
                Ok(respuesta) if respuesta.status().is_success() => "ok".to_string(),
                Ok(respuesta) => format!("error:{}", respuesta.status().as_u16()),
                Err(_) => "caido".to_string(),
            };
            (servicio.nombre.to_string(), valor)
        }
    });
    let estado: BTreeMap<String, String> = join_all(sondeos).await.into_iter().collect();
    let status = if estado.values().all(|valor| valor == "ok") {
        "ok"
    } else {
        "degraded"
    };
    EstadoReadiness {
        status: status.to_string(),
        servicios: estado,
    }
}

pub fn codigo_readiness(estado: &EstadoReadiness) -> u16 {
    if estado.status == "ok" {
        200
    } else {
        503
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::destinos;

    fn config_con(extras: &[(&str, &str)]) -> Config {
        Config::from_pairs(extras.iter().copied()).expect("config")
    }

    #[test]
    fn debe_derivar_los_servicios_de_los_destinos_del_proxy() {
        let config = config_con(&[("IDENTITY_SERVICE_URL", "http://identity:4001/")]);
        let readiness = servicios(&config);
        assert_eq!(readiness.len(), 14);
        let mut nombres_destino: Vec<&str> = destinos(&config)
            .iter()
            .map(|destino| nombre_readiness(destino.nombre))
            .collect();
        nombres_destino.sort_unstable();
        nombres_destino.dedup();
        let mut nombres_readiness: Vec<&str> =
            readiness.iter().map(|servicio| servicio.nombre).collect();
        nombres_readiness.sort_unstable();
        assert_eq!(nombres_readiness, nombres_destino);
        assert!(nombres_readiness.contains(&"market-intelligence"));
        assert!(nombres_readiness.contains(&"analytics"));
        assert!(nombres_readiness.contains(&"notifications"));
        let identity = readiness
            .iter()
            .find(|servicio| servicio.nombre == "identity")
            .expect("identity");
        assert_eq!(identity.url, "http://identity:4001/ready");
    }

    #[test]
    fn debe_usar_la_misma_lista_en_stage_y_produccion() {
        let produccion = config_con(&[]);
        let stage = config_con(&[("ENTORNO", "stage")]);
        let mut prod: Vec<&str> = servicios(&produccion)
            .iter()
            .map(|servicio| servicio.nombre)
            .collect();
        let mut stg: Vec<&str> = servicios(&stage)
            .iter()
            .map(|servicio| servicio.nombre)
            .collect();
        prod.sort_unstable();
        stg.sort_unstable();
        assert_eq!(prod, stg);
        assert_eq!(prod.len(), 14);
    }

    #[test]
    fn debe_consultar_ready_y_no_health() {
        let config = config_con(&[("NOTIFICATIONS_SERVICE_URL", "http://notifications:3012")]);
        let servicio = servicios(&config)
            .into_iter()
            .find(|servicio| servicio.nombre == "notifications")
            .expect("notifications");
        assert_eq!(servicio.url, "http://notifications:3012/ready");
        assert!(!servicio.url.contains("/health"));
    }

    #[test]
    fn debe_mapear_estado_a_http() {
        let ok = EstadoReadiness {
            status: "ok".into(),
            servicios: BTreeMap::new(),
        };
        assert_eq!(codigo_readiness(&ok), 200);
        let malo = EstadoReadiness {
            status: "degraded".into(),
            servicios: BTreeMap::new(),
        };
        assert_eq!(codigo_readiness(&malo), 503);
    }
}
