// Inspect the generated inputs before sending a corpus to the recorder.
import { test } from 'vitest';
import assert from 'node:assert/strict';
import { vfp } from '../../../tests/difftest/a32/gen-vfp.ts';
import type { Emit } from '../../../tests/difftest/a32/gen.ts';

const data = 0x31000f80;
const templates: Parameters<Emit>[] = [];
vfp((...args) => { templates.push(args); }, data);
for (const thumb of [false, true]) {
  const prefix = thumb ? 't-v-' : 'v-';
  test(prefix + 'X-format transfers fit the low D bank', () => {
    const visited = new Set<number>();
    for (const [name, word] of templates) {
      if (![prefix + 'multiple-x',prefix + 'x-padding-ia',prefix + 'x-padding-db'].includes(name)) continue;
      const start = (word >>> 12 & 15) + (word >>> 18 & 16), count = (word & 255) >>> 1;
      assert.ok(count > 0 && start + count <= 16);
      for (let j = 0; j < count; ++j) visited.add(start + j);
    }
    assert.ok(visited.has(0) && visited.has(15));
  });
  test(prefix + 'list fault positions and retries', () => {
    const cases = new Set<string>();
    for (const [name, word, setup, , , , count, follow] of templates) {
      if (!name.startsWith(prefix + 'list-fault')) continue;
      for (let i = 0; i < count!; ++i) {
        const regs = Array(16).fill(0);
        setup!(regs, [], i, 0);
        const db = (word >>> 24 & 1) !== 0;
        const first = regs[1] - (db ? 128 : 0);
        cases.add([data + 128 - first, db, word >>> 21 & 1, word >>> 20 & 1, word >>> 8 & 1, follow].join('/'));
      }
    }
    for (const n of [4, 8, 12, 32, 64, 124]) for (const [db, wb] of [[false,0],[false,1],[true,1]]) {
      for (const load of [0,1]) for (const size of [0,1]) for (const retry of [1,5]) {
        assert.ok(cases.has([n, db, wb, load, size, retry].join('/')));
      }
    }
  });
  test(prefix + 'guest FPSCR readback', () => {
    const writes = new Set<number>();
    for (const [name, , setup, , , , count, , next] of templates) {
      if (name !== prefix + 'status-pair') continue;
      assert.equal(next![0], 0xeef12a10);
      for (let i = 0; i < count!; ++i) {
        const regs = Array(16).fill(0);
        setup!(regs, [], i, 0);
        writes.add(regs[1] >>> 0);
      }
    }
    for (let bit = 0; bit < 32; ++bit) {
      assert.ok(writes.has(2 ** bit) && writes.has(~(1 << bit) >>> 0));
    }
  });
  test(prefix + 'predicated VADD and VMLA have distinct observable results', () => {
    for (const [op, code] of [['add',0x0e732aa4], ['mla',0x0e432aa4]] as const) {
      const row = templates.find(([name]) => name === prefix + op + (thumb ? '-it' : '-eq'))!;
      assert.equal(row[1] & 0x0fffffff, code);
      const d = Array<bigint>(32).fill(0n);
      row[5]!(d, 0);
      assert.deepEqual([2,3,4].map(i => d[i] >> 32n), [0x40800000n, 0x3f800000n, 0x40000000n]);
    }
  });
}

test('both literal directions reach a page boundary at each precision', () => {
  for (const thumb of [false,true]) {
    const seen = new Set<string>();
    for (const [name, w, setup] of templates) {
      if (name !== (thumb ? 't-v-' : 'v-') + 'literal-edge') continue;
      for (let i = 0; i < 12; ++i) {
        const r = Array(16).fill(0);
        setup!(r, [], i, 0);
        const pc = r[15] + (thumb ? 2 * (i & 1) : 0);
        const bias = thumb ? 4 : 8, sign = w & 1 << 23 ? 1 : -1;
        const target = ((pc + bias) & ~3) + sign * (w & 255) * 4;
        if (!(target & 4095)) seen.add([w & 255,sign,w >> 8 & 1,pc & 2].join('/'));
      }
    }
    for (const imm of [0,255]) for (const sign of [-1,1]) for (const size of [0,1]) {
      for (const align of thumb ? [0,2] : [0]) assert.ok(seen.has([imm,sign,size,align].join('/')));
    }
  }
});
