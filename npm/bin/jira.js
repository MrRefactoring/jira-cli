#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { basename } from 'node:path';
import { fileURLToPath } from 'node:url';
import manifest from '../package.json' with { type: 'json' };

const { arch, platform } = process;
const { version, optionalDependencies } = manifest;

const libc = platform === 'linux'
  ? (process.report.getReport().header.glibcVersionRuntime ? '-gnu' : '-musl')
  : '';
const pkg = `@jira.js/cli-${platform}-${arch}${libc}`;
const executable = platform === 'win32' ? 'jira.exe' : 'jira';
let file;
try {
  const { default: native } = await import(`${pkg}/package.json`, { with: { type: 'json' } });
  if (optionalDependencies[pkg] !== version || native.version !== version) {
    throw new Error('Unsupported or mismatched package');
  }
  file = fileURLToPath(import.meta.resolve(`${pkg}/bin/${executable}`));
} catch {
  console.error(`Missing ${pkg}@${version}. Install @jira.js/cli with optional dependencies enabled.`);
  process.exit(1);
}
const name = basename(process.argv[1], '.js') === 'jrs' ? 'jrs' : 'jira';
const child = spawn(file, process.argv.slice(2), { argv0: name, stdio: 'inherit' });
child.once('error', () => {
  console.error(`Cannot run ${pkg}. Check file permissions.`);
  process.exitCode = 1;
});
child.once('exit', (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  else process.exitCode = code;
});
