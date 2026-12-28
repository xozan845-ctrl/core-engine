import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readText } from '../../engine/lib/fs.mjs';
import { checkEnv } from '../../engine/lib/env.mjs';
import { SERVICE_DESTINOS } from '../../config/env-allowlist.mjs';
import { GHCR_OWNER, SERVICES, WORKFLOWS_DIR } from '../../config/project.mjs';

/**
 * Reglas de entrega: los composes de stage/prod consumen las imágenes de GHCR
 * sin reconstruir (R-CD-3) y los workflows de release/promote/deploy existen y
 * cumplen su contrato (R-CD-1, R-CD-2, R-CD-8).
 */

// Exclusiones por entorno: desde ADR-0053 commissions se despliega en stage y
// producción (cobro centralizado + dispersión diaria). market-intelligence se
// despliega en stage y producción desde la Fase 6.
const EXCLUDED_FROM_STAGE = [];
const EXCLUDED_FROM_PROD = [];

const COMPOSES = [
  { rel: 'docker-compose.stage.yml', tag: 'stage', excluded: EXCLUDED_FROM_STAGE },
  { rel: 'docker-compose.yml', tag: 'prod', excluded: EXCLUDED_FROM_PROD },
];

const read = (...segments) => readText(join(repoRoot, ...segments));
const workflowsDirectory = join(repoRoot, WORKFLOWS_DIR);

