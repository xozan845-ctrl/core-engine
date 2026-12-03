//! Readiness agregada del gateway (R-CD-12).

use crate::config::Config;
use futures_util::future::join_all;
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Servicio {
    pub nombre: &'static str,
    pub puerto: u16,
}

pub const SERVICIOS_PRODUCCION: [Servicio; 15] = [
    Servicio {
        nombre: "identity",
        puerto: 3001,
    },
    Servicio {
        nombre: "item",
        puerto: 3015,
    },
    Servicio {
        nombre: "inventory",
        puerto: 3013,
    },
    Servicio {
        nombre: "pricing",
        puerto: 3014,
    },
    Servicio {
        nombre: "stores",
        puerto: 3003,
    },
    Servicio {
        nombre: "orders",
        puerto: 3004,
    },
    Servicio {
        nombre: "logistics",
        puerto: 3005,
    },
    Servicio {
        nombre: "scheduling",
        puerto: 3011,
    },
    Servicio {
        nombre: "finance",
        puerto: 3007,
    },
    Servicio {
        nombre: "field",
        puerto: 3008,
    },
    Servicio {
        nombre: "storage",
        puerto: 3010,
    },
    Servicio {
        nombre: "commissions",
        puerto: 3006,
    },
    Servicio {
        nombre: "analytics",
        puerto: 3016,
    },
    Servicio {
        nombre: "market-intelligence",
        puerto: 3009,
    },
    Servicio {
        nombre: "notifications",
        puerto: 3012,
    },
];

pub const SERVICIOS_STAGE: [Servicio; 15] = [
    Servicio {
        nombre: "identity",
        puerto: 3001,
    },
    Servicio {
        nombre: "item",
        puerto: 3015,
    },
    Servicio {
        nombre: "inventory",
        puerto: 3013,
    },
    Servicio {
        nombre: "pricing",
        puerto: 3014,
    },
    Servicio {
        nombre: "stores",
        puerto: 3003,
    },
    Servicio {
        nombre: "orders",
        puerto: 3004,
    },
    Servicio {
        nombre: "logistics",
        puerto: 3005,
    },
    Servicio {
        nombre: "scheduling",
        puerto: 3011,
    },
    Servicio {
        nombre: "finance",
        puerto: 3007,
    },
    Servicio {
        nombre: "field",
        puerto: 3008,
    },
    Servicio {
        nombre: "storage",
        puerto: 3010,
    },
    Servicio {
        nombre: "commissions",
        puerto: 3006,
    },
    Servicio {
        nombre: "analytics",
        puerto: 3016,
    },
    Servicio {
        nombre: "market-intelligence",
        puerto: 3009,
    },
    Servicio {
        nombre: "notifications",
        puerto: 3012,
    },
];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct EstadoReadiness {
    pub status: String,
    pub servicios: BTreeMap<String, String>,
}

pub fn servicios(entorno: &str) -> Vec<Servicio> {
    match entorno.trim().to_lowercase().as_str() {
        "stage" | "staging" => SERVICIOS_STAGE.to_vec(),
        _ => SERVICIOS_PRODUCCION.to_vec(),
    }
}

pub fn url_readiness(servicio: &Servicio) -> String {
    format!(
        "http://{}-service:{}/ready",
        servicio.nombre, servicio.puerto
    )
}

pub async fn evaluar(config: &Config, timeout_ms: u64) -> EstadoReadiness {
    let cliente = reqwest::Client::builder()
        .timeout(Duration::from_millis(timeout_ms))
        .build()
        .unwrap_or_default();
    let sondeos = servicios(&config.entorno).into_iter().map(|servicio| {
        let cliente = cliente.clone();
        async move {
            let valor = match cliente.get(url_readiness(&servicio)).send().await {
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

    #[test]
    fn debe_elegir_la_lista_por_entorno() {
        assert_eq!(servicios("stage").len(), 15);
        assert_eq!(servicios("production").len(), 15);
        assert_eq!(servicios("").len(), 15);
        assert!(
            servicios("production")
                .iter()
                .any(|servicio| servicio.nombre == "commissions"),
            "produccion debe consultar commissions: cierra la venta directa"
        );
    }

    #[test]
    fn debe_cubrir_los_servicios_criticos_de_la_auditoria() {
        let nombres: Vec<&str> = servicios("production")
            .iter()
            .map(|servicio| servicio.nombre)
            .collect();
        for critico in ["analytics", "market-intelligence", "notifications"] {
            assert!(
                nombres.contains(&critico),
                "readiness debe cubrir {critico}"
            );
        }
    }

    #[test]
    fn debe_consultar_ready_y_no_health() {
        let servicio = Servicio {
            nombre: "notifications",
            puerto: 3012,
        };
        assert_eq!(
            url_readiness(&servicio),
            "http://notifications-service:3012/ready"
        );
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
