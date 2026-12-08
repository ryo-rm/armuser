// The compiler to WebAssembly (crates/core/src/jit/, include/armuser/jit.h) against the interpreter: one program run on five ways over the modules the
// wasm32 or wasm64 preset builds with ARMUSER_COMPILED_MODULES (cmake/compiled_modules.cmake): the interpreter (an engine of the module with the compiler, without
// it), the compiler at thresholds 0 and 64, the compiler at threshold 0 recording its pages, all four engines of one module instance, and the module
// with the installer alone running the recorded pages, packed (packAot) and installed. With JIT_FLOAT the modules are those built
// with the feature wasm-float (with JIT_RELAXED, wasm-relaxed-simd), and the interpreter is that of the module built without it: the integer kernels are the oracle of the
// floating-point forms that compiled code computes with WebAssembly's floating-point instructions (jit/fp.rs).
import fs from 'node:fs';
import { expect } from 'vitest';
import { loadCore, packAot, type AotPage, type Core, type Engine, type EngineOptions, type JitStats } from '@armuser/core';
import { JIT_FLOAT, JIT_RELAXED, jitBuilt, jitKind } from '../../../../tests/support/jit.ts';
import { floatInstructions, total } from '../../../../tests/support/wasm_ops.ts';
export { aotSection } from '../../../../tests/support/aot.ts';
export { firstDiff, runLoop, words, type LoopRun } from './loop.ts';

/** ARMUSER_JIT_SOAK=n runs n times the random cases of a default run. */
export const SOAK: number = Number(process.env.ARMUSER_JIT_SOAK ?? '1');
export const jitModule: WebAssembly.Module = new WebAssembly.Module(fs.readFileSync(jitBuilt(jitKind('armuser_core_jit.wasm'))));
export const aotModule: WebAssembly.Module = new WebAssembly.Module(fs.readFileSync(jitBuilt(jitKind('armuser_core_aot.wasm'))));
/** The file of the module whose interpreter is the oracle of the interp way: always the one built without wasm-float. */
export const oracleFile: string = jitBuilt('armuser_core_jit.wasm');
const oracleModule: WebAssembly.Module = JIT_FLOAT ? new WebAssembly.Module(fs.readFileSync(oracleFile)) : jitModule;

/** The counters the tests read (armu_jit_stats), summed over the engines a program freed. */
export type Stats = { compiled: number; refused: number; aotMatched: number; aotLoaded: number; aotMismatched: number };
const freed = new WeakMap<Core, JitStats[]>();

/** A view of core whose engines all get opts, and whose `stats` are the counters of the engines the program freed (read as each is freed). */
function withEngines(core: Core, opts: EngineOptions): Core {
  const counters: JitStats[] = [];
  const view = Object.create(core, {
    newEngine: {
      value: (o: EngineOptions = {}): Engine => {
        const e = core.newEngine({ ...o, ...opts });
        const free = e.free.bind(e);
        e.free = (): void => {
          counters.push(e.jitStats());
          free();
        };
        return e;
      },
    },
  }) as Core;
  freed.set(view, counters);
  return view;
}
/** The sum of the counters of the engines freed since the last call. */
export function stats(view: Core): Stats {
  const all = (freed.get(view) as JitStats[]).splice(0);
  const sum = (k: keyof JitStats): number => all.reduce((n, s) => n + s[k], 0);
  return { compiled: sum('pagesCompiled'), refused: sum('pagesRefused'), aotMatched: sum('aotMatches'), aotLoaded: sum('aotLoads'), aotMismatched: sum('aotMismatches') };
}

export type Way = 'interp' | 'jit0' | 'jit64' | 'record' | 'aot';
export const WAYS: Way[] = ['interp', 'jit0', 'jit64', 'record', 'aot'];
export type Result<T> = { result: T; stats: Stats };

/** The settings of an engine: the interpreter (threshold null) or the compiler, recording into record when given. */
function settings(threshold: number | null, record?: AotPage[]): EngineOptions {
  return {
    ...(threshold === null ? {} : { jit: { threshold } }),
    ...(record ? { aotRecord: (p: AotPage) => void record.push(p) } : {}),
  };
}

