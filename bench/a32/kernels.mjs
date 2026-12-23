import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';

const [, , path, kernel, mode] = process.argv;
const output = [];
const session = await start({
  module: readFileSync(path),
  elf: readFileSync(`build/loops/k${kernel}`),
  argv: ['guest'],
  env: ['LC_ALL=C'],
  host: memoryHost({ stdout: (bytes) => output.push(Buffer.from(bytes)) }),
  memoryBytes: 256 << 20,
  jit: mode === 'compiled' ? { threshold: 0 } : undefined,
});
const before = process.threadCpuUsage();
let outcome;
do {
  outcome = session.step(200_000_000);
} while (outcome.kind === 'yield');
const { user, system } = process.threadCpuUsage(before);
assert.deepEqual(outcome, { kind: 'exit', code: 0 });
const compiled = session.jitStats().insns;
session.free();
assert.equal(compiled > 0, mode === 'compiled');
console.log(['bytes', 'hash', 'sort', 'search'][kernel - 1], mode, (user + system) / 1000, 'ms', compiled, 'compiled', Buffer.concat(output).toString().trim());
