//! Dominio de identidad. Cada módulo replica un servicio NestJS y concentra
//! su SQL; los handlers HTTP solo validan y traducen.
pub mod api_keys;
pub mod auditoria;
pub mod auth;
pub mod capacidades;
pub mod configuracion_operativa;
pub mod configuracion_sitio;
pub mod empresas;
pub mod extensiones;
pub mod features;
pub mod media;
pub mod negocios;
pub mod onboarding;
pub mod packs;
pub mod partes;
pub mod password_reset;
pub mod personal;
pub mod regiones;
pub mod registros;
pub mod sesiones;
pub mod slug;
pub mod suscripciones_plataforma;
pub mod tema;
pub mod totp;
pub mod usuarios;
pub mod verificacion;
pub mod verticales;
