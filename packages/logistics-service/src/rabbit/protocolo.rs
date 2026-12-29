//! Codificación de cabeceras y publicación confirmada con timeouts.
//!
//! Separado de `rabbit/mod.rs` para respetar el presupuesto de tamaño por
//! archivo (R-MS-7) sin cambiar el contrato del cliente.

use super::{
    BACKOFF_BASE_MS, BACKOFF_MAX_MS, EXCHANGE_DLQ, REINTENTOS_MAXIMOS, TIMEOUT_CONFIRMACION_MS,
    TIMEOUT_PUBLICACION_MS,
};
use crate::campos;
use crate::logs;
use crate::metrics::Metrics;
use lapin::message::Delivery;
use lapin::options::{BasicAckOptions, BasicNackOptions, BasicPublishOptions};
use lapin::types::{AMQPValue, FieldTable, ShortString};
use lapin::{BasicProperties, Channel, Confirmation};
use serde_json::{json, Map, Value};
use std::time::Duration;

/// Publica y espera la confirmación individual del broker con timeouts.
pub(super) async fn publicar_confirmado(
    canal: &Channel,
    exchange: &str,
    routing_key: &str,
    payload: &[u8],
    props: BasicProperties,
) -> Result<(), String> {
    let confirmacion = tokio::time::timeout(
        Duration::from_millis(TIMEOUT_PUBLICACION_MS),
        canal.basic_publish(
            exchange.into(),
            routing_key.into(),
            BasicPublishOptions::default(),
            payload,
            props,
        ),
    )
    .await
    .map_err(|_| format!("timeout de {TIMEOUT_PUBLICACION_MS} ms al publicar"))?
    .map_err(|error| format!("fallo al publicar: {error}"))?;

    match tokio::time::timeout(Duration::from_millis(TIMEOUT_CONFIRMACION_MS), confirmacion).await {
        Ok(Ok(Confirmation::Ack(None))) => Ok(()),
        Ok(Ok(Confirmation::Ack(Some(retorno)))) => {
            Err(format!("mensaje no ruteable: {}", retorno.reply_text))
        }
        Ok(Ok(Confirmation::Nack(_))) => Err("el broker rechazo la publicacion (nack)".to_string()),
        Ok(Ok(Confirmation::NotRequested)) => {
            Err("confirmaciones de publicador no habilitadas".to_string())
        }
        Ok(Err(error)) => Err(format!("fallo esperando confirmacion: {error}")),
        Err(_) => Err(format!(
            "timeout de {TIMEOUT_CONFIRMACION_MS} ms esperando confirmacion"
        )),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn dead_letter(
    canal: &Channel,
    cola: &str,
    entrega: &Delivery,
    intentos: u32,
    error: &str,
    muerto: bool,
    metrics: Option<&Metrics>,
) {
    let mut headers = entrega.properties.headers().clone().unwrap_or_default();
    headers.insert(
        ShortString::from("x-intentos"),
        AMQPValue::LongUInt(intentos),
    );
    headers.insert(
        ShortString::from("x-error"),
        AMQPValue::LongString(error.into()),
    );
    headers.insert(
        ShortString::from("x-cola"),
        AMQPValue::LongString(cola.into()),
    );
    headers.insert(
        ShortString::from("x-routing-key-original"),
        AMQPValue::LongString(entrega.routing_key.to_string().into()),
    );
    if muerto {
        headers.insert(ShortString::from("x-muerto"), AMQPValue::Boolean(true));
    }
    let props = BasicProperties::default()
        .with_delivery_mode(2)
        .with_headers(headers);
    match publicar_confirmado(canal, EXCHANGE_DLQ, cola, &entrega.data, props).await {
        Ok(()) => {
            if let Some(metrics) = metrics {
                metrics.incrementar_contador("core_engine_dlq_messages_total");
            }
            let _ = entrega.ack(BasicAckOptions::default()).await;
        }
        Err(error_publicacion) => {
            logs::error(
                "rabbitmq",
                campos! {
                    "msg": "No se pudo publicar en DLQ; se conserva el mensaje original",
                    "cola": cola,
                    "err": error_publicacion,
                },
            );
            let _ = entrega
                .nack(BasicNackOptions {
                    requeue: true,
                    multiple: false,
                })
                .await;
        }
    }
}

pub(super) fn siguiente_intento(intentos: u32) -> (u32, bool) {
    let siguiente = intentos.saturating_add(1);
    (siguiente, siguiente >= REINTENTOS_MAXIMOS)
}

pub(super) fn espera_backoff_ms(intentos: u32) -> u64 {
    std::cmp::min(BACKOFF_MAX_MS, BACKOFF_BASE_MS * 2u64.pow(intentos.min(10)))
}

pub(super) fn leer_intentos(entrega: &Delivery) -> u32 {
    let Some(headers) = entrega.properties.headers() else {
        return 0;
    };
    headers
        .inner()
        .get("x-intentos")
        .map(|valor| match valor {
            AMQPValue::LongUInt(numero) => *numero,
            AMQPValue::LongInt(numero) => (*numero).max(0) as u32,
            AMQPValue::LongLongInt(numero) => (*numero).max(0) as u32,
            AMQPValue::ShortUInt(numero) => *numero as u32,
            _ => 0,
        })
        .unwrap_or(0)
}

pub(super) fn leer_cabecera_texto(entrega: &Delivery, clave: &str) -> Option<String> {
    let headers = entrega.properties.headers().as_ref()?;
    match headers.inner().get(clave) {
        Some(AMQPValue::LongString(valor)) => Some(valor.to_string()),
        Some(AMQPValue::ShortString(valor)) => Some(valor.to_string()),
        _ => None,
    }
}

pub(super) fn leer_cabecera_bool(entrega: &Delivery, clave: &str) -> bool {
    let Some(headers) = entrega.properties.headers() else {
        return false;
    };
    matches!(headers.inner().get(clave), Some(AMQPValue::Boolean(true)))
}

pub(super) fn valor_amqp(valor: &Value) -> Option<AMQPValue> {
    match valor {
        Value::Bool(valor) => Some(AMQPValue::Boolean(*valor)),
        Value::Number(numero) => {
            if let Some(numero) = numero.as_u64().and_then(|valor| u32::try_from(valor).ok()) {
                Some(AMQPValue::LongUInt(numero))
            } else if let Some(numero) = numero.as_i64() {
                Some(AMQPValue::LongLongInt(numero))
            } else {
                numero.as_f64().map(AMQPValue::Double)
            }
        }
        Value::String(valor) => Some(AMQPValue::LongString(valor.as_str().into())),
        _ => None,
    }
}

pub(super) fn headers_entrega_a_json(entrega: &Delivery) -> Value {
    let mut resultado = Map::new();
    if let Some(headers) = entrega.properties.headers().as_ref() {
        for (clave, valor) in headers.inner() {
            let convertido = match valor {
                AMQPValue::Boolean(valor) => json!(valor),
                AMQPValue::ShortShortInt(valor) => json!(valor),
                AMQPValue::ShortShortUInt(valor) => json!(valor),
                AMQPValue::ShortInt(valor) => json!(valor),
                AMQPValue::ShortUInt(valor) => json!(valor),
                AMQPValue::LongInt(valor) => json!(valor),
                AMQPValue::LongUInt(valor) => json!(valor),
                AMQPValue::LongLongInt(valor) => json!(valor),
                AMQPValue::Float(valor) => json!(valor),
                AMQPValue::Double(valor) => json!(valor),
                AMQPValue::ShortString(valor) => json!(valor.to_string()),
                AMQPValue::LongString(valor) => json!(valor.to_string()),
                AMQPValue::Timestamp(valor) => json!(valor),
                otro => json!(format!("{otro:?}")),
            };
            resultado.insert(clave.to_string(), convertido);
        }
    }
    Value::Object(resultado)
}

pub(super) fn headers_a_amqp(headers: &Value) -> FieldTable {
    let mut tabla = FieldTable::default();
    if let Some(objeto) = headers.as_object() {
        for (clave, valor) in objeto {
            if clave == "x-muerto" || clave == "x-intentos" {
                continue;
            }
            if let Some(valor) = valor_amqp(valor) {
                if let Ok(clave) = ShortString::try_new(clave.clone()) {
                    tabla.insert(clave, valor);
                }
            }
        }
    }
    tabla.insert(ShortString::from("x-intentos"), AMQPValue::LongUInt(0));
    tabla.insert(ShortString::from("x-reintentado"), AMQPValue::Boolean(true));
    tabla
}
