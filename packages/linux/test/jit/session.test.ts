// The settings of compiled code belong to the session (linux.h, "Compiled code"; the options jit, aot, aotRecord and compile of start and restore):
// they reach every process the run makes, two runs of one instance keep their own settings and counters, a restore takes the settings it is
// given and no others, installed code runs where nothing can be compiled, a module that leaves a slot empty or writes past its own is refused, and the command line
// records a run and runs from what it recorded. Every run prints what the run without compiled code prints (tests/e2e/guest/jit_spawn.c).
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, describe, expect, test } from 'vitest';
import { packAot, readAot, type AotPage } from '@armuser/core';
import { drive, fingerprint, restore, start, type CompiledCodeOptions, type JitStats, type Outcome, type Session, type Snapshot } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { aotSection, indexOf, withIndex, withoutIndex } from '../../../../tests/support/aot.ts';
import { jitBuilt, jitKind } from '../../../../tests/support/jit.ts';

const MEMORY = 64 << 20;
const files = { jit: jitBuilt(jitKind('armuser_linux_jit.wasm')), aot: jitBuilt(jitKind('armuser_linux_aot.wasm')), guest: jitBuilt('jit_spawn') };
const modules = { jit: new Uint8Array(fs.readFileSync(files.jit)), aot: new Uint8Array(fs.readFileSync(files.aot)) };
const elf = new Uint8Array(fs.readFileSync(files.guest));
const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-jit-session-'));
afterAll(() => fs.rmSync(scratch, { recursive: true, force: true }));
// At this threshold the parent of a child, which forks, waits and prints, compiles nothing: what is compiled is the child's loop.
const CHILD_ONLY = { threshold: 500 };
// The smallest module: instantiated as an installed module it fills no slot.
const EMPTY_MODULE = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]);

function hostOf(out: string[], stdin: Uint8Array | ReadableStream<Uint8Array> = new Uint8Array()): ReturnType<typeof memoryHost> {
  const m = new MemoryFs();
  m.add('/app', 'dir', { mode: 0o755 });
  m.add('/app/g', 'file', { mode: 0o755, bytes: elf });
  return memoryHost({ fs: m, stdin, stdout: (b) => out.push(new TextDecoder().decode(b)), stderr: (b) => process.stderr.write(b) });
}

type Ran = { outcome: Outcome; out: string; stats: JitStats };
async function begin(mode: string, code: CompiledCodeOptions, bytes = modules.jit, out: string[] = []): Promise<Session> {
  return start({ module: bytes, fingerprint: await fingerprint(bytes), elf, argv: ['/app/g', mode], host: hostOf(out), memoryBytes: MEMORY, ...code });
}
async function ran(mode: string, code: CompiledCodeOptions = {}, bytes = modules.jit): Promise<Ran> {
  const out: string[] = [];
  const s = await begin(mode, code, bytes, out);
  const outcome = await drive(s);
  const stats = s.jitStats();
  s.free();
  return { outcome, out: out.join(''), stats };
}
const same = (a: Ran, b: Ran): void => expect({ outcome: a.outcome, out: a.out }).toEqual({ outcome: b.outcome, out: b.out });
// Pages recorded (aotRecord), packed and compiled, two pages to a module. Two processes compile a page of the same words under one key: packAot keeps one.
const bundleOf = (pages: AotPage[]): WebAssembly.Module[] => packAot(pages, { maxPages: 2 }).map((m) => new WebAssembly.Module(m as Uint8Array<ArrayBuffer>));
// The pages a run at threshold 0 compiles.
async function recordedPages(mode: string): Promise<AotPage[]> {
  const pages: AotPage[] = [];
  await ran(mode, { jit: { threshold: 0 }, aotRecord: (page) => void pages.push(page) });
  expect(pages.length, 'pages were recorded').toBeGreaterThan(0);
  return pages;
}
const recordedBundle = async (mode: string): Promise<WebAssembly.Module[]> => bundleOf(await recordedPages(mode));

