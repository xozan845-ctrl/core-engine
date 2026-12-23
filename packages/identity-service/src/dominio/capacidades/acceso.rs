use super::{interno, Capacidades};
use crate::auth::UsuarioContexto;
use crate::errors::ApiError;

impl Capacidades {
    /// El manifiesto de features es baseline de la UI: lo puede leer cualquier
    /// miembro activo de la empresa (incluido el personal invitado), no solo el
    /// empresario o quien tenga `capacidades.leer`.
    pub(super) async fn validar_miembro_empresa(
        &self,
        empresa_id: &str,
        actor: &UsuarioContexto,
    ) -> Result<(), ApiError> {
        if actor.es_admin_global() {
            return Ok(());
        }
        if actor.tenant_id.as_deref() != Some(empresa_id) {
            return Err(ApiError::acceso_denegado(
                "No tienes acceso a esta empresa.",
            ));
        }
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let miembro = sqlx::query(
            "SELECT 1
               FROM identity.asignaciones_personal a
              WHERE a.empresa_id = $1::uuid
                AND a.usuario_id = $2::uuid
                AND a.estado = 'activa'
              LIMIT 1",
        )
        .bind(empresa_id)
        .bind(&actor.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        if miembro.is_none() {
            return Err(ApiError::acceso_denegado(
                "No tienes una asignación activa en esta empresa.",
            ));
        }
        Ok(())
    }

    /// Membresía activa acotada al negocio, tanto por la asignación como por
    /// el alcance del rol. El manifiesto se usa para decidir la navegación;
    /// las acciones siguen exigiendo sus permisos específicos.
    pub(super) async fn validar_miembro_negocio(
        &self,
        empresa_id: &str,
        negocio_id: &str,
        actor: &UsuarioContexto,
    ) -> Result<(), ApiError> {
        if actor.es_admin_global() {
            return Ok(());
        }
        if actor.tenant_id.as_deref() != Some(empresa_id) {
            return Err(ApiError::acceso_denegado(
                "No tienes acceso a esta empresa.",
            ));
        }
        let mut tx = self.db.transaccion().await.map_err(interno)?;
        let miembro = sqlx::query(
            "SELECT 1
               FROM identity.negocios n
               JOIN identity.asignaciones_personal a
                 ON a.empresa_id = n.empresa_id AND a.estado = 'activa'
               JOIN identity.roles_empresa r ON r.id = a.rol_empresa_id
              WHERE n.id = $1::uuid AND n.empresa_id = $2::uuid
                AND a.usuario_id = $3::uuid
                AND (a.negocio_id IS NULL OR a.negocio_id = n.id)
                AND (r.negocio_id IS NULL OR r.negocio_id = n.id)
              LIMIT 1",
        )
        .bind(negocio_id)
        .bind(empresa_id)
        .bind(&actor.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(interno)?;
        tx.commit().await.map_err(interno)?;
        if miembro.is_none() {
            return Err(ApiError::acceso_denegado(
                "No tienes acceso a este negocio.",
            ));
        }
        Ok(())
    }
}
