//! Consumidor de `payment.procesado` y `order.status.updated` (Tabla 22).
//!
//! - `payment.procesado` prepara la guía de despacho y emite `shipment.started`.
//! - `order.status.updated` notifica; si `entregada` emite `order.completado`
//!   (comisiones devengan). `devolucion.solicitada` pertenece a orders-service
//!   (R-MS-14) y no se duplica aquí.
//!
//! Idempotencia por `event_id` en `logistics.eventos_procesados`.

use crate::db::Db;
use crate::envios::{error_db, parsear_uuid, Envio, EnviosPort};
use crate::errors::ApiError;
use crate::logs::{ejecutar_con_contexto, ContextoCorrelacion};
use crate::outbox::{Outbox, ORDER_COMPLETADO, SHIPMENT_STARTED};
use crate::rabbit::Rabbit;
use serde_json::{json, Map, Value};
use sqlx::{Postgres, Transaction};
use std::sync::Arc;
use uuid::Uuid;

const USUARIO_SERVICIO: &str = "00000000-0000-0000-0000-000000000000";
pub const FIELD_PARADA_COMPLETADA: &str = "field.parada.completada";

fn contexto(request_id: String, servicio: &str) -> ContextoCorrelacion {
    ContextoCorrelacion {
        request_id,
        servicio: servicio.to_string(),
        usuario_id: Some(USUARIO_SERVICIO.to_string()),
        rol: Some("super_admin".to_string()),
        tenant_id: None,
        negocio_id: None,
    }
}

pub struct LogisticsConsumer {
    db: Arc<Db>,
    envios: Arc<dyn EnviosPort>,
    outbox: Outbox,
}

impl LogisticsConsumer {
    pub fn nuevo(db: Arc<Db>, envios: Arc<dyn EnviosPort>, outbox: Outbox) -> Self {
        Self { db, envios, outbox }
    }

    pub async fn manejar(&self, evento: Value) -> Result<(), ApiError> {
        let tipo = evento.get("tipo").and_then(Value::as_str).unwrap_or("");
        if tipo != "payment.procesado"
            && tipo != "order.status.updated"
            && tipo != FIELD_PARADA_COMPLETADA
        {
            return Ok(());
        }
        let event_id = evento
            .get("event_id")
            .and_then(Value::as_str)
            .filter(|valor| !valor.is_empty())
            .ok_or_else(|| ApiError::dominio("EVENTO_INVALIDO", "El evento no tiene event_id."))?
            .to_string();
        let data = evento.get("data").cloned().unwrap_or(Value::Null);

        enum Accion {
            Pago { order_id: String },
            Estado { order_id: String, estado: String },
            Parada,
        }

        let accion = if tipo == "payment.procesado" {
            let order_id = data
                .get("order_id")
                .and_then(Value::as_str)
                .filter(|valor| !valor.is_empty())
                .ok_or_else(|| {
                    ApiError::dominio("EVENTO_INVALIDO", "El evento no tiene order_id.")
                })?
                .to_string();
            Accion::Pago { order_id }
        } else if tipo == "order.status.updated" {
            let order_id = data
                .get("order_id")
                .and_then(Value::as_str)
                .filter(|valor| !valor.is_empty())
                .ok_or_else(|| {
                    ApiError::dominio("EVENTO_INVALIDO", "El evento no tiene order_id.")
                })?
                .to_string();
            let estado = data
                .get("estado")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            Accion::Estado { order_id, estado }
        } else {
            Accion::Parada
        };

        let mut tx = self.db.transaccion_servicio().await.map_err(error_db)?;
        if !reclamar_evento_en_tx(&mut tx, &event_id, tipo).await? {
            tx.commit().await.map_err(error_db)?;
            return Ok(());
        }

        match &accion {
            Accion::Pago { order_id } => {
                let envios = self
                    .envios
                    .preparar_envios_de_orden_en_tx(&mut tx, order_id)
                    .await?;
                for envio in &envios {
                    self.outbox
                        .insertar_en_transaccion(
                            &mut tx,
                            SHIPMENT_STARTED,
                            payload_shipment(order_id, envio),
                        )
                        .await?;
                }
            }
            Accion::Estado { order_id, estado } => {
                if estado == "entregada" {
                    self.outbox
                        .insertar_en_transaccion(
                            &mut tx,
                            ORDER_COMPLETADO,
                            json!({
                                "order_id": order_id,
                                "entregado_en": crate::metrics::ahora_iso(),
                            }),
                        )
                        .await?;
                }
            }
            Accion::Parada => {
                self.parada_completada_en_tx(&mut tx, &data).await?;
            }
        }
        tx.commit().await.map_err(error_db)?;

        match accion {
            Accion::Pago { order_id } => {
                self.notificar(
                    "email",
                    &order_id,
                    "La bodega alista tu pedido",
                    json!({"comprador": true, "vendedor": true}),
                );
            }
            Accion::Estado {
                order_id, estado, ..
            } => {
                self.notificar(
                    "email",
                    &order_id,
                    &format!("Tu pedido paso a estado \"{estado}\""),
                    json!({"comprador": true, "vendedor": true}),
                );
                if estado == "entregada" {
                    crate::logs::info(
                        "envios",
                        crate::campos! {
                            "msg": "Orden completada: comision listo para devengar",
                            "order_id": order_id,
                        },
                    );
                }
            }
            Accion::Parada => {}
        }
        Ok(())
    }