describe('the processes of a run', () => {
  test.each(['fork', 'exec'])('a process made by %s gets the settings of the run', async (mode) => {
    const interp = await ran(mode), jit = await ran(mode, { jit: CHILD_ONLY });
    expect(interp.out).toMatch(/child 0\ndone\n$/);
    expect(interp.stats.pagesCompiled).toBe(0);
    expect(jit.stats.pagesCompiled, 'the child, which has gone, compiled its loop').toBeGreaterThan(0);
    same(jit, interp);
  });

  test('the parent alone compiles nothing at that threshold', async () => {
    const s = await begin('fork', { jit: CHILD_ONLY });
    let r;
    // Up to the fork: the run has one process, which has not compiled.
    do r = s.step(1000); while (r.kind === 'yield' && s.memoryReport().processes.length === 1);
    expect(s.jitStats().pagesCompiled).toBe(0);
    s.free();
  });

  test('the pages of a process that has gone are not live', async () => {
    const s = await begin('fork', { jit: CHILD_ONLY });
    let r, seen = 1;
    // Until the child has gone and the parent, which compiled nothing, is the only process again.
    do { r = s.step(1000); seen = Math.max(seen, s.memoryReport().processes.length); } while (r.kind === 'yield' && !(seen > 1 && s.memoryReport().processes.length === 1));
    const stats = s.jitStats();
    expect(stats.pagesCompiled, 'the child compiled').toBeGreaterThan(0);
    expect({ livePages: stats.livePages, codeBytes: stats.codeBytes }).toEqual({ livePages: 0, codeBytes: 0 });
    s.free();
  });
});

// A second run of the instance of a session, made with the entries the session uses, as a session of its own.
type Inside = Session & { m: { _malloc(n: number): number; HEAPU8: Uint8Array; _armu_wasm_linux_new(...a: unknown[]): number | bigint; _armu_wasm_linux_exec(...a: unknown[]): number;
  compiled: { apply(p: number | bigint, code: CompiledCodeOptions): void } }; host: unknown };
function secondRun(a: Session, mode: string): { b: Session; p: number | bigint } {
  const { m, host } = a as Inside;
  const p = m._armu_wasm_linux_new(MEMORY >> 20, 0, 0, 0, 0n);
  const big = typeof p === 'bigint' ? BigInt : Number;
  const strings = new TextEncoder().encode(`/app/g\0${mode}\0`);
  const at = m._malloc(elf.length), sat = m._malloc(strings.length);
  m.HEAPU8.set(elf, at);
  m.HEAPU8.set(strings, sat);
  expect(m._armu_wasm_linux_exec(p, big(at), big(elf.length), big(sat), 2, 0)).toBe(0);
  return { b: new (a.constructor as new (...args: unknown[]) => Session)(m, p, null, undefined, host), p };
}

test('two runs of one instance keep their own settings and counters', async () => {
  const out: string[] = [];
  const a = await begin('loop', { jit: { threshold: 0 } }, modules.jit, out);
  await drive(a);
  const alone = a.jitStats();
  expect(alone.pagesCompiled).toBeGreaterThan(0);
  const first = out.splice(0).join('');
  const { b } = secondRun(a, 'loop');
  await drive(b);
  expect(out.splice(0).join(''), 'the second run prints what the first did').toBe(first);
  expect(b.jitStats().pagesCompiled, 'the second run has the settings of its own, none').toBe(0);
  expect(a.jitStats()).toEqual(alone);
  // A third run compiles, in a child that goes: its counters are its own, and the first run's stay.
  const { b: c, p } = secondRun(a, 'fork');
  (a as Inside).m.compiled.apply(p, { jit: CHILD_ONLY });
  await drive(c);
  expect(c.jitStats().pagesCompiled).toBeGreaterThan(0);
  expect(a.jitStats()).toEqual(alone);
  expect(b.jitStats().pagesCompiled).toBe(0);
  for (const s of [c, b, a]) s.free();
});

