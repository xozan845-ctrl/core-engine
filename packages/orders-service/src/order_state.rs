//! Ciclo de vida de la orden (Tabla 13) y contrato de línea.
//!
//! Réplica de `order-state.ts` y `ItemOrden`: mismos estados, tipos,
//! fulfillments y transiciones por tipo de orden.

use crate::errors::ApiError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const ESTADOS_ORDEN: [&str; 9] = [
    "creada",
    "pagada",
    "en_preparacion",
    "enviada",
    "aceptada",
    "rechazada",
    "entregada",
    "cancelada",
    "devuelta",
];

pub const TIPOS_ORDEN: [&str; 3] = ["compra", "cotizacion", "orden_servicio"];
pub const FULFILLMENTS: [&str; 5] = ["delivery", "pickup", "onsite", "digital", "none"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]

pub struct ItemOrden {
    pub oferta_id: String,
    pub sku: String,
    pub producto_nombre: String,
    pub cantidad: i64,
    pub precio_unitario_cents: i64,
    /// Precio base del principal; se conserva en la orden para el reparto de comisiones.
    #[serde(default)]
    pub precio_base_unitario_cents: i64,
    #[serde(default)]
    pub descuento_cents: i64,
    /// Porción del cupón asignada a esta línea, excluida de impuestos y margen.
    #[serde(default)]
    pub descuento_cupon_cents: i64,
    /// Impuesto de la línea en centavos (snapshot al crear la orden).
    #[serde(default)]
    pub impuesto_cents: i64,
    /// Tasa aplicada en puntos base: 1500 = 15 %.
    #[serde(default)]
    pub tasa_impuesto_bps: i64,
    /// Código de tasa de la región (GENERAL, EXENTA, …).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub impuesto_codigo: Option<String>,
    /// Total final de la línea, con descuento de cupón e IVA según la
    /// configuración fiscal. 0 en órdenes antiguas.
    #[serde(default)]
    pub total_linea_cents: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promocion_id: Option<String>,
    pub vendedor_id: Option<String>,
    pub tienda_id: String,
    pub empresa_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub negocio_id: Option<String>,
    /// Participación efectiva del principal sobre el margen neto, en puntos base
    /// (700–3500 = 7–35 %). Se congela en la línea al crear la orden.
    #[serde(default)]
    pub participacion_empresa_bps: i64,
    /// Monto de la participación del principal, después de descuentos y antes de impuestos.
    #[serde(default)]
    pub participacion_empresa_cents: i64,
    #[serde(default = "comision_por_defecto")]
    pub comision: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ubicacion_id: Option<String>,
    #[serde(default)]
    pub item_type: String,
    pub item_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fulfillment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fulfillment_config: Option<Value>,
}

fn comision_por_defecto() -> bool {
    true
}

/// `true` si `de -> a` está permitido para el tipo de orden.
pub fn transicion_valida(tipo: &str, de: &str, a: &str) -> bool {
    let permitidas: &[&str] = match (tipo, de) {
        (_, "aceptada" | "rechazada" | "cancelada" | "devuelta") => &[],
        ("compra", "creada") => &["pagada", "cancelada"],
        ("compra", "pagada") => &["en_preparacion", "cancelada", "devuelta"],
        ("compra", "en_preparacion") => &["enviada", "cancelada"],
        ("compra", "enviada") => &["entregada", "devuelta"],
        ("compra", "entregada") => &["devuelta"],
        ("cotizacion", "creada") => &["enviada", "cancelada"],
        ("cotizacion", "enviada") => &["aceptada", "rechazada", "cancelada"],
        ("orden_servicio", "creada") => &["pagada", "cancelada"],
        ("orden_servicio", "pagada") => &["en_preparacion", "cancelada", "devuelta"],
        ("orden_servicio", "en_preparacion") => &["entregada", "cancelada"],
        ("orden_servicio", "entregada") => &["devuelta"],
        _ => &[],
    };
    permitidas.contains(&a)
}

pub fn validar_transicion_por_tipo(tipo: &str, de: &str, a: &str) -> Result<(), ApiError> {
    if !TIPOS_ORDEN.contains(&tipo) {
        return Err(ApiError::dominio(
            "TIPO_ORDEN_INVALIDO",
            "El tipo de orden no es valido.",
        ));
    }
    if transicion_valida(tipo, de, a) {
        return Ok(());
    }
    Err(ApiError::dominio(
        "TRANSICION_INVALIDA",
        format!("Transicion invalida de estado \"{de}\" a \"{a}\" para orden \"{tipo}\"."),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_marcar_la_comision_por_defecto() {
        assert!(comision_por_defecto());
    }

    #[test]
    fn debe_permitir_la_cadena_feliz_de_compra() {
        for (de, a) in [
            ("creada", "pagada"),
            ("pagada", "en_preparacion"),
            ("en_preparacion", "enviada"),
            ("enviada", "entregada"),
        ] {
            assert!(transicion_valida("compra", de, a));
        }
    }

    #[test]
    fn debe_rechazar_saltos_y_terminales() {
        assert!(!transicion_valida("compra", "creada", "entregada"));
        assert!(!transicion_valida("compra", "cancelada", "pagada"));
        assert!(!transicion_valida("compra", "pagada", "enviada"));
        assert!(!transicion_valida("compra", "creada", "creada"));
    }

    #[test]
    fn debe_permitir_el_ciclo_de_cotizacion() {
        assert!(transicion_valida("cotizacion", "creada", "enviada"));
        assert!(transicion_valida("cotizacion", "enviada", "aceptada"));
        assert!(transicion_valida("cotizacion", "enviada", "rechazada"));
        assert!(!transicion_valida("cotizacion", "creada", "aceptada"));
        assert!(!transicion_valida("cotizacion", "aceptada", "pagada"));
    }

    #[test]
    fn debe_rechazar_el_tipo_reserva_retirado() {
        let error = validar_transicion_por_tipo("reserva", "creada", "pagada")
            .expect_err("reserva retirada");
        assert_eq!(error.codigo, "TIPO_ORDEN_INVALIDO");
    }

    #[test]
    fn debe_mapear_la_transicion_invalida_al_error_de_dominio() {
        let error = validar_transicion_por_tipo("compra", "creada", "entregada")
            .expect_err("transicion invalida");
        assert_eq!(error.codigo, "TRANSICION_INVALIDA");
        assert!(error.mensaje.contains("creada"));
        assert!(error.mensaje.contains("entregada"));
    }
}
