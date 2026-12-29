//! Dinero en centavos con la misma semántica que `@core/shared/money.ts`.
//!
//! Los montos nunca se manipulan en punto flotante salvo el redondeo explícito
//! de una tasa o del porcentaje mínimo de reventa, con redondeo comercial y `Math.round` de JavaScript.

use crate::errors::ApiError;

pub const MAX_SAFE_CENTS: i64 = 9_007_199_254_740_991;
pub const PORCENTAJE_PRECIO_MINIMO_REVENTA: i64 = 15;

pub fn validar_centavos(centavos: i64) -> Result<i64, ApiError> {
    if !(0..=MAX_SAFE_CENTS).contains(&centavos) {
        return Err(ApiError::dominio(
            "MONTO_INVALIDO",
            "El monto debe ser un entero no negativo en centavos.",
        ));
    }
    Ok(centavos)
}

pub fn sumar(a: i64, b: i64) -> i64 {
    a + b
}

/// Convierte `"1150.00"`, `1150` o `"1150,50"` a centavos enteros.
pub fn parsear(valor: &str) -> Result<i64, ApiError> {
    let texto = valor.trim().replace(',', ".").replace(' ', "");
    if !es_monto_valido(&texto) {
        return Err(ApiError::dominio(
            "MONTO_INVALIDO",
            format!("Formato de monto invalido: \"{valor}\". Use numero con hasta 2 decimales."),
        ));
    }
    let partes: Vec<&str> = texto.split('.').collect();
    let enteros: i64 = partes[0].parse().map_err(|_| {
        ApiError::dominio(
            "MONTO_INVALIDO",
            format!("Formato de monto invalido: \"{valor}\"."),
        )
    })?;
    let decimales = partes.get(1).copied().unwrap_or("").to_string();
    let decimales = format!("{decimales:0<2}");
    let decimales: i64 = decimales.parse().map_err(|_| {
        ApiError::dominio(
            "MONTO_INVALIDO",
            format!("Formato de monto invalido: \"{valor}\"."),
        )
    })?;
    validar_centavos(enteros * 100 + decimales)
}

fn es_monto_valido(texto: &str) -> bool {
    let mut partes = texto.split('.');
    let Some(enteros) = partes.next() else {
        return false;
    };
    if enteros.is_empty() || !enteros.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    match partes.next() {
        None => true,
        Some(decimales) => {
            !decimales.is_empty()
                && decimales.len() <= 2
                && decimales.chars().all(|c| c.is_ascii_digit())
                && partes.next().is_none()
        }
    }
}

pub fn precio_minimo_reventa(precio_base_cents: i64) -> Result<i64, ApiError> {
    let base = validar_centavos(precio_base_cents)?;
    let minimo = (i128::from(base) * i128::from(100 + PORCENTAJE_PRECIO_MINIMO_REVENTA) + 50) / 100;
    let minimo = i64::try_from(minimo).map_err(|_| {
        ApiError::dominio(
            "MONTO_INVALIDO",
            "El precio mínimo excede el límite permitido.",
        )
    })?;
    validar_centavos(minimo)
}

pub fn validar_precio_reventa(
    precio_base_cents: i64,
    precio_venta_cents: i64,
) -> Result<i64, ApiError> {
    let minimo = precio_minimo_reventa(precio_base_cents)?;
    let venta = validar_centavos(precio_venta_cents)?;
    if venta < minimo {
        return Err(ApiError::dominio(
            "PRECIO_REVENTA_INFERIOR_AL_MINIMO",
            format!("El precio de reventa debe ser al menos {}.", string(minimo)),
        ));
    }
    Ok(venta)
}