describe('a restore', () => {
  // The guest waits for a line before its loop: the snapshot of a run that compiles, taken there.
  async function waiting(code: CompiledCodeOptions, bytes = modules.jit): Promise<Snapshot> {
    const s = await start({ module: bytes, fingerprint: await fingerprint(bytes), elf, argv: ['/app/g', 'wait'], host: hostOf([], new ReadableStream({ start() {} })), memoryBytes: MEMORY, ...code });
    let r;
    do r = s.step(1 << 24); while (r.kind === 'yield');
    expect(r.kind).toBe('wait');
    const snap = s.snapshot();
    s.free();
    return snap;
  }
  async function resumed(snap: Snapshot, code: CompiledCodeOptions, bytes = modules.jit): Promise<Ran & { compiledAfter: number }> {
    const out: string[] = [];
    const s = await restore({ module: bytes, fingerprint: await fingerprint(bytes), host: hostOf(out, new TextEncoder().encode('go\n')), snapshot: snap, ...code });
    const before = s.jitStats().pagesCompiled;
    const outcome = await drive(s);
    const stats = s.jitStats();
    s.free();
    return { outcome, out: out.join(''), stats, compiledAfter: stats.pagesCompiled - before };
  }

  test('takes the settings it is given, off, on and changed', async () => {
    const snap = await waiting({ jit: { threshold: 0 }, aotRecord: () => {} });
    const interp = await ran('loop');
    const off = await resumed(snap, {});
    expect(off.compiledAfter, 'off: nothing compiled after the restore').toBe(0);
    const pages: AotPage[] = [];
    const on = await resumed(snap, { jit: { threshold: 0 }, aotRecord: (page) => void pages.push(page) });
    expect(on.compiledAfter, 'on: compiled again').toBeGreaterThan(0);
    expect(pages.length, 'and recorded for the restore that asked').toBeGreaterThan(0);
    const changed = await resumed(snap, { aot: bundleOf(pages) });
    expect(changed.compiledAfter, 'changed: no compiler').toBe(0);
    expect(changed.stats.aotMatches, 'changed: the installed pages ran').toBeGreaterThan(0);
    for (const r of [off, on, changed]) expect(r.out).toBe(interp.out);
  });

  test('twice leaves the memory of the module as the first did', async () => {
    // Many entries, which match no page: what a restore kept of them would show.
    const [real] = packAot(await recordedPages('loop'));
    const keys = Array.from({ length: 512 }, (_, i) => i.toString(16).padStart(16, '0') + 'f'.repeat(16));
    const bundle = [new WebAssembly.Module(withIndex(EMPTY_MODULE, indexOf(real, keys)))];
    const snap = await waiting({});
    const again = async (s0: Snapshot): Promise<Snapshot> => {
      const s = await restore({ module: modules.jit, fingerprint: await fingerprint(modules.jit), host: hostOf([]), snapshot: s0, aot: bundle, jit: { threshold: 0 } });
      const s1 = s.snapshot();
      s.free();
      return s1;
    };
    // The first restore of a snapshot without entries allocates where the next ones free and allocate again: the second and the third are compared.
    const second = await again(await again(snap)), third = await again(second);
    expect(third.memory.length).toBe(second.memory.length);
    let differ = 0;
    for (let i = 0; i < second.memory.length; i++) if (second.memory[i] !== third.memory[i]) differ++;
    // An entry is 24 bytes: the entries of one restore kept into the next would differ by that many times the bundle's pages.
    expect(differ, 'bytes that differ').toBeLessThan(256);
  });
});

describe('where nothing can be compiled', () => {
  const refuse = (): WebAssembly.Module => { throw new Error('this host compiles nothing'); };

  test('installed code runs', async () => {
    const bundle = await recordedBundle('fork');
    const interp = await ran('fork');
    for (const bytes of [modules.jit, modules.aot]) {
      const aot = await ran('fork', { aot: bundle, compile: refuse }, bytes);
      expect(aot.stats.aotMatches).toBeGreaterThan(0);
      same(aot, interp);
    }
  });

  test('the compiler is refused by name', async () => {
    await expect(begin('loop', { jit: {}, compile: refuse })).rejects.toMatchObject({ code: 'ERR_ARMUSER_NO_COMPILE' });
  });

  test('a module without the feature refuses the options', async () => {
    await expect(begin('loop', { jit: {} }, modules.aot)).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
    await expect(begin('loop', { aotRecord: () => {} }, modules.aot)).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
    const plain = new Uint8Array(fs.readFileSync(fileURLToPath(import.meta.resolve('@armuser/linux/armuser_linux.wasm'))));
    await expect(begin('loop', { aot: [] }, plain)).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
  });
});

test('an installed module that leaves a slot empty is refused, and its page interpreted', async () => {
  const [bundle] = packAot(await recordedPages('loop'));
  const empty = [new WebAssembly.Module(withIndex(EMPTY_MODULE, (() => { const v = aotSection(bundle); return new Uint8Array(v.buffer, v.byteOffset, v.byteLength); })()))];
  const interp = await ran('loop'), refused = await ran('loop', { aot: empty }, modules.aot);
  expect(refused.stats.aotMatches).toBeGreaterThan(0);
  expect(refused.stats.pagesRefused).toBeGreaterThan(0);
  same(refused, interp);
});