    async fn parada_completada_en_tx(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        data: &Value,
    ) -> Result<Option<Envio>, ApiError> {
        let Some(envio_id) = data
            .get("envio_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|valor| !valor.is_empty())
        else {
            crate::logs::warn(
                "envios",
                crate::campos! {
                    "msg": "Parada completada sin envio vinculado; se ignora",
                },
            );
            return Ok(None);
        };
        let empresa_id = data
            .get("empresa_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|valor| !valor.is_empty())
            .ok_or_else(|| {
                ApiError::dominio(
                    "EVENTO_INVALIDO",
                    "La parada completada no tiene empresa_id.",
                )
            })?;
        let receptor = data
            .get("receptor")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|valor| !valor.is_empty())
            .unwrap_or("Receptor en ruta");
        let foto = data
            .get("pod_foto_objeto_id")
            .and_then(Value::as_str)
            .filter(|valor| !valor.is_empty());
        let firma = data
            .get("pod_firma_objeto_id")
            .and_then(Value::as_str)
            .filter(|valor| !valor.is_empty());
        let notas = data.get("pod_notas").and_then(Value::as_str);
        match self
            .envios
            .entregar_por_parada_en_tx(
                tx,
                envio_id,
                empresa_id,
                receptor,
                foto,
                firma,
                notas,
                Some(USUARIO_SERVICIO),
            )
            .await?
        {
            Some(envio) => {
                crate::logs::info(
                    "envios",
                    crate::campos! {
                        "msg": "Envio entregado por parada completada en campo",
                        "envio_id": envio.id,
                        "guia": envio.guia,
                        "empresa_id": envio.empresa_id,
                    },
                );
                Ok(Some(envio))
            }
            None => {
                crate::logs::warn(
                    "envios",
                    crate::campos! {
                        "msg": "Parada completada sin envio entregable (ya finalizado, ajeno o sin flota)",
                        "envio_id": envio_id,
                        "empresa_id": empresa_id,
                    },
                );
                Ok(None)
            }
        }
    }

    /// RF-07: notificaciones por correo/push (simuladas con logs estructurados).
    fn notificar(&self, canal: &str, order_id: &str, mensaje: &str, destinatarios: Value) {
        crate::logs::info(
            "envios",
            crate::campos! {
                "msg": "notificacion_enviada",
                "canal": canal,
                "order_id": order_id,
                "texto": mensaje,
                "destinatarios": destinatarios,
            },
        );
    }
}

/// Reclama el `event_id` en la transacción del efecto (R-DI-4).
async fn reclamar_evento_en_tx(
    tx: &mut Transaction<'_, Postgres>,
    event_id: &str,
    tipo: &str,
) -> Result<bool, ApiError> {
    let insertado: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO logistics.eventos_procesados (event_id, tipo, procesado_en)
         VALUES ($1, $2, NOW())
         ON CONFLICT (event_id) DO NOTHING
         RETURNING event_id",
    )
    .bind(parsear_uuid(event_id)?)
    .bind(tipo)
    .fetch_optional(&mut **tx)
    .await
    .map_err(error_db)?;
    Ok(insertado.is_some())
}

