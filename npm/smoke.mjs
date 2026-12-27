import { execFileSync, spawnSync } from 'node:child_process';
import { copyFile, mkdtemp, mkdir, writeFile, readFile, rm } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { tmpdir } from 'node:os';
import { strict as assert } from 'node:assert';
import { fileURLToPath } from 'node:url';
import manifest from './package.json' with { type: 'json' };

const libc = process.platform === 'linux'
  ? (process.report.getReport().header.glibcVersionRuntime ? '-gnu' : '-musl')
  : '';
const target = `${process.platform}-${process.arch}${libc}`;
const root = await mkdtemp(join(tmpdir(), 'jira-npm-'));
const work = join(root, 'test consumer');
const npm = (...args) => execFileSync(process.execPath, [process.env.npm_execpath, ...args], {
  cwd: work, encoding: 'utf8',
});

try {
  const source = resolve(process.argv[2] ?? (process.platform === 'win32' ? '../target/release/jira.exe' : '../target/release/jira'));
  const native = join(root, 'native');
  await mkdir(work);
  await writeFile(join(work, 'package.json'), '{"name":"test-install","private":true}');
  execFileSync(process.execPath, ['stage.mjs', target, source, native]);
  const pack = dir => npm('pack', dir, '--silent', '--ignore-scripts').trim();
  const platformPackage = pack(native);
  npm('install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund', pack(process.cwd()), platformPackage);
  const license = await readFile(new URL('../LICENSE', import.meta.url), 'utf8');
  for (const pkg of [manifest.name, `@jira.js/cli-${target}`]) {
    assert.equal(await readFile(join(work, 'node_modules', pkg, 'LICENSE'), 'utf8'), license);
  }
  const launcher = join(work, 'node_modules', manifest.name, manifest.bin.jira);
  const run = (...args) => execFileSync(process.execPath, [launcher, ...args], { encoding: 'utf8' });
  assert.equal(JSON.parse(run('version')).version, manifest.version);
  for (const name of ['jira', 'jrs']) {
    const script = execFileSync(process.execPath, [join(work, 'node_modules', manifest.name, manifest.bin[name])], {
      env: { ...process.env, JIRA_COMPLETE: 'zsh' }, encoding: 'utf8',
    });
    assert.equal(script.split(/\r?\n/)[0], '#compdef ' + name);
    if (process.platform !== 'win32') {
      const file = join(work, 'node_modules', '.bin', name);
      assert.equal(JSON.parse(execFileSync(file, ['version'])).version, manifest.version);
    }
  }
  const preview = JSON.parse(run('api', 'cloud', 'issues', 'get', 'DEMO-1', '--dry-run'));
  assert.equal(preview.path, '/rest/api/3/issue/DEMO-1');
  const config = join(root, 'shell');
  const postinstall = join(work, 'node_modules', manifest.name, 'bin', 'postinstall.js');
  const setup = overrides => execFileSync(process.execPath, [postinstall], {
    env: { ...process.env, CI: undefined, JIRA_NO_COMPLETION: undefined,
      JIRA_COMPLETE: undefined, SHELL: '/bin/fish', XDG_CONFIG_HOME: config,
      XDG_DATA_HOME: join(root, 'data'), npm_config_global: 'true', ...overrides },
  });
  setup({ npm_config_global: undefined });
  setup({ JIRA_NO_COMPLETION: '1' });
  setup({ CI: 'true' });
  await assert.rejects(readFile(join(config, 'fish', 'completions', 'jira.fish')), { code: 'ENOENT' });
  setup({});
  for (const name of ['jira', 'jrs']) {
    const script = await readFile(join(config, 'fish', 'completions', name + '.fish'), 'utf8');
    assert.ok(script.includes('--command ' + name));
  }
  const packageName = `@jira.js/cli-${target}`;
  const nativeManifest = join(work, 'node_modules', packageName, 'package.json');
  await writeFile(nativeManifest, JSON.stringify({ name: packageName, version: '0.0.0-mismatch' }));
  const mismatch = spawnSync(process.execPath, [launcher, 'version'], { encoding: 'utf8' });
  assert.equal(mismatch.status, 1);
  assert.ok(mismatch.stderr.includes(`${packageName}@${manifest.version}`));
  if (process.env.JIRA_PACKAGE_DIR) {
    const output = resolve(process.env.JIRA_PACKAGE_DIR);
    await mkdir(output, { recursive: true });
    await copyFile(join(work, platformPackage), join(output, platformPackage));
    const ext = process.platform === 'win32' ? '.exe' : '';
    const archive = join(output, `jira-cli-${manifest.version}-${target}.tar.gz`);
    execFileSync('tar', ['-czf', archive, 'LICENSE', 'README.md', 'CHANGELOG.md', 'docs/man/jira.1',
      '-C', 'target/release', 'jira' + ext, 'jrs' + ext], { cwd: fileURLToPath(new URL('../', import.meta.url)) });
  }
  console.log(`Verified ${manifest.name}@${manifest.version} on ${target}`);
} finally {
  await rm(root, { recursive: true, force: true });
}
