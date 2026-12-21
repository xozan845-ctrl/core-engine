//! Verticales soportadas por la plataforma (ADR-0059).
//!
//! La allowlist es explícita y única en código. Cualquier vertical fuera de
//! `VERTICALES_SOPORTADAS` debe rechazarse con `VERTICAL_NO_SOPORTADA` (HTTP
//! 400); añadir una vertical nueva exige una ADR y un cambio explícito aquí,
//! en la migración, en los packs/capacidades, contratos y tests.

use crate::errors::ApiError;
use serde_json::json;

pub const VERTICALES_SOPORTADAS: &[&str] = &["retail", "flota"];

pub fn es_vertical_soportada(codigo: &str) -> bool {
    VERTICALES_SOPORTADAS.contains(&codigo)
}

pub fn validar_vertical_soportada(codigo: &str) -> Result<(), ApiError> {
    if es_vertical_soportada(codigo) {
        return Ok(());
    }
    Err(ApiError::dominio(
        "VERTICAL_NO_SOPORTADA",
        format!("La vertical \"{codigo}\" no está soportada."),
    )
    .con_detalles(json!({
        "vertical": codigo,
        "soportadas": VERTICALES_SOPORTADAS,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn debe_aceptar_solo_retail_y_flota() {
        assert!(es_vertical_soportada("retail"));
        assert!(es_vertical_soportada("flota"));
        assert!(!es_vertical_soportada("farmacia"));
        assert!(!es_vertical_soportada("belleza"));
        assert!(!es_vertical_soportada("dental"));
        assert!(!es_vertical_soportada("otra"));
    }

    #[test]
    fn debe_rechazar_vertical_no_soportada_con_error_estable() {
        let error = validar_vertical_soportada("farmacia").expect_err("debe rechazar");
        assert_eq!(error.codigo, "VERTICAL_NO_SOPORTADA");
        assert_eq!(error.status, StatusCode::BAD_REQUEST);
        assert!(validar_vertical_soportada("retail").is_ok());
        assert!(validar_vertical_soportada("flota").is_ok());
    }
}
