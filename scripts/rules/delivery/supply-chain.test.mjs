import { existsSync, readdirSync } from 'node:fs';
import { join, relative } from 'node:path';
import { defineSuite } from '../../engine/suite.mjs';
import { repoRoot } from '../../engine/lib/paths.mjs';
import { readText, walkFiles } from '../../engine/lib/fs.mjs';
import { SERVICES, WORKFLOWS_DIR } from '../../config/project.mjs';
import { checkPolicy } from '../../tools/cargo-audit-policy.mjs';

/**
 * Cadena de suministro reproducible (R-DS-7, R-CD-14/R-CD-15):
 *  - imágenes base fijadas por digest y runtime sin apt-get upgrade;
 *  - Actions externas fijadas por SHA;
 *  - workspace virtual con un único Cargo.lock y rust-version común;
 *  - excepciones de advisories con caducidad y sincronizadas con cargo-deny;
 *  - Dependabot sin bloques de la etapa NestJS y con un único bloque Cargo.
 */
const leer = (...partes) => readText(join(repoRoot, ...partes));

const dockerfiles = [
  'packages/Dockerfile.template',
  ...SERVICES.map((servicio) => `packages/${servicio}/Dockerfile`),
];

function bloquesLock(texto) {
  return texto
    .split('[[package]]')
    .slice(1)
    .map((bloque) => ({
      name: (bloque.match(/^name = "([^"]+)"/m) ?? [])[1],
      version: (bloque.match(/^version = "([^"]+)"/m) ?? [])[1],
    }))
    .filter((pkg) => pkg.name && pkg.version);
}

