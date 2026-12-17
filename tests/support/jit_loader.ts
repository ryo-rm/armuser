import assert from 'node:assert/strict';

export function checkJitLoader(env: WebAssembly.ModuleImports, table: WebAssembly.Table, first: number, count: number,
  memory: WebAssembly.Memory, scratch: number | bigint): void {
  const index = (k: number): number => (typeof table.length === 'bigint' ? BigInt(k) : k) as number;
  const load = (slot: number, n: number): number => (env.armu_jit_load as CallableFunction)(0, slot, n, scratch, bytes.length, 0);
  const release = (slot: number, n: number): void => (env.armu_jit_release as CallableFunction)(0, slot, n);
  const names = [1, 102, 0, 0];
  for (let i = 0; i < 65; i++) names.push(3, ...new TextEncoder().encode('f' + i.toString(16).padStart(2, '0')), 0, 0);
  const exports = [66, ...names];
  const bytes = new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0, 1, 4, 1, 96, 0, 0, 3, 2, 1, 0,
    7, (exports.length & 127) | 128, exports.length >> 7, ...exports, 10, 4, 1, 2, 0, 11]);
  new Uint8Array(memory.buffer, Number(scratch), bytes.length).set(bytes);
  const end = first + count;
  if (end === Number(table.length)) table.grow(index(1));
  const fn = new WebAssembly.Instance(new WebAssembly.Module(bytes)).exports.f;
  assert.equal(load(end - 1, 1), 0, 'last slot of the new reservation');
  release(end - 1, 1);
  assert.equal(table.get(index(end - 1)), null, 'release at the new upper bound');
  assert.equal(table.get(index(first - 1)), null);
  table.set(index(first - 1), fn);
  table.set(index(first), fn);
  release(first - 1, 2);
  for (const k of [first - 1, first]) {
    assert.equal(table.get(index(k)), fn, 'release straddles the new lower bound');
    table.set(index(k), null);
  }
  assert.equal(load(first, 64), 0);
  assert.equal(typeof table.get(index(first + 63)), 'function');
  release(first, 64);
  assert.notEqual(load(first, 0), 0, 'zero count');
  assert.notEqual(load(first, 65), 0, '65 run-time exports');

  assert.equal(table.get(index(0)), null);
  assert.notEqual(load(0, 1), 0, 'below the reservation');
  assert.notEqual(load(end, 1), 0, 'past the reservation');
  assert.notEqual(load(end - 1, 2), 0, 'partly outside the reservation');
  table.set(index(end - 1), fn);
  table.set(index(end), fn);
  release(end - 1, 2);
  for (const k of [end - 1, end]) {
    assert.equal(table.get(index(k)), fn, 'out-of-range release');
    table.set(index(k), null);
  }

  bytes[Buffer.from(bytes).indexOf('f01') + 2] = 120;
  new Uint8Array(memory.buffer, Number(scratch), bytes.length).set(bytes);
  assert.notEqual(load(first, 2), 0, 'missing f01');
  assert.deepEqual([table.get(index(first)), table.get(index(first + 1))], [null, null]);
}
