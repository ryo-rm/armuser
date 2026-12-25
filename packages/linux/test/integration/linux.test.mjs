import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { beforeAll, test } from 'vitest';
import { run } from '@armuser/linux';
import { moduleOptions } from '@armuser/linux/host-node';
import { ending, hostFactory } from '../../../../tests/support/hosts.ts';
import { build, expectedFile, makeRoot, programs } from '../../../../tests/e2e/linux/oracle.mjs';

const moduleUrl = process.env.ARMUSER_MODULE;
const workDir = path.join(process.env.ARMUSER_E2E_DIR ?? '', 'linux');

const kind = process.env.ARMUSER_HOST ?? 'node';
beforeAll(() => {
  assert.ok(moduleUrl && process.env.ARMUSER_E2E_DIR, 'set ARMUSER_MODULE and ARMUSER_E2E_DIR (ctest does)');
  assert.ok(kind === 'node' || kind === 'memory', 'ARMUSER_HOST must be node or memory');
  build(programs, path.join(workDir, 'build'));
}, 120_000);

// A writable shared mapping of a file needs its identity (NodeHostOptions.fileIdentity). One run keeps its files, so device and inode name them.
const fileIdentity = (fd) => {
  const st = fs.fstatSync(fd, { bigint: true });
  return 1n + ((st.dev << 48n) ^ st.ino) % 0xffff_ffff_ffff_fffen;
};

// The directory of the named semaphores, which these hosts cannot make under the /dev they serve.
const namedSemaphores = new Set(['pshared']);
const virtualTime = new Set(['timers']);
function withVirtualTime(host) {
  let elapsed = 0n;
  host.clock = (id) => {
    if (id !== 0 && id !== 1) return -22n;
    elapsed += 1000n;
    return id === 0 ? 1735689600000000000n + elapsed : elapsed + 1000000000n;
  };
  host.sleep = (ns) => { elapsed += BigInt(ns); return 0; };
  return host;
}

for (const name of programs) {
  test(`${name}: the layer answers as Linux does`, async () => {
    assert.ok(fs.existsSync(expectedFile(name)), `no recorded output of ${name}: node tests/e2e/linux/oracle.mjs record WORKDIR`);
    const expected = fs.readFileSync(expectedFile(name), 'latin1');
    const buildDir = path.join(workDir, 'build'), root = path.join(workDir, `root-${name}`);
    makeRoot(root, buildDir);
    if (namedSemaphores.has(name)) fs.mkdirSync(path.join(root, 'dev', 'shm'), { recursive: true });
    const out = [];
    const sink = (b) => out.push(Buffer.from(b));
    const made = hostFactory(kind, root, { fileIdentity })({ stdin: new Uint8Array(0), stdout: sink, stderr: sink });
    const r = await run({ ...moduleOptions(moduleUrl), elf: fs.readFileSync(path.join(buildDir, name)), argv: [`/bin/${name}`], host: kind === 'node' && virtualTime.has(name) ? withVirtualTime(made) : made });
    const got = Buffer.concat(out).toString('latin1') + ending(r);
    assert.equal(got, expected);
  });
}
