// @module-tag standard-jit
import { createHash } from 'node:crypto';
import { expect } from 'vitest';
import { loadCore } from '@armuser/core';
import { coreTest as test } from '../fixtures.ts';

const iterations = 1000;

for (const name of ['tile', 'locks', 'lse']) {
  test(`${name} produces the expected result interpreted and compiled`, async ({ module, oracleModule, buildBytes }) => {
    const code = buildBytes(name);
    for (const compiled of [false, true]) {
      const core = await loadCore({ module: compiled ? module : oracleModule });
      using engine = core.newEngine(compiled ? { jit: { threshold: 0 } } : {});
      engine.map(0x10000, 4096, { read: true, execute: true });
      engine.write(0x10000, code);
      engine.map(0x20000, 8192, { read: true, write: true });
      using cpu = engine.newCpu();
      const state = cpu.state;
      state.pc = 0x10000n;
      state.sp = 0x22000n;
      state.fpsr = 16;
      state.setX(0, 0x20000);
      state.setX(1, 0x21000);
      state.setX(2, iterations);
      if (name === 'tile') {
        engine.write(0x20000, new Uint8Array(Float32Array.from({ length: 1024 }, (_, i) => 1.13 + (i % 19) * 0.043).buffer));
      } else {
        engine.write(0x21000, new Uint8Array(new Uint32Array([0, 0, 1, 0]).buffer));
      }
      expect(cpu.run()).toMatchObject({ fault: 'brk' });
      if (compiled) expect(engine.jitStats().insns).toBeGreaterThan(0);
      if (name === 'tile') {
        expect(state.x(2)).toBe(0n);
        if (compiled) expect(engine.jitStats().insns).toBe(968 * iterations);
        expect(createHash('sha256').update(engine.read(0x21000, 256)).digest('hex'))
          .toBe('846a8724ca53cfeab09b86491b02a0baa11f8d5c8784e5ea2c8af5f0bfd1d911');
      } else {
        const result = new DataView(engine.read(0x21000, 16).buffer);
        expect(result.getBigUint64(0, true)).toBe(BigInt(iterations));
        expect(result.getUint32(8, true)).toBe(1);
        expect(result.getUint32(12, true)).toBe(1);
      }
    }
  });
}