export default defineSuite({
  id: 'delivery-supply-chain',
  area: 'cd',
  rules: ['R-DS-7', 'R-CD-14', 'R-CD-15', 'R-CI-5'],
  mode: 'repo',
  run: ({ test, assert }) => {
    test('R-CD-14/R-CD-15: Dockerfiles con imágenes base por digest y sin apt-get upgrade', () => {
      const problemas = [];
      const digestsRust = new Set();
      const digestsDebian = new Set();

      for (const archivo of dockerfiles) {
        const ruta = join(repoRoot, archivo);
        if (!existsSync(ruta)) {
          problemas.push(`${archivo}: no existe`);
          continue;
        }
        const contenido = readText(ruta);
        const froms = [...contenido.matchAll(/^FROM\s+(.+)$/gm)].map((m) => m[1].trim());
        if (froms.length < 2) {
          problemas.push(`${archivo}: se esperaban etapas build y runtime`);
        }
        for (const from of froms) {
          if (!/^[^\s@]+@sha256:[0-9a-f]{64}(?:\s+AS\s+\w+)?$/i.test(from)) {
            problemas.push(`${archivo}: FROM sin digest inmutable: ${from}`);
          }
        }
        const build = froms.find((from) => from.startsWith('rust:'));
        const runtime = froms.find((from) => from.startsWith('debian:'));
        if (!build?.startsWith('rust:1.94.1-bookworm@sha256:')) {
          problemas.push(`${archivo}: build debe usar rust:1.94.1-bookworm@sha256:…`);
        } else {
          digestsRust.add(build.split(/\s+/)[0]);
        }
        if (!runtime?.startsWith('debian:bookworm-slim@sha256:')) {
          problemas.push(`${archivo}: runtime debe usar debian:bookworm-slim@sha256:…`);
        } else {
          digestsDebian.add(runtime.split(/\s+/)[0]);
        }
        if (/apt-get\s+upgrade/i.test(contenido)) {
          problemas.push(`${archivo}: prohibido apt-get upgrade en la imagen (parcheo no determinista)`);
        }
        if (!/cargo build --release --locked -p \S+/.test(contenido)) {
          problemas.push(`${archivo}: debe compilar con cargo build --release --locked -p <servicio>`);
        }
        if (/\/repo\/packages\/[^/]+\/target\/release\//.test(contenido)) {
          problemas.push(`${archivo}: el binario del workspace vive en /repo/target/release/`);
        }
        if (!archivo.endsWith('Dockerfile.template')) {
          for (const linea of contenido.split(/\r?\n/)) {
            const limpia = linea.trim();
            if (!limpia.startsWith('COPY ')) continue;
            const tokens = limpia.split(/\s+/).slice(1);
            if (tokens.some((token) => token.startsWith('--from'))) continue;
            if (tokens.length < 2) continue;
            for (const origen of tokens.slice(0, -1)) {
              if (!origen.includes('<') && !existsSync(join(repoRoot, origen))) {
                problemas.push(`${archivo}: COPY con origen inexistente: ${origen}`);
              }
            }
          }
        }
      }

      if (digestsRust.size > 1) {
        problemas.push(`los Dockerfiles usan ${digestsRust.size} digests distintos para rust`);
      }
      if (digestsDebian.size > 1) {
        problemas.push(`los Dockerfiles usan ${digestsDebian.size} digests distintos para debian`);
      }
      assert.deepEqual(problemas, [], `Imágenes base no reproducibles:\n${problemas.join('\n')}`);
    });

    test('R-CD-15: workspace virtual con Cargo.lock único y rust-version alineada', () => {
      const problemas = [];
      const rootCargo = join(repoRoot, 'Cargo.toml');
      if (!existsSync(rootCargo)) {
        assert.fail('falta Cargo.toml del workspace virtual en la raíz');
      }
      const cargo = readText(rootCargo);
      if (!/^\[workspace\]$/m.test(cargo)) problemas.push('Cargo.toml raíz sin [workspace]');
      if (!/^resolver\s*=\s*"2"$/m.test(cargo)) problemas.push('workspace sin resolver = "2"');
      if (!/^members\s*=\s*\[\s*"packages\/\*"\s*\]$/m.test(cargo)) {
        problemas.push('workspace debe declarar members = ["packages/*"]');
      }
      if (!/^\[workspace\.package\][\s\S]*^rust-version\s*=\s*"1\.94\.1"$/m.test(cargo)) {
        problemas.push('workspace debe fijar [workspace.package] rust-version = "1.94.1"');
      }

      const lock = join(repoRoot, 'Cargo.lock');
      if (!existsSync(lock)) problemas.push('falta Cargo.lock en la raíz del workspace');

      const paquetes = readdirSync(join(repoRoot, 'packages'), { withFileTypes: true })
        .filter((entrada) => entrada.isDirectory() && existsSync(join(repoRoot, 'packages', entrada.name, 'Cargo.toml')))
        .map((entrada) => entrada.name);
      for (const paquete of paquetes) {
        if (existsSync(join(repoRoot, 'packages', paquete, 'Cargo.lock'))) {
          problemas.push(`packages/${paquete}/Cargo.lock: lockfile por servicio obsoleto; usar el raíz`);
        }
        const manifiesto = leer('packages', paquete, 'Cargo.toml');
        if (!/^rust-version\.workspace\s*=\s*true$/m.test(manifiesto)) {
          problemas.push(`packages/${paquete}/Cargo.toml: debe heredar rust-version.workspace`);
        }
      }
      const cratesCompartidas = ['api-scopes', 'idempotencia-http'];
      const servicios = paquetes.filter((paquete) => !cratesCompartidas.includes(paquete));
      for (const servicio of SERVICES) {
        if (!paquetes.includes(servicio)) {
          problemas.push(`${servicio}: no está en los miembros del workspace`);
        }
      }
      for (const crate of cratesCompartidas) {
        if (!paquetes.includes(crate)) {
          problemas.push(`${crate} debe ser miembro del workspace`);
        }
      }
      for (const archivo of dockerfiles) {
        const dockerfile = leer(archivo);
        if (!dockerfile.includes('COPY Cargo.toml Cargo.lock ./')) {
          problemas.push(`${archivo}: no copia el workspace raíz`);
        }
        for (const crate of cratesCompartidas) {
          if (!dockerfile.includes(`COPY packages/${crate} ./packages/${crate}`)) {
            problemas.push(`${archivo}: no copia la crate compartida ${crate}`);
          }
        }
        for (const paquete of servicios) {
          const patron = `COPY packages/${paquete}/Cargo.toml packages/${paquete}/Cargo.toml`;
          if (!dockerfile.includes(patron)) {
            problemas.push(`${archivo}: falta el manifiesto del miembro ${paquete} para --locked`);
          }
        }
        if (
          archivo.endsWith('Dockerfile.template') &&
          !dockerfile.includes('COPY packages/<servicio>/Cargo.toml packages/<servicio>/Cargo.toml')
        ) {
          problemas.push(`${archivo}: falta el manifiesto del servicio nuevo (<servicio>)`);
        }
      }
      if (existsSync(lock)) {
        const bloques = bloquesLock(readText(lock));
        const reqwest = new Set(bloques.filter((p) => p.name === 'reqwest').map((p) => p.version));
        if (reqwest.size > 1) {
          problemas.push(`Cargo.lock mantiene deriva de reqwest: ${[...reqwest].join(', ')}`);
        }
      }
      assert.deepEqual(problemas, [], `Workspace Rust:\n${problemas.join('\n')}`);
    });

    test('R-DS-7/R-CD-15: excepciones con caducidad, deny.toml sincronizado y auditoría periódica', () => {
      const { entries, problems } = checkPolicy({ root: repoRoot });
      assert.deepEqual(problems, [], `Política de advisories:\n${problems.join('\n')}`);
      assert.ok(entries.length >= 0, 'política inválida');
      for (const entry of entries) {
        assert.match(entry.id, /^(?:RUSTSEC|GHSA)-/, `ID inválido: ${entry.id}`);
        assert.ok(entry.owner && entry.reason, `excepción ${entry.id} sin owner/reason`);
      }
      const deny = leer('deny.toml');
      assert.match(deny, /unknown-registry\s*=\s*"deny"/);
      assert.match(deny, /unknown-git\s*=\s*"deny"/);
      assert.match(deny, /wildcards\s*=\s*"deny"/);

      const ci = leer('.github/workflows/ci.yml');
      assert.match(ci, /^ {2}supply-chain:$/m, 'ci.yml sin job supply-chain');
      assert.match(ci, /npm run supply-chain:check/);
      assert.match(ci, /npm run supply-chain:audit/);
      assert.match(ci, /npm run supply-chain:deny/);
      assert.match(
        ci,
        /needs: \[rules-check, supply-chain, lint, integration-catalog, rls-integration, rust, docker-build\]/,
        'build debe exigir supply-chain',
      );

      const periodico = leer('.github/workflows/supply-chain.yml');
      assert.match(periodico, /^\s*schedule:/m, 'supply-chain.yml debe ser periódico');
      assert.match(periodico, /cron:\s*'0 4 \* \* 1'/);
      assert.match(periodico, /npm run supply-chain:check/);
      assert.match(periodico, /npm run supply-chain:audit/);
      assert.match(periodico, /npm run supply-chain:deny/);

      const politica = leer('docs/cadena-suministro.md');
      assert.match(politica, /revisión trimestral/i);
      assert.match(politica, /evidencia/i);
    });

    test('R-CI-5/R-CD-15: Actions externas fijadas por SHA y Dependabot limpio', () => {
      const problemas = [];
      const workflows = walkFiles(join(repoRoot, WORKFLOWS_DIR), (nombre) => nombre.endsWith('.yml'));
      for (const archivo of workflows) {
        const lineas = readText(archivo).split(/\r?\n/);
        for (let i = 0; i < lineas.length; i += 1) {
          const linea = lineas[i];
          if (!linea.trim().startsWith('uses:') && !/^\s+uses:/.test(linea)) continue;
          const match = linea.match(/uses:\s*([^\s#]+)/);
          if (!match) continue;
          const ref = match[1];
          if (ref.startsWith('./') || ref.startsWith('docker://')) continue;
          if (!/@[0-9a-f]{40}$/.test(ref)) {
            problemas.push(`${relative(repoRoot, archivo)}:${i + 1} acción sin SHA: ${ref}`);
          }
        }
      }
      assert.deepEqual(problemas, [], `Acciones sin pin:\n${problemas.join('\n')}`);

      const dependabot = leer('.github', 'dependabot.yml');
      if (/nestjs|vitest|amqplib|@types\//i.test(dependabot)) {
        problemas.push('dependabot.yml conserva bloques de la etapa NestJS');
      }
      const bloquesCargo = dependabot.match(/package-ecosystem:\s*"cargo"/g) ?? [];
      if (bloquesCargo.length !== 1) {
        problemas.push(`dependabot.yml debe tener 1 bloque cargo en la raíz (tiene ${bloquesCargo.length})`);
      }
      const bloques = dependabot.split(/^\s*-\s+package-ecosystem:/m).slice(1);
      if (bloques.length !== 3) {
        problemas.push(`dependabot.yml debe declarar 3 ecosistemas (actions, npm, cargo); tiene ${bloques.length}`);
      }
      for (const bloque of bloques) {
        if (!/directory:\s*"\/"/.test(bloque)) problemas.push('Dependabot debe apuntar a la raíz del repo');
        if (!/target-branch:\s*"develop"/.test(bloque)) {
          problemas.push('Dependabot debe apuntar a develop');
        }
      }
      assert.deepEqual(problemas, [], `Dependabot/acciones:\n${problemas.join('\n')}`);
    });
  },
});
