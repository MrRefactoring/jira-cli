import { copyFile, mkdir, writeFile, chmod, readFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import manifest from './package.json' with { type: 'json' };

const [target, binary, output] = process.argv.slice(2);
const name = `@jira.js/cli-${target}`;
if (!output || !binary || manifest.optionalDependencies[name] !== manifest.version) {
  throw new Error('Use node npm/stage.mjs <target> <binary> <empty-directory>');
}
const cargo = await readFile(new URL('../Cargo.toml', import.meta.url), 'utf8');
if (cargo.match(/^version = "([^"]+)"/m)?.[1] !== manifest.version) {
  throw new Error('The npm and Cargo versions must match.');
}
const [platform, cpu, libc] = target.split('-');
if (platform !== process.platform || cpu !== process.arch ||
    (platform === 'linux' && libc !== (process.report.getReport().header.glibcVersionRuntime ? 'gnu' : 'musl'))) {
  throw new Error('Stage the binary on its target platform.');
}
const pkg = {
  name,
  version: manifest.version,
  description: `Jira CLI binary for ${target}`,
  license: manifest.license,
  repository: manifest.repository,
  files: ['bin'],
  os: [platform],
  cpu: [cpu],
  ...libc && { libc: [libc === 'gnu' ? 'glibc' : 'musl'] },
};
const dir = resolve(output);
await mkdir(dir);
await mkdir(join(dir, 'bin'));
const file = join(dir, 'bin', platform === 'win32' ? 'jira.exe' : 'jira');
await copyFile(binary, file);
await chmod(file, 0o755);
await copyFile(new URL('../LICENSE', import.meta.url), join(dir, 'LICENSE'));
await writeFile(join(dir, 'package.json'), JSON.stringify(pkg, null, 2) + '\n');
