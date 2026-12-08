// Loads and stores of compiled code at the edges of each kind of memory (crates/core/src/jit/mem.rs, the shared functions READ and WRITE) against the
// interpreter: the last bytes of a direct region and the page after it, a page of the page map next to another page, to a write-only page, to a read-only page and to
// no page, a read-only direct region, and a frame region whose last page has no frame. Each access form runs at each address of the edge, from its own entry of one code
// page: a branch to the next word, the form twice (the second finds what the first remembered), then a brk. Every way ends each run with the event, the cpu state and the bytes
// around the edge of the interpreter, so a fault comes at the same instruction, with the same address and registers, and nothing of an access that
// faults is stored. That a run takes the hit path of READ and WRITE is not observed: a miss gives the same results, and no counter of jitStats
// tells the two apart (`insns` counts the instructions a miss completes too); the mutants that fail these tests are the ones that hit wrongly.
import { beforeAll, expect, test } from 'vitest';
import type { Core, CoreEvent, Engine } from '@armuser/core';
import { WAYS, Ways, words } from './driver.ts';

const CODE = 0x10000, DIRECT = 0x100000, MAPPED = 0x200000, FRAMES = 0x300000, PAGE = 0x1000;
const RW = { read: true, write: true };
// Each form with x0 the address, loading into x1, x3, v1 to v4 and storing x2, x4, v2 to v5.
const FORMS: Record<string, number> = {
  ldrb: 0x39400001, strb: 0x39000002, ldrh: 0x79400001, strh: 0x79000002, ldrw: 0xb9400001, strw: 0xb9000002, ldrx: 0xf9400001, strx: 0xf9000002,
  ldpw: 0x29400c01, stpw: 0x29001002, ldpx: 0xa9400c01, stpx: 0xa9001002, ldrd: 0xfd400001, strd: 0xfd000002, ldrq: 0x3dc00001, strq: 0x3d800002,
  ldpq: 0xad400c01, stpq: 0xad001002, ld2: 0x4c408001, st2: 0x4c008002, ld4: 0x4c400001, st4: 0x4c000002,
};
const NAMES = Object.keys(FORMS);
// b .+4 ends the block of the run's first instruction, so that the run loop enters the compiled code at the form.
const program = Buffer.from(new Uint32Array(NAMES.flatMap((n, k) => [0x14000001, FORMS[n], FORMS[n], (0xd4200000 | (k << 5)) >>> 0])).buffer);

// A kind of memory: what it maps besides the code page, and the edges whose neighbourhood the runs access and compare.
type Config = { name: string; setup: (core: Core, e: Engine) => void; edges: number[] };
// The page map that every configuration has: two read-write pages, a write-only page, a read-only page, then no page.
function pageMap(e: Engine): void {
  e.map(MAPPED, 2 * PAGE, RW);
  e.map(MAPPED + 2 * PAGE, PAGE, { write: true });
  e.map(MAPPED + 3 * PAGE, PAGE, { read: true });
}
const MAP_EDGES = [MAPPED + PAGE, MAPPED + 2 * PAGE, MAPPED + 3 * PAGE, MAPPED + 4 * PAGE];