test('an installed module whose element segment is longer than its index is refused before it fills a slot', async () => {
  // Each page with one more page, of a key above every page's, that the index leaves out.
  const overlong = [...new Map((await recordedPages('loop')).map((p) => [p.key, p])).values()].map((p) => {
    const [whole] = packAot([p, { ...p, key: 'f'.repeat(32) }]);
    const v = aotSection(whole), index = new Uint8Array(v.buffer, v.byteOffset, 40 + 4120).slice();
    new DataView(index.buffer).setUint32(4, 1, true);
    return new WebAssembly.Module(withIndex(withoutIndex(whole), index));
  });
  const interp = await ran('loop'), refused = await ran('loop', { aot: overlong }, modules.aot);
  expect(refused.stats.aotMatches).toBeGreaterThan(0);
  expect(refused.stats.aotLoads, 'no module was instantiated').toBe(0);
  expect(refused.stats.pagesRefused).toBeGreaterThan(0);
  same(refused, interp);
});

// As for every host function: an exception of aotRecord, called inside a step, is the step's, and the session has failed for good (nothing enters
// the module again, which was left inside a run).
test('an aotRecord that throws fails the session as a host function that throws does', async () => {
  const boom = new Error('aotRecord failed');
  const s = await begin('loop', { jit: { threshold: 0 }, aotRecord: () => {
    throw boom;
  } });
  await expect(drive(s)).rejects.toBe(boom);
  expect(() => s.step()).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
});

test('a page whose words are not those of its record is not entered there', async () => {
  // One page to a module; the words of the first record changed, its key kept.
  const bundle = packAot(await recordedPages('loop'), { maxPages: 1 });
  const altered = bundle.slice();
  altered[0] = bundle[0].slice();
  const v = aotSection(altered[0]);
  v.setUint32(40 + 24, v.getUint32(40 + 24, true) ^ 1, true);
  const interp = await ran('loop'), r = await ran('loop', { aot: altered.map((m) => new WebAssembly.Module(m as Uint8Array<ArrayBuffer>)) }, modules.aot);
  expect(r.stats.aotMismatches, 'the page of the altered record was compared and run without its code').toBeGreaterThan(0);
  same(r, interp);
});