export default defineSuite({
  id: 'delivery-compose',
  area: 'cd',
  rules: ['R-CD-1', 'R-CD-2', 'R-CD-3', 'R-CD-7', 'R-CD-8', 'R-CD-12', 'G-6'],
  mode: 'repo',
  run: ({ test, assert }) => {
    test('R-CD-3: los composes de stage/prod consumen GHCR, sin `build:`', () => {
      for (const { rel, tag, excluded } of COMPOSES) {
        assert.ok(existsSync(join(repoRoot, rel)), `falta ${rel}`);
        const content = read(rel);

        assert.ok(
          !/^\s*build:/m.test(content),
          `${rel} no debe contener \`build:\` (R-CD-3: se consume la imagen publicada)`,
        );

        for (const svc of SERVICES.filter((s) => !excluded.includes(s))) {
          const image = `image: ghcr.io/${GHCR_OWNER}/core-engine-${svc}:${tag}`;
          assert.ok(content.includes(image), `${rel}: falta \`${image}\``);
          assert.ok(
            content.includes('pull_policy: always'),
            `${rel}: falta \`pull_policy: always\` para forzar la imagen promovida`,
          );
        }
      }
    });

    test('ADR-0053: stage y producción despliegan commissions y su readiness', () => {
      const stage = read('docker-compose.stage.yml');
      assert.match(stage, /^ {2}commissions-service:$/m, 'stage debe definir commissions-service');
      assert.ok(
        stage.includes(
          `image: ghcr.io/${GHCR_OWNER}/core-engine-commissions-service:stage`,
        ),
        'stage debe consumir la imagen :stage de commissions-service',
      );
      assert.match(
        stage,
        /^ {6}ENTORNO: stage$/m,
        'el gateway de stage debe declarar ENTORNO=stage para incluirlo en /ready',
      );

      const prod = read('docker-compose.yml');
      assert.match(
        prod,
        /^ {2}commissions-service:$/m,
        'produccion debe definir commissions-service (ADR-0053)',
      );
      assert.ok(
        prod.includes(
          `image: ghcr.io/${GHCR_OWNER}/core-engine-commissions-service:prod`,
        ),
        'produccion debe consumir la imagen :prod de commissions-service',
      );

      for (const [rel, tag] of [
        ['docker-compose.stage.yml', 'stage'],
        ['docker-compose.yml', 'prod'],
      ]) {
        const content = read(rel);
        assert.match(
          content,
          /^ {2}market-intelligence-service:$/m,
          `${rel} debe definir market-intelligence-service (Fase 6)`,
        );
        assert.ok(
          content.includes(
            `image: ghcr.io/${GHCR_OWNER}/core-engine-market-intelligence-service:${tag}`,
          ),
          `${rel} debe consumir la imagen :${tag} de market-intelligence-service`,
        );
      }
    });

    test('dev construye local: `docker-compose.dev.yml` define los 11 microservicios con `build:`', () => {
      const rel = 'docker-compose.dev.yml';
      assert.ok(existsSync(join(repoRoot, rel)), `falta ${rel}`);
      const content = read(rel);

      assert.ok(
        /^\s*build:/m.test(content),
        `${rel} debe construir local (\`build:\`), no consumir imágenes de GHCR`,
      );
      for (const svc of SERVICES) {
        assert.ok(
          content.includes(`SERVICIO: ${svc}`),
          `${rel}: falta el servicio \`${svc}\``,
        );
      }
    });

    test('R-CD-1/R-CD-3/R-CD-8: existen los workflows de entrega con su contrato', () => {
      const files = ['ci.yml', 'release.yml', 'promote.yml', 'deploy.yml', 'e2e.yml'];
      const missing = files.filter((f) => !existsSync(join(workflowsDirectory, f)));
      assert.deepEqual(missing, [], `Faltan workflows (R-CD-1): ${missing.join(', ')}`);

      const release = read('.github', 'workflows', 'release.yml');
      assert.ok(
        release.includes("'v*.*.*'"),
        'release.yml debe dispararse con tags v*.*.* (R-CD-1)',
      );
      assert.ok(
        /merge-base --is-ancestor/.test(release),
        'release.yml debe verificar procedencia en main (R-CD-2)',
      );
      assert.ok(
        release.includes('scripts/tools/release-check.mjs'),
        'release.yml debe validar tag, monotonicidad y versiones con release-check (R-CD-1/R-CD-2)',
      );
      assert.ok(
        existsSync(join(repoRoot, 'scripts', 'tools', 'release-check.mjs')),
        'falta scripts/tools/release-check.mjs',
      );
      assert.ok(
        /dry_run/.test(release),
        'release.yml debe ofrecer dry_run (R-CD-8)',
      );

      const promote = read('.github', 'workflows', 'promote.yml');
      assert.ok(
        /RepoDigests|@sha256/.test(promote),
        'promote.yml debe promover por digest (R-CD-3)',
      );

      const deploy = read('.github', 'workflows', 'deploy.yml');
      assert.ok(
        deploy.includes('npm run demo'),
        'deploy.yml debe ejecutar el smoke E2E de dev (R-CD-12)',
      );
      assert.ok(
        deploy.includes('npm run smoke:remote'),
        'deploy.yml debe ejecutar el smoke remoto en stage/prod (R-CD-12)',
      );
      assert.ok(
        existsSync(join(repoRoot, 'scripts', 'tools', 'smoke-remote.mjs')),
        'falta scripts/tools/smoke-remote.mjs',
      );

      const e2e = read('.github', 'workflows', 'e2e.yml');
      assert.ok(
        e2e.includes('docker-compose.dev.yml'),
        'e2e.yml debe levantar el stack dev (G-6)',
      );
      assert.ok(
        e2e.includes('cp .env.example .env'),
        'e2e.yml debe materializar la plantilla de entorno antes de levantar el stack',
      );
      assert.ok(
        e2e.includes('npm run demo'),
        'e2e.yml debe ejecutar el flujo E2E completo (G-6)',
      );
      assert.ok(
        e2e.includes('UnhandledPromiseRejection') && e2e.includes('nivel":"error'),
        'e2e.yml debe fallar ante errores estructurados o excepciones no controladas (R-E-8)',
      );
      assert.ok(
        e2e.includes('workflow_call'),
        'e2e.yml debe ser invocable como gate de release (G-6)',
      );
      assert.ok(
        release.includes('uses: ./.github/workflows/e2e.yml'),
        'release.yml debe ejecutar el gate E2E antes de las imágenes (G-6)',
      );
      assert.match(
        release,
        /needs:\s*\[gate,\s*e2e\]/,
        'images debe depender de gate y e2e (G-6)',
      );
      assert.ok(
        deploy.includes("if: github.event.inputs.environment != 'prod'") &&
          deploy.includes('cp .env.example .env'),
        'deploy.yml debe materializar la plantilla de entorno en dev y stage',
      );
    });

    test('R-CD-7: compose y plantillas de entorno están alineados y sin secretos', () => {
      const problems = checkEnv(repoRoot);
      assert.deepEqual(
        problems,
        [],
        `Entornos inconsistentes (R-CD-7):\n${problems.join('\n')}`,
      );
    });

    test('R-CD-7: hay plantilla de entorno por entorno y `.env.*` está ignorado', () => {
      for (const f of ['.env.example', '.env.stage.example', '.env.production.example']) {
        assert.ok(existsSync(join(repoRoot, f)), `falta la plantilla ${f}`);
      }

      const gi = read('.gitignore');
      assert.match(
        gi,
        /^\.env\.\*$/m,
        '.gitignore debe ignorar `.env.*` (los secretos por entorno nunca se versionan)',
      );
      assert.match(
        gi,
        /^!\.env\*\.example$/m,
        '.gitignore debe re-incluir las plantillas `*.example`',
      );
    });

    test('R-CD-7: cada microservicio usa su propio rol PostgreSQL y db-migrate recibe sus URLs', () => {
      for (const rel of [
        'docker-compose.yml',
        'docker-compose.stage.yml',
        'docker-compose.dev.yml',
      ]) {
        const content = read(rel);
        assert.ok(
          !content.includes('DATABASE_URL: ${DATABASE_URL}'),
          `${rel}: los servicios no deben compartir DATABASE_URL`,
        );
        for (const destino of SERVICE_DESTINOS) {
          assert.ok(
            content.includes(`DATABASE_URL: \${DATABASE_URL_${destino}:?`),
            `${rel}: falta la URL propia del servicio ${destino}`,
          );
          assert.ok(
            content.includes(`DATABASE_URL_${destino}: \${DATABASE_URL_${destino}:?`),
            `${rel}: db-migrate debe recibir DATABASE_URL_${destino}`,
          );
        }
        assert.equal(
          (content.match(/DATABASE_URL: \$\{DATABASE_URL_[A-Z]+:\?/g) ?? []).length,
          SERVICE_DESTINOS.length,
          `${rel}: debe haber exactamente una URL propia por microservicio`,
        );
      }
      for (const rel of ['docker-compose.yml', 'docker-compose.stage.yml']) {
        assert.ok(
          !read(rel).includes('CORE_ENGINE_APP_PASSWORD'),
          `${rel}: el rol legado compartido no debe recibir secretos en stage/prod`,
        );
      }
    });

    test('R-DS-5/R-CD-7: las claves internas son por destino y el gateway no comparte la suya', () => {
      for (const rel of [
        'docker-compose.yml',
        'docker-compose.stage.yml',
        'docker-compose.dev.yml',
      ]) {
        const content = read(rel);
        for (const destino of SERVICE_DESTINOS) {
          const variable = `INTERNAL_API_KEY_${destino}`;
          assert.ok(
            content.includes(`${variable}: \${${variable}:?`),
            `${rel}: falta la clave interna por destino ${variable}`,
          );
        }
        assert.equal(
          (content.match(/^ {6}INTERNAL_API_KEY:/gm) ?? []).length,
          1,
          `${rel}: INTERNAL_API_KEY genérico solo puede estar en el gateway`,
        );
      }
    });

    test('R-CD-7/R-CD-9: compose segmenta redes y solo gateway/MinIO publican puertos', () => {
      for (const rel of ['docker-compose.yml', 'docker-compose.stage.yml']) {
        const content = read(rel);
        assert.ok(!content.includes('env_file:'), `${rel}: no debe usar env_file global`);
        assert.match(
          content,
          /^networks:\n {2}core-engine:\n {4}internal: true\n {2}edge: \{\}\n {2}egress: \{\}/m,
          `${rel}: core-engine debe ser interna y edge/egress deben existir`,
        );
        assert.equal(
          (content.match(/^ {4}ports:/gm) ?? []).length,
          2,
          `${rel}: solo gateway y MinIO deben publicar puertos`,
        );
      }
      const dev = read('docker-compose.dev.yml');
      assert.ok(!dev.includes('env_file:'), 'dev no debe usar env_file global');
      assert.match(
        dev,
        /^networks:\n {2}core-engine:\n {4}internal: true\n {2}edge: \{\}\n {2}egress: \{\}/m,
        'dev debe conservar la segmentación de redes',
      );
      assert.match(
        read('docker-compose.yml'),
        / {2}gateway:[\s\S]*? {4}networks:\n {6}- core-engine\n {6}- edge/,
        'el gateway debe ser la entrada desde edge a la red interna',
      );
      assert.match(
        read('docker-compose.yml'),
        / {2}postgres:[\s\S]*? {4}networks:\n {6}- core-engine\n\n/,
        'postgres no debe exponerse en edge/egress en producción',
      );
    });
  },
});