// What the tests reach below the package's API (engines.test.ts): the exports, the allocator and the address of an engine.
type Raw = { x: Record<string, (...a: unknown[]) => unknown>; memory: WebAssembly.Memory; wide: boolean; malloc(n: number): number; big(n: number): number | bigint };
const raw = (core: Core): Raw => core as unknown as Raw;
// A frame region of 4 pages whose last has no frame (armu_mem_map_frames, prot R | W).
function frames(core: Core, e: Engine): void {
  const r = raw(core), width = r.wide ? 8 : 4, table = r.malloc(4 * width);
  for (let k = 0; k < 3; k++) {
    const frame = r.malloc(2 * PAGE), at = Math.ceil(frame / PAGE) * PAGE, dv = new DataView(r.memory.buffer);
    if (r.wide) dv.setBigUint64(table + k * width, BigInt(at), true);
    else dv.setUint32(table + k * width, at, true);
  }
  const rc = r.x.armu_mem_map_frames((e as unknown as { ptr: unknown }).ptr, BigInt(FRAMES), BigInt(4 * PAGE), r.big(table), 3);
  if (rc !== 0) throw new Error(`armu_mem_map_frames: ${String(rc)}`);
}
const CONFIGS: Config[] = [
  { name: 'direct region', setup: (_, e) => e.mapDirect(DIRECT, 3 * PAGE, RW), edges: [DIRECT + PAGE, DIRECT + 3 * PAGE] },
  { name: 'write-only direct region', setup: (_, e) => e.mapDirect(DIRECT, 3 * PAGE, { write: true }), edges: [DIRECT + PAGE, DIRECT + 3 * PAGE] },
  { name: 'read-only direct region', setup: (_, e) => e.mapDirect(DIRECT, 3 * PAGE, { read: true }), edges: [DIRECT + PAGE, DIRECT + 3 * PAGE] },
  { name: 'page map', setup: () => {}, edges: [] },
  { name: 'frame region', setup: frames, edges: [FRAMES + PAGE, FRAMES + 3 * PAGE] },
];
// The addresses of the runs around an edge: inside, across it and past it.
const OFFSETS = [-64, -32, -17, -16, -9, -8, -5, -4, -3, -2, -1, 0, 1];

// The bytes around an edge that the host can read: those of the pages on either side that have memory.
function around(e: Engine, edge: number): string {
  const part = (at: number): string => {
    try {
      return Buffer.from(e.read(BigInt(at), 64)).toString('hex');
    } catch {
      return '-';
    }
  };
  return `${part(edge - 64)}|${part(edge)}`;
}
const text = (ev: CoreEvent): string => JSON.stringify(ev, (_, v) => (typeof v === 'bigint' ? v.toString(16) : v));

// Every run of the configuration: its form, address, event, cpu state and the bytes around its edge.
function runAll(core: Core, c: Config): string[] {
  const e = core.newEngine();
  try {
    e.map(CODE, PAGE, { read: true, execute: true });
    e.write(CODE, program);
    pageMap(e);
    c.setup(core, e);
    const edges = [...c.edges, ...MAP_EDGES];
    const r = words(edges.length * 4 * PAGE, edges.length);
    edges.forEach((edge, k) => {
      for (const at of [edge - PAGE, edge]) {
        try {
          e.write(BigInt(at), new Uint8Array(r.buffer, k * 4 * PAGE, PAGE));
        } catch {
          // no memory there
        }
      }
    });
    const out: string[] = [];
    const cpu = e.newCpu();
    let run = 0;
    for (const edge of edges) for (const off of OFFSETS) NAMES.forEach((name, k) => {
      run++;
      for (let n = 0; n < 31; n++) cpu.state.setX(n, BigInt(0x1000 * run + n));
      for (let n = 0; n < 6; n++) cpu.state.setV(n, new Uint8Array(new Uint32Array([run, n, ~run, ~n]).buffer));
      cpu.state.setX(0, BigInt(edge + off));
      cpu.state.pc = BigInt(CODE + 16 * k);
      const ev = cpu.run();
      out.push(`${name} ${(edge + off).toString(16)} ${text(ev)} ${Buffer.from(cpu.state.save()).toString('hex')} ${around(e, edge)}`);
    });
    cpu.free();
    return out;
  } finally {
    e.free();
  }
}

let ways: Ways;
beforeAll(async () => { ways = await Ways.create(); });

test.each(CONFIGS.map((c) => c.name))('%s', async (name) => {
  const c = CONFIGS.find((x) => x.name === name) as Config;
  const r = await ways.run((core) => runAll(core, c));
  expect(r.jit0.stats.compiled, 'the compiler compiled the code page').toBeGreaterThan(0);
  expect(r.aot.stats.aotMatched, 'the installed compiled page ran').toBeGreaterThan(0);
  const want = r.interp.result;
  expect(want.some((l) => l.includes('"fault"') && !l.includes('"brk"')), 'some runs fault').toBe(true);
  for (const way of WAYS) {
    const at = r[way].result.findIndex((l, i) => l !== want[i]);
    expect(at === -1 ? '' : `${r[way].result[at]}\n  interpreted: ${want[at]}`, `${way}: the first run that differs`).toBe('');
  }
});
