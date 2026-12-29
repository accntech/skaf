import { resolve } from 'node:path';

const [command, ...options] = Bun.argv.slice(2);
if (command !== 'check' && command !== 'test') {
  throw new Error('Expected a Cargo check or test command');
}

const core = resolve(import.meta.dir, '..');
const workspaces = [
  { directory: core, prefix: ['xtask', 'cargo'] },
  { directory: resolve(core, 'cli'), prefix: [] },
  { directory: resolve(core, 'cli/verification'), prefix: [] },
  { directory: resolve(core, 'cli/verification/prc'), prefix: [] },
  { directory: resolve(core, 'xtask'), prefix: [] },
];

let exitCode = 0;
for (const { directory, prefix } of workspaces) {
  const result = Bun.spawnSync(
    ['cargo', ...prefix, command, '--locked', '--workspace', ...options],
    { cwd: directory, stdout: 'inherit', stderr: 'inherit', stdin: 'inherit' },
  );
  if (result.exitCode !== 0 && exitCode === 0) {
    exitCode = result.exitCode ?? 1;
  }
}
process.exitCode = exitCode;
