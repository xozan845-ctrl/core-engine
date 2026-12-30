# ADR-0079: Enlace compartible para que otras personas creen tiendas

- **Fecha**: 2026-12-30
- **Estado**: Aceptado (implementado)
- **Ámbito**: identidad, personal, invitaciones, tiendas
- **Relacionado**: [ADR-0017](./0017-identity-service-en-rust.md),
  [ADR-0021](./0021-negocios-por-empresa.md),
  [ADR-0046](./0046-suscripcion-plataforma-expansion.md),
  [ADR-0054](./0054-rls-obligatorio.md)

## Contexto

Hasta ahora el empresario crea cada tienda desde `Tiendas del negocio`
(`POST /api/v2/vendedores/tienda`) y después invita personal por correo o
WhatsApp con una invitación de un solo uso atada a un correo, un rol y una
tienda ya existente (`identity.invitaciones_personal`). Eso obliga a que el
empresario cree primero la tienda y decida de antemano a quién asignarla.

Se necesita un enlace que el empresario (o un rol con `personal.gestionar`)
pueda compartir tal cual: cualquier persona que lo abra crea su cuenta y su
propia tienda asociada a la empresa y al negocio activo, sin que el empresario
tenga que crear la tienda antes.

## Decisión

1. **Tabla `identity.invitaciones_tienda`**: enlaces por empresa y negocio con
   `estado` (`activa|revocada|expirada`), `expira_en` (7 días), `usos` y
   `creada_por_usuario_id`. Al generar uno nuevo para el mismo negocio se
   revocan los activos anteriores, de modo que exista un único enlace vigente.
2. **Token firmado, no almacenado**: el enlace usa
   `/crear-tienda/{id}.{firma}` donde la firma es HMAC-SHA256 de
   `invitacion-tienda:{id}` con el secreto de identidad. La base solo conserva
   metadatos y estado; la URL se puede reconstruir para listarla y se invalida
   al revocar o vencer.
3. **API de administración** (autenticada, autorización de personal por
   empresa/negocio):
   - `GET /api/v2/empresas/{empresaId}/invitaciones/tienda?negocio_id=...`
   - `POST /api/v2/empresas/{empresaId}/invitaciones/tienda`
   - `POST /api/v2/empresas/{empresaId}/invitaciones/tienda/{id}/revocar`
4. **API pública**:
   - `GET /api/v2/incorporaciones/tienda/{token}`
   - `POST /api/v2/incorporaciones/tienda/{token}/aceptar` (cuenta nueva:
     correo, nombre y contraseña con política de 12+ caracteres)
   - `POST /api/v2/incorporaciones/tienda/{token}/aceptar-existente` (cuenta
     ya autenticada sin empresa o de la misma empresa)
5. **Alta de vendedor**: al aceptar se asegura el rol base `vendedor` de la
   empresa (con permisos de tienda), se crea la asignación en el negocio del
   enlace y se emite una sesión con `rol=vendedor`, `tenant_id` y `negocio_id`.
   El enlace no configura participación porcentual del vendedor: el modelo
   económico vigente es margen de reventa configurable (15 % por defecto) y
   participación empresarial dinámica por oferta (ADR-0058/ADR-0069). La persona
   crea la tienda con el endpoint existente `POST /api/v2/vendedores/tienda`;
   `stores-service` sigue siendo la autoridad de tiendas, slugs, cupo del plan y
   RLS. No hay escritura síncrona de identity hacia stores.
6. **RLS y contexto**: las rutas `/api/v2/incorporaciones/**` se resuelven con
   el token antes de aplicar membresía, por lo que su contexto RLS usa
   `super_admin` en identidad; la autorización fina vive en el handler. La
   nueva tabla tiene RLS por `empresa_id` y permite roles delegados con
   `personal.gestionar`.
7. **Correcciones del flujo de personal relacionadas**:
   - El enlace personal exige contraseña de 12+ caracteres con la misma política
     de seguridad del alta y persiste el teléfono de WhatsApp usado al compartir
     (`whatsapp_phone`) para conservarlo al listar y reenviar.
   - Los selectores de personal y los listados de tiendas se acotan al negocio y
     permiten al personal delegado con permisos de personal/tiendas consultar
     las tiendas de su empresa.
   - El rol base `vendedor` se siembra y protege en todas las empresas, con los
     permisos mínimos de tienda, y no puede editarse, desactivarse ni eliminarse.
   - Un enlace de tienda activo por empresa/negocio se garantiza con índice
     único parcial y bloqueo de regeneración; el anterior queda revocado.

## Consecuencias

- El empresario comparte una URL corta (`/crear-tienda/...`) desde
  Personal → Invitaciones; la landing pública guía cuenta → tienda y deja a la
  persona en su panel de tienda tras renovar la sesión.
- El enlace es reutilizable hasta revocarlo o que venza, y cada uso crea una
  cuenta/tienda independiente; el mismo correo no puede duplicarse y las
  cuentas de otra empresa reciben un conflicto claro.
- Los cupos de tiendas de la suscripción se siguen validando en
  `stores-service`, sin duplicar reglas en identity.
- Revertir es retirar las rutas, el módulo y la migración; los datos de la
  tabla no afectan tiendas ni usuarios existentes.
