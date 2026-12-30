import assert from 'node:assert/strict';
import { expect } from 'vitest';
import { test } from '../../../../tests/support/fixtures.ts';
import { elf, words } from '../../../../tests/support/arm_guest.ts';
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { drive, fingerprint, restore, run, start, type Session, type SparseSnapshot } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { compactPageSource, sparse } from '@armuser/linux/snapshot';
import { coreFile, incompatible, invalid, jit, recording, refusal } from '../../../../tests/support/aarch32.ts';

const linuxFile = process.env.ARMUSER_MODULE;
assert.ok(linuxFile);
const module = readFileSync(linuxFile);
const common = { module, fingerprint: await fingerprint(module), memoryBytes: 16 << 20, elf, argv: ['guest'] };
const host = (output: Buffer[] = []) => memoryHost({ stdout: bytes => output.push(Buffer.from(bytes)) });
const expected = Buffer.from([65, 0, 10]);

test('An ARM guest writes binary output and exits with the byte count', async () => {
  const output: Buffer[] = [];
  assert.deepEqual(await run({ ...common, host: host(output) }), { kind: 'exit', code: 3 });
  assert.deepEqual(Buffer.concat(output), expected);
});

const call = Buffer.from(elf);
words(call, 256, [0xe3a00020, 0xe3a01002, 0xe3a02003, 0xe3a03005, 0xe59f4008, 0xe12fff34, 0xe3a07001, 0xef000000, 0xffff1000]);
const calling = { ...common, elf: call, hostcallRegionSize: 4 };

test('An unhandled ARM host call stops at the requested address', async () => {
  const missing = await run({ ...calling, host: host() });
  assert.equal(missing.kind, 'stop');
  assert.equal(missing.reason, 'host');
  assert.match(missing.message, /0xffff1000.*no hostcall function/);
});

test('An ARM host call passes four registers and returns its result in r0', async () => {
  assert.deepEqual(await run({
    ...calling, host: host(),
    hostcall({ addr, state, tid }, session) {
      assert.equal(addr, 0xffff1000);
      assert.ok(state);
      assert.equal(state.pc, 0x10118n);
      const args = [state.x(0), state.x(1), state.x(2), state.x(3)];
      assert.deepEqual(args, [32n, 2n, 3n, 5n]);
      session.hostcallState(tid)!.setX(0, args.reduce((a, b) => a + b));
    },
  }), { kind: 'exit', code: 42 });
});

async function finish(session: Session, output: Buffer[]) {
  assert.deepEqual(await drive(session), { kind: 'exit', code: 3 });
  assert.deepEqual(Buffer.concat(output), expected);
}

async function* pages(thin: SparseSnapshot) {
  yield* thin.pages;
}

test.each(['full', 'sparse', 'streamed'])('An ARM guest resumes from a %s snapshot', async kind => {
  using original = await start({ ...common, host: host(), exactBudget: true });
  assert.equal(original.step(2).kind, 'yield');
  const snapshot = original.snapshot();
  const thin = sparse(original.snapshot({ dropCodeCache: true }));
  const output: Buffer[] = [];
  using resumed = await restore({ module, fingerprint: common.fingerprint, host: host(output),
    snapshot: kind === 'full' ? snapshot : kind === 'sparse' ? thin : { ...thin, pages: pages(thin) } });
  await finish(resumed, output);
});

test('Dropping the code cache leaves the original ARM session runnable', async () => {
  const output: Buffer[] = [];
  using original = await start({ ...common, host: host(output), exactBudget: true });
  assert.equal(original.step(2).kind, 'yield');
  original.snapshot();
  assert.ok(original.memoryReport().run.codeCacheBytes > 0);
  const thin = sparse(original.snapshot({ dropCodeCache: true }));
  assert.equal(original.memoryReport().run.codeCacheBytes, 0);
  assert.ok(thin.bytes < thin.size);
  await finish(original, output);
});

