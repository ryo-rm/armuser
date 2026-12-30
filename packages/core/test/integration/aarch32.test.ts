import { assert, expect, test } from 'vitest';
import { elf, words } from '../../../../tests/support/arm_guest.ts';
import { readFileSync } from 'node:fs';
import { loadCore, type Engine, type AotPage } from '@armuser/core';
import { coreFile, incompatible, invalid, jit, recording, refusal } from '../../../../tests/support/aarch32.ts';

const architecture = 'aarch32';
const core = await loadCore({ module: readFileSync(coreFile) });

function execute(engine: Engine) {
  engine.map(65536, 4096, { read: true, execute: true });
  engine.write(65536, elf);
  const cpu = engine.newCpu();
  const regs = cpu.readAarch32();
  regs.r[15] = 0x10100;
  cpu.writeAarch32(regs);
  assert.deepEqual(cpu.run({ budget: 20 }), { kind: 'syscall', imm: 0 });
  assert.equal(cpu.readAarch32().r[1], 0x1011c);
}

test('An ARM syscall leaves the buffer address in r1', () => {
  using engine = core.newEngine({ architecture, jit });
  execute(engine);
});

test('An ARM engine rejects an incompatible AOT module', () => {
  expect(() => core.newEngine({ architecture, ...invalid })).toThrowError(expect.objectContaining(incompatible));
});

if (jit) {
  test('The compiler records one page with the ARM AOT version', () => {
    const pages: AotPage[] = [];
    using engine = core.newEngine({ architecture, jit, aotRecord: page => pages.push(page) });
    execute(engine);
    assert.equal(engine.aotHeader().version, 0x413332000000000bn);
    assert.equal(pages.length, 1);
    assert.equal(engine.jitStats().pagesCompiled, 1);
    engine.aotInstall([]);
  });

  test('Repeated calls count a helper-only page as refused once', () => {
    const helpers = Buffer.alloc(4096);
    words(helpers, 0, [...Array(8).fill(0xe320f000), 0xef000000]);
    using declined = core.newEngine({ architecture, jit });
    declined.map(65536, 4096, { read: true, execute: true });
    declined.write(65536, helpers);
    const again = declined.newCpu();
    function call() {
      const state = again.readAarch32();
      state.r[15] = 65536;
      again.writeAarch32(state);
      assert.deepEqual(again.run({ budget: 20 }), { kind: 'syscall', imm: 0 });
    }
    call();
    call();
    call();
    assert.equal(declined.jitStats().pagesRefused, 1);
  });
} else {
  test('The interpreter refuses ARM page recording', () => {
    expect(() => core.newEngine({ architecture, ...recording })).toThrowError(expect.objectContaining(refusal));
  });
}
