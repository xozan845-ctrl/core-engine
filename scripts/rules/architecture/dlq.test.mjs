import { join } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readJson, readText, walkFiles } from '../../engine/lib/fs.mjs';

/**
 * R-AR-4 / R-TM-5: parking durable de DLQ, replay interno idempotente,
 * publicación confirmada con timeouts y observabilidad de DLQ/outbox.
 */
const CONSUMERS = {
  'analytics-service': { schema: 'analytics', prefix: '/internal/analytics/dead-letters' },
  'commissions-service': { schema: 'commissions', prefix: '/internal/commissions/dead-letters' },
  'finance-service': { schema: 'finance', prefix: '/internal/finance/dead-letters' },
  'inventory-service': { schema: 'inventory', prefix: '/internal/inventory/dead-letters' },
  'logistics-service': { schema: 'logistics', prefix: '/internal/logistics/dead-letters' },
  'market-intelligence-service': { schema: 'intelligence', prefix: '/internal/intelligence/dead-letters' },
  'notifications-service': { schema: 'notifications', prefix: '/internal/notifications/dead-letters' },
  'orders-service': { schema: 'orders', prefix: '/internal/orders/dead-letters' },
  'stores-service': { schema: 'stores', prefix: '/internal/stores/dead-letters' },
};

const RABBIT_SERVICES = [
  'analytics-service',
  'commissions-service',
  'finance-service',
  'inventory-service',
  'item-service',
  'logistics-service',
  'market-intelligence-service',
  'notifications-service',
  'orders-service',
  'pricing-service',
  'storage-service',
  'stores-service',
];

const OUTBOX_SERVICES = [
  'commissions-service',
  'finance-service',
  'inventory-service',
  'item-service',
  'logistics-service',
  'market-intelligence-service',
  'orders-service',
  'pricing-service',
  'storage-service',
];