/** A core of the module with the compiler (the oracle's for the interpreter; another build when `module` is given) whose engines have the settings. */
export async function core(threshold: number | null, record?: AotPage[], module: WebAssembly.Module = threshold === null ? oracleModule : jitModule): Promise<Core> {
  return withEngines(await loadCore({ module }), settings(threshold, record));
}

/** The installable form of recorded pages: packed `per` pages to a module, and compiled. */
export function install(recorded: AotPage[], per = 4): WebAssembly.Module[] {
  return packAot(recorded, { maxPages: per }).map((m) => new WebAssembly.Module(m as Uint8Array<ArrayBuffer>));
}

/** A core of the module with the installer alone (another build of it when `module` is given) whose engines install aot. */
export async function installed(aot: WebAssembly.Module[], module: WebAssembly.Module = aotModule): Promise<Core> {
  return withEngines(await loadCore({ module }), { aot });
}

export class Ways {
  readonly recorded: AotPage[];
  private readonly cores: Record<'interp' | 'jit0' | 'jit64' | 'record', Core>;
  private constructor(cores: Record<'interp' | 'jit0' | 'jit64' | 'record', Core>, recorded: AotPage[]) {
    this.cores = cores;
    this.recorded = recorded;
  }
  static async create(): Promise<Ways> {
    const recorded: AotPage[] = [];
    const one = await loadCore({ module: jitModule });
    const way = (threshold: number | null, record?: AotPage[]): Core => withEngines(one, settings(threshold, record));
    const oracle = JIT_FLOAT ? withEngines(await loadCore({ module: oracleModule }), settings(null)) : way(null);
    return new Ways({ interp: oracle, jit0: way(0), jit64: way(64), record: way(0, recorded) }, recorded);
  }
  /** program on every way; the aot way installs what the record way recorded in this call (or `aot` when given). */
  async run<T>(program: (core: Core) => T, aot?: WebAssembly.Module[]): Promise<Record<Way, Result<T>>> {
    this.recorded.length = 0;
    const out = {} as Record<Way, Result<T>>;
    for (const way of ['interp', 'jit0', 'jit64', 'record'] as const) {
      stats(this.cores[way]);
      out[way] = { result: program(this.cores[way]), stats: stats(this.cores[way]) };
    }
    const a = await installed(aot ?? install(this.recorded));
    out.aot = { result: program(a), stats: stats(a) };
    return out;
  }
}

/**
 * The floating-point instructions of the pages the record way compiled in the last run: none in a build without wasm-float; with it, when
 * `emitted`, some on a page, so that the comparison ran on WebAssembly's floating-point instructions.
 */
export function expectFloatPages(recorded: AotPage[], emitted: boolean): void {
  const counts = recorded.map((p) => total(floatInstructions(p.code)));
  expect(counts.length, 'pages were recorded').toBeGreaterThan(0);
  if (!JIT_FLOAT) expect(counts.filter((n) => n > 0).length, 'pages with a floating-point instruction, without wasm-float').toBe(0);
  else if (emitted) expect(Math.max(...counts), 'floating-point instructions on a page, with wasm-float').toBeGreaterThan(0);
}

/** The relaxed SIMD instructions of compiled code in a module: f32x4.relaxed_madd and f32x4.relaxed_nmadd (crates/core/src/jit/fp.rs). */
export function relaxedOps(code: Uint8Array): number {
  const found = floatInstructions(code);
  return (found.get('fd:0x105') ?? 0) + (found.get('fd:0x106') ?? 0);
}

/** The relaxed SIMD instructions of the pages the record way compiled in the last run: some on the modules of JIT_RELAXED when `emitted`, none otherwise. */
export function expectRelaxedPages(recorded: AotPage[], emitted: boolean): void {
  const n = recorded.reduce((k, p) => k + relaxedOps(p.code), 0);
  if (JIT_RELAXED && emitted) expect(n, 'relaxed SIMD instructions on the pages').toBeGreaterThan(0);
  else expect(n, 'relaxed SIMD instructions on the pages').toBe(0);
}
