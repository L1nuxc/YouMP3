import { readdirSync } from 'node:fs';
import { spawnSync } from 'node:child_process';

// These legacy suites import or launch the retired Node server, or run parity checks.
const legacy = new Set([
  'audit-regressions.test.mjs',
  'library.test.mjs',
  'reliability.test.mjs',
  'rust-parity.test.mjs',
]);
const tests = readdirSync('test')
  .filter((name) => name.endsWith('.test.mjs') && !legacy.has(name))
  .map((name) => 'test/' + name);
if (!tests.length) throw new Error('No local tests found');
const result = spawnSync(process.execPath, ['--test', ...tests], { stdio: 'inherit' });
if (result.error) throw result.error;
process.exitCode = result.status ?? 1;
