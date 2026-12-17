// The shape of the plain module over a shared memory that the package ships (armuser_linux_threads.wasm): the imports of the plain module and its memory,
// shared, and the exports of the plain module with the entries of a worker and what the linker exports for a worker's stack and thread-local block.

import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';

const names = (list: { name: string; kind: string }[]): string[] => list.map((e) => `${e.name}:${e.kind}`).sort();
// An instance over memory, with host functions that answer nothing.
const test = base.extend('instantiate', ({ threadsModule: shared }) => (memory: WebAssembly.Memory): WebAssembly.Instance => {
  const host = Object.fromEntries(WebAssembly.Module.imports(shared).filter((i) => i.kind === 'function').map((i) => [i.name, () => -1]));
  return new WebAssembly.Instance(shared, { armuser_host: host, env: { memory } });
});

describe('the shape of the module', () => {
  test('it imports what the plain module imports and its memory', ({ threadsModule: shared, module: plain }) => {
    const imported = WebAssembly.Module.imports(shared).map((i) => `${i.module}.${i.name}:${i.kind}`).sort();
    expect(imported).toEqual([...WebAssembly.Module.imports(plain).map((i) => `${i.module}.${i.name}:${i.kind}`), 'env.memory:memory'].sort());
  });

  test('it exports what the plain module exports but its memory, the entries of a worker, and the stack pointer and thread-local block of the linker', ({ threadsModule: shared, module: plain }) => {
    expect(names(WebAssembly.Module.exports(shared))).toEqual([...names(WebAssembly.Module.exports(plain)).filter((e) => e !== 'memory:memory'),
      ...['worker_run', 'workers_stop', 'workers_attached'].map((f) => `armu_wasm_linux_${f}:function`), '__wasm_init_tls:function',
      ...['__stack_pointer', '__tls_base', '__tls_size', '__tls_align'].map((g) => `${g}:global`)].sort());
  });
});

describe('its memory', () => {
  test('is shared: an unshared memory is refused', ({ instantiate }) => {
    expect(() => instantiate(new WebAssembly.Memory({ initial: 64, maximum: 64 }))).toThrow(WebAssembly.LinkError);
  });

  // The module declares the largest maximum of wasm32; the loader may create a smaller one.
  test.for([64, 65536])('may have a maximum of %d pages', (maximum, { instantiate }) => {
    expect(instantiate(new WebAssembly.Memory({ initial: 64, maximum, shared: true }))).toBeInstanceOf(WebAssembly.Instance);
  });
});