pub const PARTICIPACION_EMPRESA_PORCENTAJE_MIN: i64 = 7;
pub const PARTICIPACION_EMPRESA_PORCENTAJE_TRAMO_2: i64 = 14;
pub const PARTICIPACION_EMPRESA_PORCENTAJE_TRAMO_3: i64 = 22;
pub const PARTICIPACION_EMPRESA_PORCENTAJE_MAX: i64 = 35;
pub const ROTACION_VENTANA_DIAS: i64 = 30;
pub const ROTACION_UNIDADES_TRAMO_1: i64 = 7;
pub const ROTACION_UNIDADES_TRAMO_2: i64 = 16;
pub const ROTACION_UNIDADES_TRAMO_3: i64 = 30;

/// Porcentaje de participación empresarial (7–35 %) según la rotación reciente.
///
/// Tramos por unidades vendidas del producto en los últimos 30 días:
/// 0–7 → 7 %, 8–16 → 14 %, 17–30 → 22 % y más de 30 → 35 %.
pub fn porcentaje_participacion_empresa_por_rotacion(unidades_30d: i64) -> i64 {
    let unidades = unidades_30d.max(0);
    if unidades <= ROTACION_UNIDADES_TRAMO_1 {
        PARTICIPACION_EMPRESA_PORCENTAJE_MIN
    } else if unidades <= ROTACION_UNIDADES_TRAMO_2 {
        PARTICIPACION_EMPRESA_PORCENTAJE_TRAMO_2
    } else if unidades <= ROTACION_UNIDADES_TRAMO_3 {
        PARTICIPACION_EMPRESA_PORCENTAJE_TRAMO_3
    } else {
        PARTICIPACION_EMPRESA_PORCENTAJE_MAX
    }
}

/// Participación del principal sobre el margen de reventa neto de descuentos y
/// cupones, sin incluir impuestos. `bps` debe estar entre 700 y 3500.
pub fn participacion_empresa(margen_reventa_cents: i64, bps: i64) -> Result<i64, ApiError> {
    let minimo = PARTICIPACION_EMPRESA_PORCENTAJE_MIN * 100;
    let maximo = PARTICIPACION_EMPRESA_PORCENTAJE_MAX * 100;
    if !(minimo..=maximo).contains(&bps) {
        return Err(ApiError::dominio(
            "PARTICIPACION_EMPRESA_INVALIDA",
            "La participación empresarial debe estar entre 7 y 35 %.",
        ));
    }
    let margen = validar_centavos(margen_reventa_cents)?;
    let participacion = (i128::from(margen) * i128::from(bps) + 5_000) / 10_000;
    i64::try_from(participacion).map_err(|_| {
        ApiError::dominio(
            "MONTO_INVALIDO",
            "La participación de reventa excede el límite permitido.",
        )
    })
}

/// Calcula la participación sobre el margen neto ya descontado de promociones
/// y cupones. El precio recibido no incluye impuestos.
pub fn participacion_empresa_sobre_venta_neta(
    venta_neta_cents: i64,
    costo_base_cents: i64,
    bps: i64,
) -> Result<i64, ApiError> {
    let venta = validar_centavos(venta_neta_cents)?;
    let costo = validar_centavos(costo_base_cents)?;
    participacion_empresa(venta.saturating_sub(costo).max(0), bps)
}

pub fn multiplicar(centavos: i64, cantidad: i64) -> i64 {
    centavos * cantidad
}

/// `Money.comision`: exige `0 <= tasa < 1` y redondea como `Math.round`.
/// La tasa 0 es válida (venta directa sin comisión de plataforma).
pub fn comision(centavos: i64, tasa: f64) -> Result<i64, ApiError> {
    if !tasa.is_finite() || tasa < 0.0 || tasa >= 1.0 {
        return Err(ApiError::dominio(
            "TASA_INVALIDA",
            format!("La tasa debe estar entre 0 y 1 (recibida: {tasa})."),
        ));
    }
    validar_centavos((centavos as f64 * tasa).round() as i64)
}