export default defineSuite({
  id: 'architecture-dlq',
  area: 'architecture',
  rules: ['R-AR-4', 'R-TM-5'],
  mode: 'repo',
  run: ({ test, assert }) => {
    test('R-AR-4: los consumidores tienen parking durable y endpoints internos de DLQ', () => {
      const problems = [];
      for (const [service, { schema, prefix }] of Object.entries(CONSUMERS)) {
        const src = join(repoRoot, 'packages', service, 'src');
        const deadLetters = readText(join(src, 'dead_letters.rs'));
        if (!deadLetters.includes(`${schema}.dead_letters`)) {
          problems.push(`${service}: dead_letters.rs no usa ${schema}.dead_letters`);
        }
        for (const metric of [
          'core_engine_dlq_messages_total',
          'core_engine_dlq_dead_total',
          'core_engine_dlq_replayed_total',
          'core_engine_dlq_pending_messages',
        ]) {
          if (!deadLetters.includes(metric)) problems.push(`${service}: falta métrica ${metric}`);
        }
        const lib = readText(join(src, 'lib.rs'));
        if (!/pub\s+mod\s+dead_letters;/.test(lib)) {
          problems.push(`${service}: lib.rs no declara dead_letters`);
        }
        const enrutado = walkFiles(src, (file) => file.endsWith('.rs')).some((file) =>
          readText(file).includes('dead_letters::rutas()'),
        );
        if (!enrutado) {
          problems.push(`${service}: router sin dead_letters::rutas()`);
        }
        const main = readText(join(src, 'main.rs'));
        if (!main.includes('.con_parking(')) {
          problems.push(`${service}: main.rs no conecta el parking durable`);
        }
        const state = readText(join(src, 'state.rs'));
        if (!state.includes('rabbit: Option<Arc<Rabbit>>') || !state.includes('con_rabbit')) {
          problems.push(`${service}: AppState sin inyección de Rabbit para el replay`);
        }
        const spec = readJson(
          join(repoRoot, 'docs', 'openapi', service, 'internal.openapi.json'),
        );
        for (const path of [prefix, `${prefix}/{id}`, `${prefix}/{id}/replay`]) {
          if (!spec.paths?.[path]) problems.push(`${service}: falta ${path} en OpenAPI interno`);
        }
      }
      assert.deepEqual(problems, [], problems.join('\n'));
    });

    test('R-AR-4: RabbitMQ confirma con timeout y no descarta muertos con ack silencioso', () => {
      const problems = [];
      for (const service of RABBIT_SERVICES) {
        const rabbit = [
          readText(join(repoRoot, 'packages', service, 'src', 'rabbit', 'mod.rs')),
          readText(join(repoRoot, 'packages', service, 'src', 'rabbit', 'protocolo.rs')),
        ].join('\n');
        if (!rabbit.includes('ConfirmSelectOptions')) {
          problems.push(`${service}: no habilita confirm_select`);
        }
        if (!rabbit.includes('TIMEOUT_CONFIRMACION_MS') || !rabbit.includes('tokio::time::timeout')) {
          problems.push(`${service}: publish/confirm sin timeout`);
        }
        if (!rabbit.includes('marcar_desconectado')) {
          problems.push(`${service}: fallo de publicación no marca desconexión`);
        }
        if (/if\s+intentos\s*>=\s*REINTENTOS_MAXIMOS\s*\{[\s\S]{0,120}entrega\.ack/.test(rabbit)) {
          problems.push(`${service}: conserva el ack destructivo de mensajes agotados`);
        }
        if (!rabbit.includes('tokio::spawn')) {
          problems.push(`${service}: backoff sin tarea no bloqueante`);
        }
        if (!rabbit.includes('dead_letters') && service in CONSUMERS) {
          problems.push(`${service}: el poller no referencia el parking`);
        }
      }
      assert.deepEqual(problems, [], problems.join('\n'));
    });

    test('R-TM-5: métricas, alertas y dashboard cubren DLQ y duración de publicación', () => {
      const problems = [];
      for (const service of OUTBOX_SERVICES) {
        const outbox = readText(join(repoRoot, 'packages', service, 'src', 'outbox.rs'));
        const metrics = readText(join(repoRoot, 'packages', service, 'src', 'metrics.rs'));
        if (!outbox.includes('core_engine_outbox_publish_duration_seconds')) {
          problems.push(`${service}: outbox sin métrica de duración`);
        }
        if (!outbox.includes('observar_histograma')) {
          problems.push(`${service}: outbox no observa el histograma`);
        }
        if (!metrics.includes('pub fn observar_histograma')) {
          problems.push(`${service}: metrics.rs sin observar_histograma`);
        }
      }
      const alerts = readText(
        join(repoRoot, 'infra', 'prometheus', 'rules', 'alerts.yml'),
      );
      for (const alert of [
        'RabbitMQDLQProfundidad',
        'DLQDeadLettersPendientes',
        'DLQDeadLettersMuertos',
        'OutboxPublicacionLenta',
      ]) {
        if (!alerts.includes(`alert: ${alert}`)) problems.push(`falta alerta ${alert}`);
      }
      const dashboard = readText(
        join(repoRoot, 'infra', 'grafana', 'provisioning', 'dashboards', 'core-engine-outbox.json'),
      );
      for (const metric of [
        'core_engine_outbox_publish_duration_seconds_bucket',
        'core_engine_dlq_messages_total',
        'core_engine_dlq_dead_total',
        'core_engine_dlq_replayed_total',
        'core_engine_dlq_pending_messages',
      ]) {
        if (!dashboard.includes(metric)) problems.push(`dashboard sin ${metric}`);
      }
      assert.deepEqual(problems, [], problems.join('\n'));
    });

    test('R-AR-4: la migración crea dead_letters en los esquemas consumidores', () => {
      const migration = readText(
        join(repoRoot, 'infra', 'db', 'supabase', 'migrations', '20261229_01_dead_letters_dlq.sql'),
      );
      const missing = Object.values(CONSUMERS)
        .map(({ schema }) => schema)
        .filter((schema) => !migration.includes(`CREATE TABLE IF NOT EXISTS ${schema}.dead_letters`));
      assert.deepEqual(missing, [], `esquemas sin dead_letters: ${missing.join(', ')}`);
    });

    test('R-AR-4: los consumidores tienen prueba de integración del parking', () => {
      const missing = Object.keys(CONSUMERS).filter(
        (service) =>
          walkFiles(
            join(repoRoot, 'packages', service, 'tests'),
            (file) => file.endsWith('dead_letters_pg.rs'),
          ).length === 0,
      );
      assert.deepEqual(missing, [], `servicios sin test dead_letters_pg.rs: ${missing.join(', ')}`);
    });
  },
});
