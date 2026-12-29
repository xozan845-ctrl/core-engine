//! `stores-service` en Rust — reescritura con paridad de contrato.
//!
//! Ver `docs/adr/0011-stores-service-en-rust.md`. La lógica vive en esta
//! librería para que el binario y las pruebas de integración compartan el mismo
//! código.

// El andamiaje expone piezas (errores, métricas, auth, clientes) que aún no
// tienen rutas que las consuman; el `allow` desaparece al completar el dominio.
#![allow(dead_code)]

pub mod auth;
pub mod clients;
pub mod config;
pub mod consumidor;
pub mod db;
pub mod dead_letters;
pub mod errors;
pub mod favoritos;
pub mod http;
pub mod lifecycle;
pub mod logs;
pub mod metrics;
pub mod ofertas;
pub mod rabbit;
pub mod resenas;
pub mod state;
pub mod tiendas;
