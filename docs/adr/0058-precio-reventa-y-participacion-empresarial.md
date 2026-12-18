# ADR-0058: Precio de reventa y participación empresarial

- **Fecha:** 2026-12-18
- **Estado:** Aceptado

## Contexto

Las ofertas de vendedores necesitan un precio explícito de reventa y un piso
comercial consistente. Además, el flujo de checkout debe reconocer por separado
la participación del empresario, sin confundirla con la comisión de plataforma
ni alterar los montos históricos. Las empresas del plan gratuito también
necesitan un límite de almacenes, conservando el límite existente de tiendas.

## Decisión

1. El precio de reventa de las ofertas nuevas debe ser al menos el 115 % del
   precio base. El valor se calcula en centavos y se redondea hacia arriba al
   centavo; la interfaz sugiere ese mínimo (un incremento del 15 %).
2. Se acepta el precio de venta explícito, no un porcentaje de margen. Las
   ofertas históricas conservan sus precios y márgenes; el cambio de esquema es
   forward-only y no reescribe las migraciones anteriores.
3. La participación empresarial es el 7 % del margen de reventa después de
   descuentos y cupones, antes de impuestos. El margen es el importe neto del
   producto menos su costo base, limitado a cero. Se registra en centavos, por
   separado de la comisión; liquidaciones y reembolsos conservan ese componente
   separadamente y de forma proporcional.
4. El plan gratuito permite hasta dos almacenes por empresa. El límite vigente
   de cinco tiendas no cambia; la validación del cupo de almacenes se consulta
   a `identity-service` mediante una ruta interna protegida.

## Consecuencias

- Los servicios de pedidos y comisiones propagan y liquidan la participación
  empresarial sin incorporarla a la comisión de plataforma.
- La migración `99z_reventa_participacion.sql` añade las columnas y la
  restricción necesarias sin borrar ni recalcular registros históricos.
- Los datos y volúmenes de producción no forman parte de esta decisión de
  migración; la aplicación queda sujeta al flujo normal de PR, stage y
  aprobación de producción.
