// Compiled code (crates/core/src/jit/, include/armuser/jit.h) in the plain Linux module after a restore: compiled loads and stores to frames brought in
// clean, the first store to a clean frame from compiled code, and eviction under a resident limit, which frees compiled pages that the
// guest then runs again (tests/e2e/guest/jit_frames.c and jit_clean.c). Each guest runs from the start, restored from a compact snapshot,
// and restored under a resident limit, on five ways: the module with the compiler off, at thresholds 0 and 64 (the option jit), at 0
// recording (aotRecord), and the module with the installer alone running the recorded pages (aot). Every way prints what the run without
// compiled code prints.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, expect, test } from 'vitest';
import { packAot, type AotPage } from '@armuser/core';
import { drive, fingerprint, restore, start, type CompiledCodeOptions, type Session } from '@armuser/linux';
import { COMPACT_FORMAT, compactPageSource } from '@armuser/linux/snapshot';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { jitBuilt, jitKind } from '../../../../tests/support/jit.ts';

const SOAK = Number(process.env.ARMUSER_JIT_SOAK ?? '1');
const MEMORY = 256 << 20, LIMIT = 2 << 20, STEP_CAP = 1_000_000;
const modules = { jit: new Uint8Array(fs.readFileSync(jitBuilt(jitKind('armuser_linux_jit.wasm')))), aot: new Uint8Array(fs.readFileSync(jitBuilt(jitKind('armuser_linux_aot.wasm')))) };
const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-jit-'));
afterAll(() => fs.rmSync(scratch, { recursive: true, force: true }));

type Run = { outcome: unknown; out: string; compiled: number; compiledAfter: number; freed: number; aotMatched: number; evicted: number; links: number };

function host(elf: Uint8Array, stdin: Uint8Array | ReadableStream<Uint8Array>, out: string[]): ReturnType<typeof memoryHost> {
  const m = new MemoryFs();
  m.add('/app', 'dir', { mode: 0o755 });
  m.add('/app/g', 'file', { mode: 0o755, bytes: elf });
  return memoryHost({ fs: m, stdin, stdout: (b) => out.push(new TextDecoder().decode(b)), stderr: (b) => process.stderr.write(b) });
}

// The guest booted until it waits for the number of rounds, as a compact snapshot of one-page groups.
async function snapshot(elf: Uint8Array, bytes: Uint8Array<ArrayBuffer>, code: CompiledCodeOptions = {}): Promise<{ head: Uint8Array; groups: Uint8Array }> {
  const s = await start({ module: await WebAssembly.compile(bytes), fingerprint: await fingerprint(bytes), elf, argv: ['/app/g'],
    host: host(elf, new ReadableStream({ start() {} }), []), memoryBytes: MEMORY, compactReserveBytes: 64 << 20, ...code });
  let r;
  do r = s.step(1 << 24); while (r.kind === 'yield');
  if (r.kind !== 'wait') throw new Error(`the guest did not wait: ${JSON.stringify(r)}`);
  const snap = s.compactSnapshot({ groupPages: 1 });
  s.free();
  return snap;
}

type Mode = 'full' | 'restored' | 'limited';
async function run(elf: Uint8Array, bytes: Uint8Array<ArrayBuffer>, snap: { head: Uint8Array; groups: Uint8Array }, mode: Mode, rounds: number, code: CompiledCodeOptions = {}): Promise<Run> {
  const out: string[] = [];
  const h = host(elf, new TextEncoder().encode(`${rounds}\n`), out);
  let s: Session;
  if (mode === 'full') s = await start({ module: await WebAssembly.compile(bytes), fingerprint: await fingerprint(bytes), elf, argv: ['/app/g'], host: h, memoryBytes: MEMORY, ...code });
  else {
    s = await restore({ module: bytes, fingerprint: await fingerprint(bytes), host: h, snapshot: { format: COMPACT_FORMAT, head: snap.head }, pageSource: compactPageSource(snap),
      residentLimitBytes: mode === 'limited' ? LIMIT : undefined, ...code });
    // No step runs more than STEP_CAP instructions: the layer evicts between steps.
    if (mode === 'limited') { const step = s.step.bind(s); s.step = (b) => step(Math.min(b ?? STEP_CAP, STEP_CAP)); }
  }
  const before = s.jitStats().pagesCompiled;   // a restored engine keeps the counters of the run that wrote the snapshot
  const outcome = await drive(s);
  const v = s.jitStats();
  const evicted = mode === 'full' ? 0 : Number(s.pageSourceTotals()?.pagesEvicted ?? 0);
  s.free();
  return { outcome, out: out.join(''), compiled: v.pagesCompiled, compiledAfter: v.pagesCompiled - before, freed: v.pagesReleased, aotMatched: v.aotMatches, evicted, links: v.links };
}