/// Serialización `"1150.00"` (dos decimales, sin separador de miles).
pub fn string(centavos: i64) -> String {
    format!("{}.{:02}", centavos / 100, centavos % 100)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debe_parsear_montos_decimales_y_enteros() {
        assert_eq!(parsear("1150.00").expect("monto"), 115_000);
        assert_eq!(parsear("1150,5").expect("monto"), 115_050);
        assert_eq!(parsear(" 12 ").expect("monto"), 1_200);
        assert_eq!(parsear("0.05").expect("monto"), 5);
    }

    #[test]
    fn debe_rechazar_formatos_invalidos() {
        for valor in ["", "abc", "-1", "1.234", "1.2.3", ".5"] {
            assert_eq!(
                parsear(valor).expect_err("invalido").codigo,
                "MONTO_INVALIDO"
            );
        }
    }

    #[test]

    fn debe_calcular_el_precio_minimo_de_reventa_con_redondeo_de_centavos() {
        assert_eq!(precio_minimo_reventa(10_000).expect("mínimo"), 11_500);
        assert_eq!(precio_minimo_reventa(1).expect("mínimo"), 1);
        assert_eq!(precio_minimo_reventa(5).expect("mínimo"), 6);
        assert_eq!(
            validar_precio_reventa(10_000, 11_500).expect("piso"),
            11_500
        );
        assert_eq!(
            validar_precio_reventa(10_000, 11_499)
                .expect_err("bajo el mínimo")
                .codigo,
            "PRECIO_REVENTA_INFERIOR_AL_MINIMO"
        );
        assert_eq!(participacion_empresa(10_000, 700).expect("7 %"), 700);
        assert_eq!(participacion_empresa(7, 700).expect("redondeo"), 0);
        assert_eq!(participacion_empresa(8, 700).expect("redondeo"), 1);
        assert_eq!(participacion_empresa(10_000, 3_500).expect("35 %"), 3_500);
        assert_eq!(
            participacion_empresa(10_000, 699)
                .expect_err("debajo del mínimo")
                .codigo,
            "PARTICIPACION_EMPRESA_INVALIDA"
        );
        assert_eq!(
            participacion_empresa(10_000, 3_501)
                .expect_err("sobre el máximo")
                .codigo,
            "PARTICIPACION_EMPRESA_INVALIDA"
        );
        // 12_500 menos una promoción de 1_000 y cupón de 700;
        // los impuestos no forman parte del monto neto enviado.
        assert_eq!(
            participacion_empresa_sobre_venta_neta(10_800, 10_000, 700).expect("descuentos"),
            56
        );
        assert_eq!(
            participacion_empresa_sobre_venta_neta(9_000, 10_000, 700).expect("sin margen"),
            0
        );
        assert_eq!(porcentaje_participacion_empresa_por_rotacion(0), 7);
        assert_eq!(porcentaje_participacion_empresa_por_rotacion(7), 7);
        assert_eq!(porcentaje_participacion_empresa_por_rotacion(8), 14);
        assert_eq!(porcentaje_participacion_empresa_por_rotacion(16), 14);
        assert_eq!(porcentaje_participacion_empresa_por_rotacion(17), 22);
        assert_eq!(porcentaje_participacion_empresa_por_rotacion(30), 22);
        assert_eq!(porcentaje_participacion_empresa_por_rotacion(31), 35);
        assert_eq!(porcentaje_participacion_empresa_por_rotacion(500), 35);
    }

    fn debe_rechazar_montos_negativos_y_fuera_del_límite() {
        assert_eq!(
            precio_minimo_reventa(-1).expect_err("negativo").codigo,
            "MONTO_INVALIDO"
        );
        assert_eq!(
            precio_minimo_reventa(MAX_SAFE_CENTS)
                .expect_err("supera el safe max")
                .codigo,
            "MONTO_INVALIDO"
        );
    }

    #[test]
    fn debe_calcular_y_formatear_la_comision() {
        assert_eq!(comision(10_000, 0.12).expect("comision"), 1_200);
        assert_eq!(comision(10_000, 0.0).expect("sin comision"), 0);
        assert_eq!(comision(1, 0.5).expect("comision"), 1);
        assert_eq!(string(0), "0.00");
        assert_eq!(string(5), "0.05");
        assert_eq!(string(115_000), "1150.00");
    }
}
