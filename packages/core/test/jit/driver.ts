// The compiler to WebAssembly (crates/core/src/jit/, include/armuser/jit.h) against the interpreter: one program run on five ways over the modules the
// wasm32 or wasm64 preset builds with ARMUSER_COMPILED_MODULES (cmake/compiled_modules.cmake): the interpreter (an engine of the module with the compiler, without
// it), the compiler at thresholds 0 and 64, the compiler at threshold 0 recording its pages, all four engines of one module instance, and the module
// with the installer alone running the recorded pages, packed (packAot) and installed. With JIT_FLOAT the modules are those built
// with the feature wasm-float (with JIT_RELAXED, wasm-relaxed-simd), and the interpreter is that of the module built without it: the integer kernels are the oracle of the
// floating-point forms that compiled code computes with WebAssembly's floating-point instructions (jit/fp.rs).
import { loadCore, type AotPage, type Core, type Engine, type EngineOptions, type JitStats } from '@armuser/core';
import { install } from '../../../../tests/support/aot.ts';
export { aotSection } from '../../../../tests/support/aot.ts';
export { firstDiff, runLoop, words, type LoopRun } from './loop.ts';

/** The counters the tests read (armu_jit_stats), summed over the engines a program freed. */
export type Stats = { compiled: number; refused: number; aotMatched: number; aotLoaded: number; aotMismatched: number };
type MeasuredCore = Core & { counters: JitStats[] };

/** A view of core whose engines all get opts, and whose `stats` are the counters of the engines the program freed (read as each is freed). */
function withEngines(core: Core, opts: EngineOptions): MeasuredCore {
  const counters: JitStats[] = [];
  return Object.create(core, {
    counters: { value: counters },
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
  }) as MeasuredCore;
}
/** The sum of the counters of the engines freed since the last call. */
export function stats(view: MeasuredCore): Stats {
  const all = view.counters.splice(0);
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

export async function core(module: WebAssembly.Module, threshold: number | null, record?: AotPage[]): Promise<MeasuredCore> {
  return withEngines(await loadCore({ module }), settings(threshold, record));
}

export { install };

export async function installed(aot: WebAssembly.Module[], module: WebAssembly.Module): Promise<MeasuredCore> {
  return withEngines(await loadCore({ module }), { aot });
}

export class Ways {
  private readonly aotModule: WebAssembly.Module;
  readonly recorded: AotPage[];
  private readonly cores: Record<'interp' | 'jit0' | 'jit64' | 'record', MeasuredCore>;
  private constructor(cores: Record<'interp' | 'jit0' | 'jit64' | 'record', MeasuredCore>, recorded: AotPage[], aotModule: WebAssembly.Module) {
    this.aotModule = aotModule;
    this.cores = cores;
    this.recorded = recorded;
  }
  static async create(jitModule: WebAssembly.Module, oracleModule: WebAssembly.Module, aotModule: WebAssembly.Module): Promise<Ways> {
    const recorded: AotPage[] = [];
    const one = await loadCore({ module: jitModule });
    const way = (threshold: number | null, record?: AotPage[]): MeasuredCore => withEngines(one, settings(threshold, record));
    const oracle = oracleModule !== jitModule ? withEngines(await loadCore({ module: oracleModule }), settings(null)) : way(null);
    return new Ways({ interp: oracle, jit0: way(0), jit64: way(64), record: way(0, recorded) }, recorded, aotModule);
  }
  /** program on every way; the aot way installs what the record way recorded in this call (or `aot` when given). */
  async run<T>(program: (core: Core) => T, aot?: WebAssembly.Module[]): Promise<Record<Way, Result<T>>> {
    this.recorded.length = 0;
    const out = {} as Record<Way, Result<T>>;
    for (const way of ['interp', 'jit0', 'jit64', 'record'] as const) {
      stats(this.cores[way]);
      out[way] = { result: program(this.cores[way]), stats: stats(this.cores[way]) };
    }
    const a = await installed(aot ?? install(this.recorded), this.aotModule);
    out.aot = { result: program(a), stats: stats(a) };
    return out;
  }
}

export function countSteps(core: Core): () => number {
  const raw = core as unknown as { x: WebAssembly.Exports & { armu_jit_step: (...a: never[]) => number } };
  const x = raw.x;
  let count = 0;
  raw.x = { ...x, armu_jit_step: (...a) => { count++; return x.armu_jit_step(...a); } };
  return () => count;
}
