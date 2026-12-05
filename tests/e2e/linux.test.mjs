// The Linux layer against a real kernel: each system-call test program of tests/e2e/linux prints on the layer exactly what it printed on AArch64 Linux
// (tests/e2e/linux/expected, recorded by tests/e2e/linux/oracle.mjs), and exits with the same status.
// Environment: ARMUSER_MODULE is the built armuser_linux_emscripten.mjs. ARMUSER_E2E_DIR is a directory in the build tree. ARMUSER_LLVM_BIN holds clang and lld.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { before, test } from 'node:test';
import { ending, hostFactory, kind, run } from './hosts.mjs';
import { build, expectedFile, makeRoot, programs } from './linux/oracle.mjs';

const moduleUrl = process.env.ARMUSER_MODULE;
const workDir = path.join(process.env.ARMUSER_E2E_DIR ?? '', 'linux');

before(() => {
  build(programs, path.join(workDir, 'build'));
});

// The programs whose answers depend on how late a timer of this machine is run under virtual time on the Node host too, with the clock of the
// memory host: a microsecond passes at each reading and a sleep passes at once.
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
    assert.ok(moduleUrl && process.env.ARMUSER_E2E_DIR, 'set ARMUSER_MODULE and ARMUSER_E2E_DIR (ctest does)');
    assert.ok(fs.existsSync(expectedFile(name)), `no recorded output of ${name}: node tests/e2e/linux/oracle.mjs record WORKDIR`);
    const expected = fs.readFileSync(expectedFile(name), 'latin1');
    assert.match(expected, /\nexit \d+\n$/, 'the recorded output ends with the exit status');
    const buildDir = path.join(workDir, 'build'), root = path.join(workDir, `root-${name}`);
    makeRoot(root, buildDir);
    const out = [];
    const sink = (b) => out.push(Buffer.from(b));
    const made = hostFactory(root)({ stdin: new Uint8Array(0), stdout: sink, stderr: sink });
    const r = await run({ module: moduleUrl, elf: fs.readFileSync(path.join(buildDir, name)), argv: [`/bin/${name}`], host: kind === 'node' && virtualTime.has(name) ? withVirtualTime(made) : made });
    const got = Buffer.concat(out).toString('latin1') + ending(r);
    assert.equal(got, expected);
  });
}