// A run at threshold 0 that records its pages (aotRecord), and the bundle of them.
async function recorded(elf: Uint8Array, snap: { head: Uint8Array; groups: Uint8Array }, mode: Mode, rounds: number): Promise<{ run: Run; bundle: WebAssembly.Module[] }> {
  const pages: AotPage[] = [];
  const r = await run(elf, modules.jit, snap, mode, rounds, { jit: { threshold: 0 }, aotRecord: (page) => void pages.push(page) });
  expect(pages.length, 'pages were recorded').toBeGreaterThan(0);
  return { run: r, bundle: packAot(pages, { maxPages: 4 }).map((m) => new WebAssembly.Module(m as Uint8Array<ArrayBuffer>)) };
}

const GUESTS = { jit_frames: 60 * SOAK, jit_clean: 32 * SOAK };
const snaps = new Map<string, { head: Uint8Array; groups: Uint8Array }>();
const cases = Object.keys(GUESTS).flatMap((g) => (['full', 'restored', 'limited'] as const).map((mode) => [g, mode] as const));

test.each(cases)('%s, %s', async (guest, mode) => {
  const elf = new Uint8Array(fs.readFileSync(jitBuilt(guest)));
  const rounds = GUESTS[guest as keyof typeof GUESTS];
  for (const k of ['jit', 'aot'] as const) if (!snaps.has(guest + k)) snaps.set(guest + k, await snapshot(elf, modules[k]));
  const sj = snaps.get(guest + 'jit')!, sa = snaps.get(guest + 'aot')!;
  const r = {
    interp: await run(elf, modules.jit, sj, mode, rounds),
    jit0: await run(elf, modules.jit, sj, mode, rounds, { jit: { threshold: 0 } }),
    jit64: await run(elf, modules.jit, sj, mode, rounds, { jit: { threshold: 64 } }),
  };
  const own = await recorded(elf, sj, mode, rounds);
  // The compiled pages of a run from the start are made for an engine without a frame region, those of a restored run for one with it
  // (jit/key.rs, key): a bundle of the other kind of run installs nothing.
  const other = await recorded(elf, sj, mode === 'full' ? 'restored' : 'full', rounds);
  const aot = await run(elf, modules.aot, sa, mode, rounds, { aot: own.bundle });
  const crossed = await run(elf, modules.aot, sa, mode, rounds, { aot: other.bundle });
  expect(r.interp.out).toMatch(/done\n$/);
  expect(r.interp.compiled, 'the oracle way interpreted').toBe(0);
  expect(r.jit0.compiled, 'the compiler compiled pages').toBeGreaterThan(0);
  expect(r.jit64.compiled, 'at threshold 64 too').toBeGreaterThan(0);
  expect(aot.aotMatched, 'installed compiled pages ran').toBeGreaterThan(0);
  expect(crossed.aotMatched, 'the bundle of the other kind of run matched no page').toBe(0);
  if (mode === 'limited') {
    expect(r.jit0.evicted, 'the resident limit evicted pages').toBeGreaterThan(0);
    expect(r.jit0.freed, 'compiled code was freed with its pages').toBeGreaterThan(0);
  }
  for (const [way, got] of Object.entries({ ...r, record: own.run, aot, crossed })) expect({ outcome: got.outcome, out: got.out }, way).toEqual({ outcome: r.interp.outcome, out: r.interp.out });
});


// The options of the restore are the settings the restored engines get, those that are off included: a snapshot of a guest that ran
// compiling restored without the option compiles nothing.
test('a restore takes the settings off as well as on', async () => {
  const elf = new Uint8Array(fs.readFileSync(jitBuilt('jit_frames')));
  const snap = await snapshot(elf, modules.jit, { jit: { threshold: 0 } });
  const off = await run(elf, modules.jit, snap, 'restored', 8);
  expect(off.compiledAfter, 'the restored engines compile nothing').toBe(0);
  const on = await run(elf, modules.jit, snap, 'restored', 8, { jit: { threshold: 0 } });
  expect(on.compiledAfter, 'and compile again where the settings ask').toBeGreaterThan(0);
  expect(off.out).toBe(on.out);
});

// Links between compiled pages in the frame region of a restored engine, whose base is 0x10000 (tests/e2e/guest/jit_link.c): compiled code continues in
// the compiled code of the target's own page, and prints what the interpreter prints.
test('links between pages of a frame region', async () => {
  const elf = new Uint8Array(fs.readFileSync(jitBuilt('jit_link')));
  const sj = await snapshot(elf, modules.jit), sa = await snapshot(elf, modules.aot);
  const interp = await run(elf, modules.jit, sj, 'restored', 64);
  const jit0 = await run(elf, modules.jit, sj, 'restored', 64, { jit: { threshold: 0 } });
  const own = await recorded(elf, sj, 'restored', 64);
  const aot = await run(elf, modules.aot, sa, 'restored', 64, { aot: own.bundle });
  expect(interp.out).toMatch(/done\n$/);
  expect(jit0.links, 'compiled code linked to other pages').toBeGreaterThan(0);
  expect(aot.aotMatched, 'installed compiled pages ran').toBeGreaterThan(0);
  for (const [way, got] of Object.entries({ jit0, record: own.run, aot })) expect({ outcome: got.outcome, out: got.out }, way).toEqual({ outcome: interp.outcome, out: interp.out });
});
