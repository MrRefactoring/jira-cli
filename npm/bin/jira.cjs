#!/usr/bin/env node
const { spawn } = require('node:child_process');
const { basename } = require('node:path');
const { arch, platform } = process;
const { version, optionalDependencies } = require('../package.json');

const libc = platform === 'linux'
  ? (process.report.getReport().header.glibcVersionRuntime ? '-gnu' : '-musl')
  : '';
const pkg = `@jira.js/cli-${platform}-${arch}${libc}`;
const executable = platform === 'win32' ? 'jira.exe' : 'jira';
let file;
try {
  if (optionalDependencies[pkg] !== version || require(`${pkg}/package.json`).version !== version) {
    throw new Error('Unsupported or mismatched package');
  }
  file = require.resolve(`${pkg}/bin/${executable}`);
} catch {
  console.error(`Missing ${pkg}@${version}. Install @jira.js/cli with optional dependencies enabled.`);
  process.exit(1);
}
const name = basename(process.argv[1], '.cjs') === 'jrs' ? 'jrs' : 'jira';
const child = spawn(file, process.argv.slice(2), { argv0: name, stdio: 'inherit' });
child.once('error', () => {
  console.error(`Cannot run ${pkg}. Check file permissions.`);
  process.exitCode = 1;
});
child.once('exit', (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  else process.exitCode = code;
});