/// Payload de `shipment.started` con el mismo shape y orden que el TypeScript.
fn payload_shipment(order_id: &str, envio: &Envio) -> Value {
    let mut data = Map::new();
    data.insert("order_id".into(), json!(order_id));
    data.insert("empresa_id".into(), json!(envio.empresa_id));
    if let Some(parte_id) = envio.parte_id.as_deref() {
        data.insert("parte_id".into(), json!(parte_id));
    }
    data.insert("guia".into(), json!(envio.guia));
    data.insert("estado".into(), json!("en_preparacion"));
    data.insert("proveedor_tipo".into(), json!(envio.proveedor_tipo));
    data.insert(
        "proveedor_tenant_id".into(),
        json!(envio.proveedor_tenant_id),
    );
    Value::Object(data)
}

/// Handler para `Rabbit::consumir`: envuelve el mensaje en el contexto del
/// servicio (igual que `ejecutarConContexto`).
pub fn handler_consumidor(consumidor: Arc<LogisticsConsumer>) -> crate::rabbit::Handler {
    Arc::new(move |evento| {
        let consumidor = Arc::clone(&consumidor);
        Box::pin(async move {
            let request_id = evento
                .get("event_id")
                .and_then(Value::as_str)
                .map(|id| format!("logistics-event-{id}"))
                .unwrap_or_else(|| "logistics-event-desconocido".to_string());
            ejecutar_con_contexto(contexto(request_id, "logistics-consumer"), async move {
                consumidor
                    .manejar(evento)
                    .await
                    .map_err(|error| error.mensaje)
            })
            .await
        })
    })
}

/// Publica el Outbox cada segundo (R-AR-3).
pub fn iniciar_outbox(
    outbox: Outbox,
    db: Arc<Db>,
    rabbit: Arc<Rabbit>,
    metrics: Arc<crate::metrics::Metrics>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(1));
        ticker.tick().await; // setInterval: el primer ciclo es al segundo
        loop {
            ticker.tick().await;
            if let Err(error) = outbox.publicar_pendientes(&db, &rabbit, &metrics).await {
                crate::logs::error(
                    "outbox",
                    crate::campos! {
                        "msg": "Fallo al publicar eventos outbox",
                        "err": error.mensaje,
                    },
                );
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn envio() -> Envio {
        Envio {
            id: "e-1".into(),
            guia: "BGH-ABC-123456".into(),
            order_id: "o-1".into(),
            monto_cents: 150_000,
            estado: "en_preparacion".into(),
            creado_en: "2026-09-01T00:00:00.000Z".into(),
            empresa_id: "empresa-1".into(),
            negocio_id: None,
            proveedor_tipo: Some("empresa".into()),
            proveedor_tenant_id: Some("empresa-1".into()),
            parte_id: None,
            pod_receptor: None,
            pod_notas: None,
            pod_foto_objeto_id: None,
            pod_firma_objeto_id: None,
            pod_capturado_en: None,
        }
    }

    #[test]
    fn debe_construir_el_payload_de_shipment_started() {
        let payload = payload_shipment("o-1", &envio());
        assert_eq!(payload["order_id"], "o-1");
        assert_eq!(payload["empresa_id"], "empresa-1");
        assert_eq!(payload["guia"], "BGH-ABC-123456");
        assert_eq!(payload["estado"], "en_preparacion");
        assert_eq!(payload["proveedor_tipo"], "empresa");
        assert!(payload.get("parte_id").is_none());
    }

    #[test]
    fn debe_incluir_parte_id_solo_cuando_existe() {
        let mut con_parte = envio();
        con_parte.parte_id = Some("parte-1".into());
        let payload = payload_shipment("o-1", &con_parte);
        assert_eq!(payload["parte_id"], "parte-1");
    }

    #[test]
    fn debe_construir_el_contexto_del_consumidor() {
        let ctx = contexto("logistics-event-1".to_string(), "logistics-consumer");
        assert_eq!(ctx.servicio, "logistics-consumer");
        assert_eq!(ctx.rol.as_deref(), Some("super_admin"));
        assert_eq!(ctx.usuario_id.as_deref(), Some(USUARIO_SERVICIO));
    }
}
