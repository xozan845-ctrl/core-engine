import { existsSync, readdirSync } from 'node:fs';
import { join } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readText } from '../../engine/lib/fs.mjs';
import { SERVICES, WORKFLOWS_DIR } from '../../config/project.mjs';

/**
 * Operación, DR y resiliencia (R-CD-16 / R-MS-11 / R-CD-12):
 *  - PITR activo en los compose con archivo WAL, base backup y ensayo de restore;
 *  - backup de MinIO y offsite con fail-closed en ejecuciones programadas;
 *  - readiness profundo (DB + RabbitMQ + versión de esquema) en los servicios
 *    y espera de `/ready` (no solo `/health`) en deploy prod;
 *  - estado compartido Redis para rate limit/circuit breaker con >= 2 réplicas;
 *  - Outbox sin mantener locks durante la confirmación de Rabbit y poller DLQ
 *    aislado por cola;
 *  - Alertmanager con webhook obligatorio, verificación de entrega y alertas de
 *    backup/DLQ.
 */
const read = (...partes) => readText(join(repoRoot, ...partes));
const composes = ['docker-compose.yml', 'docker-compose.stage.yml', 'docker-compose.dev.yml'];
const OUTBOX_SERVICES = [
  'commissions-service',
  'field-service',
  'finance-service',
  'inventory-service',
  'item-service',
  'logistics-service',
  'market-intelligence-service',
  'orders-service',
  'pricing-service',
  'storage-service',
];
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

function bloqueFuncion(texto, nombre) {
  const inicio = texto.indexOf(nombre);
  if (inicio < 0) return '';
  const fin = texto.indexOf('\n    }\n', inicio);
  return texto.slice(inicio, fin < 0 ? texto.length : fin);
}

