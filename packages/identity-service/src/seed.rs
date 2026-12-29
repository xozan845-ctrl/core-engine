//! Seed del administrador inicial y del tenant de flota de plataforma.
//!
//! Réplica de `seed/seed.service.ts`. Es best-effort: un fallo se registra y no
//! impide arrancar el servicio.

use crate::campos;
use crate::config::Config;
use crate::db::Db;
use crate::dominio::usuarios::{CrearUsuario, Usuarios};
use crate::logs;

const TENANT_PLATAFORMA_DEFAULT: &str = "00000000-0000-4000-8000-000000000001";

pub async fn sembrar(usuarios: &Usuarios, db: &Db, config: &Config) {
    // El seed corre en el arranque, fuera de una petición HTTP: debe fijar un
    // contexto de servicio explícito para que Db::transaccion() no falle cerrado.
    let contexto = logs::ContextoCorrelacion {
        request_id: "identity-seed".to_string(),
        servicio: "identity-seed".to_string(),
        usuario_id: Some("00000000-0000-0000-0000-000000000000".to_string()),
        rol: Some("super_admin".to_string()),
        tenant_id: None,
        negocio_id: None,
    };
    logs::ejecutar_con_contexto(contexto, async {
        sembrar_admin(usuarios, config).await;
        sembrar_tenant_plataforma(db, config).await;
    })
    .await;
}

async fn sembrar_admin(usuarios: &Usuarios, config: &Config) {
    match usuarios.existe_admin().await {
        Ok(true) => return,
        Ok(false) => {}
        Err(error) => {
            logs::warn(
                "seed",
                campos! { "msg": "No se pudo comprobar el administrador", "err": format!("{:?}", error) },
            );
            return;
        }
    }
    let resultado = usuarios
        .crear(CrearUsuario {
            nombre: "Administrador Core Engine".to_string(),
            correo: config.admin_email.clone(),
            contrasena: config.admin_password.clone(),
            rol: "platform_admin".to_string(),
            tenant_id: None,
            personal_id: None,
        })
        .await;
    match resultado {
        Ok(admin) => {
            if let Err(error) = usuarios.marcar_correo_verificado(&admin.id).await {
                logs::warn(
                    "seed",
                    campos! { "msg": "No se pudo verificar el correo del administrador", "err": error.mensaje },
                );
            }
            logs::info(
                "seed",
                campos! {
                    "msg": "Administrador inicial creado",
                    "email": admin.correo,
                    "consejo": "cambie la contrasena en produccion",
                },
            )
        }
        Err(error) => logs::error(
            "seed",
            campos! { "msg": "No se pudo crear el administrador inicial", "err": error.mensaje },
        ),
    }
}

