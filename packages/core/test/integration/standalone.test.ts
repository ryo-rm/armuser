import fs from 'node:fs';
import { expect, inject } from 'vitest';
import { test as base } from '../../../../tests/support/fixtures.ts';
import { ADD_X0_X1_3, SVC_123 } from '../module.ts';

type Pointer = number | bigint;
interface Exports {
  memory: WebAssembly.Memory;
  armu_engine_new(cfg: Pointer, out: Pointer): number;
  armu_engine_free(engine: Pointer): void;
  armu_mem_map(engine: Pointer, base: bigint, size: bigint, prot: number, host: Pointer): number;
  armu_mem_read(engine: Pointer, address: bigint, buf: Pointer, size: Pointer): number;
  armu_mem_map_direct(engine: Pointer, base: bigint, size: bigint, host: Pointer, prot: number): number;
  armu_cpu_new(engine: Pointer, out: Pointer): number;
  armu_cpu_free(cpu: Pointer): void;
  armu_cpu_state_ptr(cpu: Pointer): Pointer;
  armu_cpu_run(cpu: Pointer, budget: bigint, flags: number, event: Pointer): number;
  armu_code_cache_bytes(engine: Pointer): bigint;
}

const test = base
  .extend('standalone', { scope: 'worker' }, () => inject('standalone'))
  .override('modulePath', { scope: 'worker' }, ({ standalone }) => standalone.module)
  .extend('instance', ({ module, standalone }) => {
    const pointer = standalone.wide ? BigInt : Number;
    const unsigned = (v: Pointer) => typeof v === 'number' ? v >>> 0 : Number(v);
    let top = 0, refuse = false;
    function calloc(n: Pointer, size: Pointer): Pointer {
      if (refuse) return pointer(0);
      const bytes = Math.ceil(unsigned(n) * unsigned(size) / 16) * 16;
      const memory = core.memory;
      if (top === 0) top = memory.buffer.byteLength;
      const need = top + bytes - memory.buffer.byteLength;
      if (need > 0) memory.grow(pointer(Math.ceil(need / 65536)) as number);
      const address = top;
      top += bytes;
      // The bump allocator never reuses bytes, so memory.grow supplies zeroed storage.
      return pointer(address);
    }
    const core = new WebAssembly.Instance(module, { env: { calloc, free() {} } }).exports as unknown as Exports;
    return { core, calloc, pointer, refuse(value: boolean) { refuse = value; } };
  })
  .extend('machine', ({ instance, standalone, resources }) => (chunk: number) => {
    const { core, calloc, pointer } = instance;
    const cfg = calloc(1, 24), out = calloc(1, 8), event = calloc(1, 64);
    const host = (Number(calloc(1, 65536 + 4096)) + 4095) & ~4095;
    const view = () => new DataView(core.memory.buffer);
    const handle = () => standalone.wide ? view().getBigUint64(Number(out), true) : view().getUint32(Number(out), true);
    view().setUint32(Number(cfg), standalone.wide ? 24 : 20, true);
    view().setUint32(Number(cfg) + 4, chunk, true);
    expect(core.armu_engine_new(cfg, out)).toBe(0);
    const engine = handle();
    resources.defer(() => core.armu_engine_free(engine));
    expect(core.armu_mem_map_direct(engine, 0x400000n, 65536n, pointer(host), 7)).toBe(0);
    expect(core.armu_cpu_new(engine, out)).toBe(0);
    const cpu = handle();
    resources.defer(() => core.armu_cpu_free(cpu));
    const state = Number(core.armu_cpu_state_ptr(cpu));
    const pc = () => view().getBigUint64(state + 256, true);
    const run = (address: bigint) => {
      view().setBigUint64(state + 256, address, true);
      return core.armu_cpu_run(cpu, 0n, 0, event);
    };
    const result = () => [view().getUint32(Number(event), true), view().getUint32(Number(event) + 4, true), pc()];
    return { engine, host, state, view, pc, run, result, cacheBytes: () => core.armu_code_cache_bytes(engine) };
  });

test('the linked module has function names and contains no panic machinery', ({ standalone }) => {
  const linked = new WebAssembly.Module(fs.readFileSync(standalone.linked));
  const names = WebAssembly.Module.customSections(linked, 'name').map(b => Buffer.from(b).toString('latin1')).join('');
  expect(names.includes('armu_cpu_run'), 'the linked module has function names').toBe(true);
  expect(names.includes('panic'), 'a panic path was linked into the core').toBe(false);
});

test('the optimized module imports only the allocator', ({ module }) => {
  const imports = WebAssembly.Module.imports(module).map(i => `${i.module}.${i.name}`);
  expect(imports.filter(name => !['env.calloc', 'env.free'].includes(name))).toEqual([]);
});

test('the host allocator can back a 2 GiB page mapping', ({ instance, machine }) => {
  const { core, pointer } = instance;
  const { engine, host, view } = machine(0);
  expect(core.armu_mem_map(engine, 0x80000000n, 0x80000000n, 3, pointer(0))).toBe(0);
  view().setUint8(host, 42);
  expect(core.armu_mem_read(engine, 0xffffffffn, pointer(host), pointer(1))).toBe(0);
  expect(view().getUint8(host)).toBe(0);
});

test('the C exports execute add and svc', ({ machine }) => {
  const { host, state, view, run, result } = machine(0);
  view().setUint32(host, ADD_X0_X1_3, true);
  view().setUint32(host + 4, SVC_123, true);
  view().setBigUint64(state + 8, 10n, true);
  expect(run(0x400000n)).toBe(0);
  expect(result()).toEqual([2, 0x123, 0x400008n]);
  expect(view().getBigUint64(state, true)).toBe(13n);
});

test.for([0, 32, 512, 1024])('a failed allocation during decode can be retried (chunk %i)', (chunk, { instance, machine }) => {
  const { host, view, run, pc, result, cacheBytes } = machine(chunk);
  const syscall = (address: bigint) => {
    expect(run(address)).toBe(0);
    expect(result()).toEqual([2, 0x123, address + 4n]);
  };
  view().setUint32(host + 0x1000, SVC_123, true);
  view().setUint32(host + 0x1ffc, SVC_123, true);
  if (chunk !== 0 && chunk !== 1024) {
    syscall(0x401000n);
    for (let k = 0; k < 1024 / chunk - 1; k++) {
      const offset = 4 * chunk * k;
      view().setUint32(host + 0x2000 + offset, SVC_123, true);
      syscall(0x402000n + BigInt(offset));
    }
  }
  const before = cacheBytes();
  instance.refuse(true);
  expect(run(0x401ffcn), 'ARMU_ERR_NOMEM').toBe(-4099);
  expect(pc()).toBe(0x401ffcn);
  expect(cacheBytes()).toBe(before);
  instance.refuse(false);
  syscall(0x401ffcn);
  expect(cacheBytes()).toBeGreaterThan(before);
});
