import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'vitest';
import { loadCore, type Engine, type Cpu, type CoreEvent } from '@armuser/core';

const guests = ['a_int', 'b_mem', 'c_fib', 'calls_veneers', 'calls_direct', 'calls_local'];
test.for(guests)('%s', { timeout: 120_000 }, async (name, { bench }) => {
  const code = readFileSync(new URL(`../../../build/wasm32/bench/${name}.bin`, import.meta.url));
  const calls = name.startsWith('calls_');
  let checksum: bigint | undefined;
  for (const jit of [false, true]) {
    const module = new URL(import.meta.resolve(jit ? '@armuser/core/armuser_core_jit.wasm' : '@armuser/core/armuser_core.wasm'));
    const core = await loadCore({ module: readFileSync(module) });
    let engine: Engine, cpu: Cpu, event: CoreEvent;
    const result = await bench(jit ? 'jit' : 'interpreter', {
      beforeEach() {
        engine = core.newEngine(jit ? { jit: { threshold: 64 } } : {});
        engine.mapDirect(0x10000n, 0x17f0000n, { read: true, write: true, execute: true });
        engine.write(0x10000n, code);
        if (calls) engine.write(0x500000n, new Uint8Array(0x200000).fill(0xa5));
        cpu = engine.newCpu();
        cpu.state.pc = 0x10000n;
      },
      afterEach() {
        try {
          assert.equal(event.kind, 'fault');
          assert.equal(event.fault, 'brk');
          checksum ??= cpu.state.x(0);
          assert.equal(cpu.state.x(0), checksum);
          if (calls) {
            assert.equal(checksum, 0x200000n);
            assert.ok(engine.read(0x800000n, 0x200000).every(byte => byte === 0xa5));
          }
          if (jit) assert.ok(engine.jitStats().insns > 0);
        } finally {
          engine.free();
        }
      },
    }, () => { event = cpu.run(); }).run({ warmup: false, iterations: 3, time: 0, throws: true });
    console.log(name, result.name, result.latency.p50, 'ms', checksum);
  }
});