describe('the command line', () => {
  const manifestUrl = new URL(import.meta.resolve('@armuser/linux/package.json'));
  const command = fileURLToPath(new URL((JSON.parse(fs.readFileSync(manifestUrl, 'utf8')) as { bin: { armuser: string } }).bin.armuser, manifestUrl));
  const armuserOn = (program: string[], ...args: string[]): { status: number | null; stdout: string; stats: JitStats | null } => {
    const r = spawnSync(process.execPath, [command, '--module', files.jit, ...args, ...program], { encoding: 'utf8' });
    const line = r.stderr.trim().split('\n').at(-1) ?? '';
    return { status: r.status, stdout: r.stdout, stats: line.startsWith('{') ? (JSON.parse(line) as JitStats) : null };
  };
  const armuser = (...args: string[]): ReturnType<typeof armuserOn> => armuserOn([files.guest, 'fork'], ...args);

  test('records a run to a bundle module and runs from it without the compiler', () => {
    const file = path.join(scratch, 'recorded.wasm');
    const interp = armuser('--jit-stats');
    const recording = armuser('--jit', '0', '--aot-record', file, '--jit-stats');
    expect(WebAssembly.Module.customSections(new WebAssembly.Module(fs.readFileSync(file)), 'armuser.aot').length, 'a bundle module').toBe(1);
    const replay = armuser('--aot', file, '--jit-stats');
    expect(interp.stdout).toMatch(/done\n$/);
    expect(interp.stats?.pagesCompiled).toBe(0);
    expect(recording.stats?.pagesCompiled).toBeGreaterThan(0);
    expect(replay.stats?.pagesCompiled).toBe(0);
    expect(replay.stats?.aotMatches).toBeGreaterThan(0);
    for (const r of [recording, replay]) expect({ status: r.status, stdout: r.stdout }).toEqual({ status: interp.status, stdout: interp.stdout });
  });

  test('splits what it records by a bound, gathers runs by recording what an earlier bundle lacks, and runs from all the files', () => {
    // A program whose two loops are in two pages of code.
    const pair = [files.guest, 'two'];
    const interp = armuserOn(pair, '--jit-stats');
    const split = path.join(scratch, 'split.wasm');
    const first = armuserOn(pair, '--jit', '0', '--aot-max-pages', '1', '--aot-record', split, '--jit-stats');
    const parts = fs.readdirSync(scratch).filter((f) => /^split-\d+\.wasm$/.test(f)).sort().map((f) => path.join(scratch, f));
    expect(parts.length, 'one file per module').toBeGreaterThan(1);
    expect(fs.existsSync(split), 'a numbered file, not the name itself').toBe(false);
    for (const f of parts) expect(readAot(new WebAssembly.Module(fs.readFileSync(f))).pages.length).toBe(1);
    const replay = armuserOn(pair, ...parts.flatMap((f) => ['--aot', f]), '--jit-stats');
    expect(replay.stats?.pagesCompiled).toBe(0);
    expect(replay.stats?.aotMatches).toBe(first.stats?.pagesCompiled);
    // A run that has the first file records the pages it lacks alone; the two files together run all.
    const rest = path.join(scratch, 'rest.wasm');
    const second = armuserOn(pair, '--jit', '0', '--aot', parts[0], '--aot-record', rest, '--jit-stats');
    expect(second.stats?.pagesCompiled, 'the pages of the first file are not compiled again').toBeLessThan(first.stats?.pagesCompiled ?? 0);
    const both = armuserOn(pair, '--aot', parts[0], '--aot', rest, '--jit-stats');
    expect(both.stats?.pagesCompiled).toBe(0);
    expect(both.stats?.aotMatches).toBe(first.stats?.pagesCompiled);
    for (const r of [first, replay, second, both]) expect({ status: r.status, stdout: r.stdout }).toEqual({ status: interp.status, stdout: interp.stdout });
    for (const bound of ['0', 'many']) expect(armuserOn(pair, '--jit', '0', '--aot-max-pages', bound, '--aot-record', split).status, `a bound of ${bound}`).toBe(125);
    expect(armuserOn(pair, '--aot-max-bytes', '9999').status, 'a bound without --aot-record').toBe(125);
  });

  test('takes a limit of compiled bytes and refuses a threshold that is no number', () => {
    const limited = armuser('--jit', '0', '--jit-max-code-bytes', '1', '--jit-stats');
    expect(limited.stats?.pagesOverBudget).toBeGreaterThan(0);
    expect(armuser('--jit', 'often').status).toBe(125);
    expect(armuser('--jit-max-code-bytes', '1').status, 'a limit without --jit').toBe(125);
    expect(armuser('--aot-record', path.join(scratch, 'unused')).status, 'recording without --jit').toBe(125);
  });

  test('refuses a file that is no bundle module, and a bundle of the other kind by its header', () => {
    const empty = path.join(scratch, 'empty.wasm');
    fs.writeFileSync(empty, EMPTY_MODULE);
    const notBundle = spawnSync(process.execPath, [command, '--module', files.jit, '--aot', empty, files.guest, 'fork'], { encoding: 'utf8' });
    expect(notBundle.status).toBe(125);
    expect(notBundle.stderr).toMatch(/aot module 0 has no custom section armuser.aot/);
    const dir = path.join(scratch, 'not-a-file');
    fs.mkdirSync(dir);
    expect(spawnSync(process.execPath, [command, '--module', files.jit, '--aot', dir, files.guest, 'fork'], { encoding: 'utf8' }).status, 'a directory').toBe(125);
    // A bundle recorded by the module built with or without wasm-float, given to the module of the other kind.
    const file = path.join(scratch, 'own.wasm');
    expect(armuser('--jit', '0', '--aot-record', file).status).toBe(0);
    const other = jitBuilt(jitKind('armuser_linux_aot.wasm') === 'armuser_linux_aot.wasm' ? 'armuser_linux_aot_float.wasm' : 'armuser_linux_aot.wasm');
    const crossed = spawnSync(process.execPath, [command, '--module', other, '--aot', file, files.guest, 'fork'], { encoding: 'utf8' });
    expect(crossed.status).toBe(125);
    expect(crossed.stderr).toMatch(/aot module 0 was made for another build: its wasmFloat is/);
  });
});
