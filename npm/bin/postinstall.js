import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const { npm_config_global, JIRA_NO_COMPLETION, CI } = process.env;
if (npm_config_global === 'true' && JIRA_NO_COMPLETION !== '1' && CI === undefined) {
  const launcher = fileURLToPath(new URL('./jira.js', import.meta.url));
  const result = spawnSync(process.execPath, [launcher, 'completion', 'install', '--automatic', '--no-input'], {
    stdio: 'ignore',
  });
  if (result.status !== 0) console.warn('Run jira completion install to finish shell setup.');
}