async fn sembrar_tenant_plataforma(db: &Db, config: &Config) {
    let id = config
        .platform_logistics_tenant_id
        .as_deref()
        .map(str::trim)
        .filter(|valor| !valor.is_empty())
        .unwrap_or(TENANT_PLATAFORMA_DEFAULT);
    let valido = uuid::Uuid::parse_str(id)
        .map(|uuid| uuid.get_version_num() == 4)
        .unwrap_or(false);
    if !valido {
        logs::warn(
            "seed",
            campos! { "msg": "PLATFORM_LOGISTICS_TENANT_ID no es un UUID v4; se omite", "id": id },
        );
        return;
    }
    let mut tx = match db.transaccion_servicio().await {
        Ok(tx) => tx,
        Err(error) => {
            logs::warn(
                "seed",
                campos! { "msg": "No se pudo abrir la transaccion del tenant", "err": error.to_string() },
            );
            return;
        }
    };
    let admin = match sqlx::query_scalar::<_, uuid::Uuid>(
        "SELECT id FROM identity.usuarios WHERE rol IN ('platform_admin', 'super_admin') ORDER BY creado_en ASC LIMIT 1",
    )
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(Some(admin)) => admin,
        Ok(None) => return,
        Err(error) => {
            logs::warn(
                "seed",
                campos! { "msg": "No se pudo leer el administrador del tenant", "err": error.to_string() },
            );
            return;
        }
    };
    let insertado = sqlx::query(
        "INSERT INTO identity.empresas
           (id, nombre, slug, vertical_id, pack_codigo, pack_version, creado_por,
            region_tributaria, region_tributaria_desde)
         VALUES ($1::uuid, 'Plataforma logística', 'plataforma-logistica', 'flota',
                 'pack_flota', 1, $2::uuid,
                 (SELECT pr.region_codigo
                    FROM identity.pack_regiones pr
                   WHERE pr.pack_codigo = 'pack_flota' AND pr.pack_version = 1
                     AND pr.activo
                   ORDER BY pr.predeterminada DESC, pr.region_codigo
                   LIMIT 1),
                 CURRENT_DATE)
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(admin.to_string())
    .execute(&mut *tx)
    .await;
    if let Err(error) = insertado {
        logs::warn(
            "seed",
            campos! { "msg": "No se pudo asegurar el tenant de plataforma", "err": error.to_string() },
        );
        return;
    }
    let negocio = sqlx::query(
        "INSERT INTO identity.negocios
           (empresa_id, codigo, nombre, vertical_id, pack_codigo, pack_version,
            es_predeterminado, creado_por)
         SELECT $1::uuid, 'principal', e.nombre, e.vertical_id, e.pack_codigo,
                e.pack_version, true, e.creado_por
           FROM identity.empresas e
          WHERE e.id = $1::uuid
         ON CONFLICT (empresa_id, codigo) DO NOTHING",
    )
    .bind(id)
    .execute(&mut *tx)
    .await;
    if let Err(error) = negocio {
        logs::warn(
            "seed",
            campos! { "msg": "No se pudo asegurar el negocio principal", "err": error.to_string() },
        );
        return;
    }
    let capacidades = sqlx::query(
        "INSERT INTO identity.empresa_capacidades (empresa_id, capacidad_codigo, config, activo)
         SELECT $1::uuid, capacidad_codigo, config, activo
           FROM identity.pack_capacidades
          WHERE pack_codigo = 'pack_flota' AND pack_version = 1
         ON CONFLICT (empresa_id, capacidad_codigo) DO NOTHING",
    )
    .bind(id)
    .execute(&mut *tx)
    .await;
    if let Err(error) = capacidades {
        logs::warn(
            "seed",
            campos! { "msg": "No se pudieron sembrar las capacidades del tenant", "err": error.to_string() },
        );
        return;
    }
    let capacidades_negocio = sqlx::query(
        "INSERT INTO identity.negocio_capacidades
           (negocio_id, capacidad_codigo, config, activo)
         SELECT n.id, ec.capacidad_codigo, ec.config, ec.activo
           FROM identity.negocios n
           JOIN identity.empresa_capacidades ec ON ec.empresa_id = n.empresa_id
          WHERE n.empresa_id = $1::uuid AND n.es_predeterminado
         ON CONFLICT (negocio_id, capacidad_codigo) DO NOTHING",
    )
    .bind(id)
    .execute(&mut *tx)
    .await;
    if let Err(error) = capacidades_negocio {
        logs::warn(
            "seed",
            campos! { "msg": "No se pudieron sembrar las capacidades del negocio", "err": error.to_string() },
        );
        return;
    }
    if let Err(error) = tx.commit().await {
        logs::warn(
            "seed",
            campos! { "msg": "No se pudo confirmar el tenant de plataforma", "err": error.to_string() },
        );
    }
}

/// Helper de prueba: el tenant por defecto debe ser UUID v4.
pub fn tenant_por_defecto() -> &'static str {
    TENANT_PLATAFORMA_DEFAULT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn el_tenant_por_defecto_es_uuid_v4() {
        let uuid = uuid::Uuid::parse_str(tenant_por_defecto()).expect("uuid");
        assert_eq!(uuid.get_version_num(), 4);
    }
}