test('A compact snapshot preserves both the live and restored ARM sessions', async () => {
  const output: Buffer[] = [], restored: Buffer[] = [];
  using live = await start({ ...common, host: host(output), exactBudget: true, compactReserveBytes: 64 << 20 });
  assert.equal(live.step(2).kind, 'yield');
  const compact = live.compactSnapshot();
  using resumed = await restore({ module, fingerprint: common.fingerprint, host: host(restored), snapshot: compact,
    pageSource: compactPageSource(compact), residentLimitBytes: 1 << 20 });
  await finish(live, output);
  await finish(resumed, restored);
});

test('Revoking execute permission faults at the next ARM call', async () => {
  const revoke = Buffer.concat([elf, Buffer.alloc(4096)]);
  words(revoke, 68, [8192, 8192]);
  words(revoke, 256, [0xe59f401c, 0xe12fff34, 0xe1a00004, 0xe3a01a01, 0xe3a02001, 0xe3a0707d, 0xef000000, 0xe12fff34, 0xe7f000f0, 0x11000]);
  words(revoke, 4096, [0xe2800001, 0xe12fff1e]);
  const fault = await run({ ...common, elf: revoke, host: host(), jit });
  assert.equal(fault.kind, 'signal');
  assert.equal(fault.signal, 'SIGSEGV');
  assert.match(fault.message, /AArch32 memory access at pc 0x11000/);
});

const cliTest = test.extend('guest', ({ tempDir, runChild }) => {
  const file = join(tempDir, 'hello.elf');
  writeFileSync(file, elf);
  const program = join(import.meta.dirname, '../../dist/host-node/run.js');
  const cli = (...args: string[]) => runChild(process.execPath, [program, '--module', linuxFile, ...args, file], { allowFailure: true, encoding: 'buffer' });
  return { file, cli };
});

cliTest('The CLI preserves ARM stdout and exit status', async ({ guest: { cli } }) => {
  const normal = await cli();
  assert.equal(normal.status, 3, normal.stderr.toString());
  assert.deepEqual(normal.stdout, expected);
});

cliTest('The CLI reports ARM mappings and memory usage', async ({ guest: { cli } }) => {
  const report = await cli('--memory', '16M', '--memory-report');
  assert.equal(report.status, 3, report.stderr.toString());
  assert.deepEqual(report.stdout, expected);
  assert.match(report.stderr.toString(), /^00010000-00011000 r-xp 00000000 /m);
  assert.match(report.stderr.toString(), /==> run <==\n1 processes, \d+ mappings; memory 16\.1 MiB each/);
});

cliTest('The CLI refuses first-touch profiling for ARM EABI', async ({ guest: { cli, file } }) => {
  const profiling = await cli('--first-touch', file + '.touch');
  assert.notEqual(profiling.status, 0);
  assert.match(profiling.stderr.toString(), /ARM EABI.*unsupported/);
});

test('An ARM session rejects an incompatible AOT module', async () => {
  await expect(start({ ...common, host: host(), ...invalid })).rejects.toMatchObject(incompatible);
});

if (jit) {
  cliTest('The CLI reports a missing AOT section', async ({ guest: { cli } }) => {
    assert.match((await cli('--aot', coreFile)).stderr.toString(), /no custom section armuser.aot/);
  });

  cliTest('The CLI compiles one ARM page', async ({ guest: { cli } }) => {
    const run = await cli('--jit', '0', '--jit-stats');
    assert.equal(run.status, 3, run.stderr.toString());
    assert.equal(JSON.parse(run.stderr.toString()).pagesCompiled, 1);
  });

  cliTest('The CLI reuses the recorded ARM bundle', async ({ guest: { cli, file } }) => {
    const bundle = file + '.wasm';
    assert.equal((await cli('--jit', '0', '--aot-record', bundle)).status, 3);
    const installed = await cli('--aot', bundle, '--jit-stats');
    assert.equal(installed.status, 3);
    assert.deepEqual(installed.stdout, expected);
    assert.equal(JSON.parse(installed.stderr.toString()).aotMatches, 1);
  });
} else {
  test('The interpreter refuses ARM page recording', async () => {
    await expect(start({ ...common, host: host(), ...recording })).rejects.toMatchObject(refusal);
  });
}