export default defineSuite({
  id: 'delivery-operacion',
  area: 'cd',
  rules: ['R-CD-16', 'R-MS-11', 'R-CD-12', 'R-DS-6', 'R-TM-5'],
  mode: 'repo',
  run: ({ test, assert }) => {
    test('R-CD-16: PITR activo con archivo WAL, base backup y backup de MinIO', () => {
      const problemas = [];
      for (const rel of composes) {
        const contenido = read(rel);
        if (!contenido.includes('"archive_mode=on"')) problemas.push(`${rel}: archive_mode no está activo`);
        if (!contenido.includes('archive_command=sh /usr/local/bin/archive-wal.sh %p %f')) {
          problemas.push(`${rel}: falta archive_command al volumen WAL`);
        }
        for (const marcador of [
          'pg_wal_archive:/wal-archive',
          'postgres-wal-entrypoint.sh',
          'db-basebackup:',
          'basebackup.sh',
          'minio-backup:',
          'minio-backup.sh',
          'entrypoint: ["/bin/sh", "-c"]',
          'command:\n      - while true; do sh /usr/local/bin/minio-backup.sh',
          'minio/health/live',
        ]) {
          if (!contenido.includes(marcador)) problemas.push(`${rel}: falta ${marcador}`);
        }
      }
      for (const [archivo, marcador] of [
        ['infra/db/postgres-wal-entrypoint.sh', 'chown -R postgres:postgres /wal-archive'],
        ['infra/db/archive-wal.sh', 'cp "$SRC" "$TMP"'],
        ['infra/db/basebackup.sh', 'pg_basebackup'],
        ['infra/db/minio-backup.sh', 'mc mirror'],
        ['infra/db/restore-pitr.sh', 'recovery_target_time'],
        ['scripts/tools/pitr-drill.sh', 'pitr-drill: OK'],
      ]) {
        if (!existsSync(join(repoRoot, archivo))) {
          problemas.push(`falta ${archivo}`);
        } else if (!read(archivo).includes(marcador)) {
          problemas.push(`${archivo}: falta ${marcador}`);
        }
      }
      const minioBackup = read('infra', 'db', 'minio-backup.sh');
      if (minioBackup.includes('find "$DIR"')) {
        problemas.push('minio-backup.sh: la imagen de MinIO no incluye find; usar retención portable');
      }
      const backup = read('.github', 'workflows', 'backup.yml');
      for (const marcador of [
        'pitr-drill',
        'mc mirror --overwrite --remove',
        'mc diff origen destino/core-engine-minio',
        'github.event_name }}" = "schedule"',
      ]) {
        if (!backup.includes(marcador)) problemas.push(`backup.yml: falta ${marcador}`);
      }
      const runbookPitr = read('docs', 'runbook-pitr.md');
      if (runbookPitr.includes('PITR no activo')) problemas.push('runbook-pitr.md sigue declarando PITR inactivo');
      const runbookBackup = read('docs', 'runbook-backup-restore.md');
      for (const marcador of ['PITR', 'MinIO', 'minio-backup', 'restore-pitr.sh', 'pitr-drill.sh']) {
        if (!runbookBackup.includes(marcador)) problemas.push(`runbook-backup-restore.md: falta ${marcador}`);
      }
      assert.deepEqual(problemas, [], `DR/PITR:\n${problemas.join('\n')}`);
    });

    test('R-MS-11: readiness profundo en los servicios y espera de /ready en deploy', () => {
      const problemas = [];
      const migraciones = readdirSync(join(repoRoot, 'infra', 'db', 'supabase', 'migrations'))
        .filter((nombre) => nombre.endsWith('.sql'))
        .sort();
      const ultima = migraciones.at(-1);
      const apply = read('infra', 'db', 'apply.sh');
      for (const marcador of ['public.schema_version', 'GRANT SELECT ON public.schema_version TO authenticated']) {
        if (!apply.includes(marcador)) problemas.push(`apply.sh: falta ${marcador}`);
      }
      for (const servicio of SERVICES.filter((s) => s !== 'api-gateway')) {
        const http = read('packages', servicio, 'src', 'http', 'mod.rs');
        const db = read('packages', servicio, 'src', 'db.rs');
        if (!http.includes(`const ESQUEMA_VERSION_ESPERADA: &str = "${ultima}"`)) {
          problemas.push(`${servicio}: ESQUEMA_VERSION_ESPERADA no coincide con ${ultima}`);
        }
        if (!http.includes('db.esquema_migrado') && !http.includes('.db().esquema_migrado')) {
          problemas.push(`${servicio}: /ready no comprueba esquema_migrado`);
        }
        if (!http.includes('"checks"') || !http.includes('"rabbitmq"')) {
          problemas.push(`${servicio}: /ready no devuelve checks db/rabbitmq/esquema`);
        }
        if (!db.includes('pub(crate) async fn esquema_migrado')) {
          problemas.push(`${servicio}: db.rs sin esquema_migrado`);
        }
        if (servicio !== 'identity-service') {
          const state = read('packages', servicio, 'src', 'state.rs');
          if (state.includes('rabbit: Option<Arc<Rabbit>>') && !http.includes('rabbit.disponible')) {
            problemas.push(`${servicio}: /ready no comprueba RabbitMQ`);
          }
        }
      }
      const deploy = read(WORKFLOWS_DIR, 'deploy.yml');
      if (!deploy.includes('curl -sS -H "x-internal-key: $INTERNAL_KEY" "$URL/ready"')) {
        problemas.push('deploy.yml no consulta /ready con x-internal-key');
      }
      if (deploy.includes('echo "healthy"')) {
        problemas.push('deploy.yml conserva el bypass de liveness en prod');
      }
      assert.deepEqual(problemas, [], `Readiness:\n${problemas.join('\n')}`);
    });

    test('R-CD-16/R-DS-6: gateway con estado compartido y fail-fast con réplicas', () => {
      const problemas = [];
      const config = read('packages', 'api-gateway', 'src', 'config.rs');
      for (const marcador of [
        'REDIS_URL',
        'GATEWAY_REPLICAS',
        'READY_PROBE_TIMEOUT_MS',
        'gateway_replicas > 1 && redis_url.is_none()',
      ]) {
        if (!config.includes(marcador)) problemas.push(`config.rs: falta ${marcador}`);
      }
      const shared = read('packages', 'api-gateway', 'src', 'shared_store.rs');
      for (const marcador of ['CLAVE_RATE', 'CLAVE_CB_PERMITIR', 'CLAVE_CB_FALLO', 'Script::new']) {
        if (!shared.includes(marcador)) problemas.push(`shared_store.rs: falta ${marcador}`);
      }
      const rate = read('packages', 'api-gateway', 'src', 'rate_limit.rs');
      const cb = read('packages', 'api-gateway', 'src', 'circuit_breaker.rs');
      if (!rate.includes('consumir_compartido')) problemas.push('rate_limit.rs sin modo compartido');
      if (!cb.includes('permitir_con') || !cb.includes('registrar_fallo_con')) {
        problemas.push('circuit_breaker.rs sin modo compartido');
      }
      for (const rel of composes) {
        const contenido = read(rel);
        if (!contenido.includes('redis:')) problemas.push(`${rel}: falta servicio redis`);
        if (!contenido.includes('REDIS_URL: redis://:${REDIS_PASSWORD}@redis:6379/0')) {
          problemas.push(`${rel}: gateway sin REDIS_URL`);
        }
      }
      const env = read('.env.example');
      for (const marcador of ['REDIS_PASSWORD=', 'GATEWAY_REPLICAS=', 'READY_PROBE_TIMEOUT_MS=']) {
        if (!env.includes(marcador)) problemas.push(`.env.example: falta ${marcador}`);
      }
      assert.deepEqual(problemas, [], `Estado compartido:\n${problemas.join('\n')}`);
    });

    test('R-CD-16/R-AR-4: outbox sin locks durante publish y DLQ aislado por cola', () => {
      const problemas = [];
      for (const servicio of OUTBOX_SERVICES) {
        const outbox = read('packages', servicio, 'src', 'outbox.rs');
        const cuerpo = bloqueFuncion(outbox, 'const publicar_pendientes') ||
          bloqueFuncion(outbox, 'pub async fn publicar_pendientes');
        if (!cuerpo.includes('WITH lote AS')) {
          problemas.push(`${servicio}: outbox sin reclamo atómico por lote`);
        }
        const commit = cuerpo.indexOf('tx.commit()');
        const publish = cuerpo.indexOf('rabbit.publicar');
        if (commit < 0 || publish < 0 || commit > publish) {
          problemas.push(`${servicio}: mantiene la transacción abierta durante rabbit.publicar`);
        }
        if (!cuerpo.includes('publicado_en = NULL')) {
          problemas.push(`${servicio}: no libera el lease si falla la publicación`);
        }
      }
      for (const servicio of RABBIT_SERVICES) {
        const rabbit = read('packages', servicio, 'src', 'rabbit', 'mod.rs');
        const cuerpo = bloqueFuncion(rabbit, 'pub fn activar_reintento');
        if (!cuerpo.includes('Cada cola tiene su propia tarea') || !cuerpo.includes('tokio::spawn')) {
          problemas.push(`${servicio}: poller DLQ sin tarea aislada por cola`);
        }
      }
      assert.deepEqual(problemas, [], `Backpressure/DLQ:\n${problemas.join('\n')}`);
    });

    test('R-CD-16/R-TM-5: alertas de backup/DLQ y entrega de Alertmanager verificable', () => {
      const problemas = [];
      const alerts = read('infra', 'prometheus', 'rules', 'alerts.yml');
      for (const alerta of [
        'BackupSinExito',
        'BaseBackupSinExito',
        'MinIOBackupSinExito',
        'RabbitMQDLQProfundidad',
        'DLQDeadLettersPendientes',
        'DLQDeadLettersMuertos',
      ]) {
        if (!alerts.includes(`alert: ${alerta}`)) problemas.push(`alerts.yml: falta ${alerta}`);
      }
      const obs = read('docker-compose.observability.yml');
      for (const marcador of [
        '--collector.textfile.directory=/backups/metrics',
        'render-config.sh',
        'ALERTMANAGER_WEBHOOK_URL:?ALERTMANAGER_WEBHOOK_URL requerida',
      ]) {
        if (!obs.includes(marcador)) problemas.push(`observability: falta ${marcador}`);
      }
      const render = read('infra', 'alertmanager', 'render-config.sh');
      if (!render.includes('ALERTMANAGER_WEBHOOK_URL') || !render.includes('/bin/alertmanager')) {
        problemas.push('render-config.sh no valida ni expande el webhook');
      }
      if (!existsSync(join(repoRoot, 'scripts', 'tools', 'alert-delivery-check.mjs'))) {
        problemas.push('falta scripts/tools/alert-delivery-check.mjs');
      }
      const pkg = JSON.parse(read('package.json'));
      if (!pkg.scripts?.['alerts:verify']) problemas.push('package.json sin alerts:verify');
      const ci = read(WORKFLOWS_DIR, 'ci.yml');
      if (!ci.includes('npm run alerts:verify')) problemas.push('ci.yml no verifica entrega de Alertmanager');
      assert.deepEqual(problemas, [], `Alertas/backup:\n${problemas.join('\n')}`);
    });
  },
});
