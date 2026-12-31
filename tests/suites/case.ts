// node case.ts ROOT WORK COMMAND...: runs COMMAND with each "@ROOT@" replaced by a private copy of the tree ROOT, made under WORK, and exits with its status.
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';

const [from, work, ...command] = process.argv.slice(2);
fs.mkdirSync(work, { recursive: true });
const root = path.join(fs.mkdtempSync(path.join(work, 'case-')), 'root');
// cp shares the blocks of the files with the original where the file system can.
execFileSync('cp', [...(process.platform === 'darwin' ? ['-cpR'] : ['-a', '--reflink=auto']), from, root]);
const [program, ...args] = command.map((word) => word.replaceAll('@ROOT@', root));
const { status, signal, error } = spawnSync(program, args, { stdio: 'inherit' });
// CTest ignores a nonzero status when a required output pattern matches.
process.stderr.write(`case.ts: ${signal ? `killed by ${signal}` : `exit ${status}`}\n`);
try {
  // A guest may leave a directory that its owner cannot list.
  execFileSync('chmod', ['-R', 'u+rwx', root]);
  fs.rmSync(path.dirname(root), { recursive: true });
} catch (cause) {
  throw new Error('case.ts: cleanup failed', { cause });
}
if (error) throw error;
process.exitCode = status ?? 124;
