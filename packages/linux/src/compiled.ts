// Compiled code (include/armuser/jit.h; linux.h, "Compiled code") for a plain module built with the feature jit or aot: the host functions of jit.h
// over the module's function table, and the options of a session, which go to the functions of linux.h for the run. One session per instance:
// the instance has one set of installed modules, one recorder and one function that compiles bytes.
import { aotEntries, type AotHeader, type AotPage, type JitStats } from '@armuser/core';
import { ArmuserError } from './error.js';

/** The options of `start` and `restore` for compiled code. Each needs a module built with it; another module throws an ArmuserError (ERR_ARMUSER_UNIMPL). */
export interface CompiledCodeOptions {
  /**
   * armu_linux_jit_enable: the engine of every process of the run compiles the pages it runs often into WebAssembly (a module with the feature jit).
   * `threshold` sets the initial number of entries into a page at block boundaries before compilation (30000 by default, 0 to compile on the
   * first entry). Except while recording ahead-of-time bundles or on shared-memory builds, the count doubles for every 32 pages the engine
   * compiles since it last forgot its compiled code, up to 256 times `threshold` or 4294967295, whichever comes first.
   * `maxCodeBytes` limits the emitted bytes of the engine's live compiled pages (0 by default for no limit).
   * Throws an ArmuserError (ERR_ARMUSER_NO_COMPILE) where `compile` cannot compile.
   * `groupPages` shares a module among nearby compiled pages on a worker. It defaults to false.
   * ARM and Thumb share a compiled page. Grouped compilation is unavailable on 32-bit Arm.
   */
  jit?: { threshold?: number; maxCodeBytes?: number; groupPages?: boolean };
  /**
   * armu_linux_aot_install: the engine of every process runs the code of `aot`, the bundle modules `packAot` (@armuser/core) made, compiled by the
   * program, for the pages whose key and words they recorded (a module with the feature jit or aot). A module is refused as `Engine.aotInstall` of
   * @armuser/core refuses it, by the header of the run (armu_linux_aot_header). The modules are compiled already, so this works where `compile` cannot compile.
   */
  aot?: WebAssembly.Module[];
  /** armu_linux_jit_record: gets each page an engine of the run compiles, what `packAot` takes for a later run (a module with the feature jit). */
  aotRecord?: (page: AotPage) => void;
  /** Compile synchronously, returning the module of exactly these bytes. The default is new WebAssembly.Module(bytes).
   * A throw after the startup probe refuses the load. The page stays interpreted and jitStats reports loadFailures and lastFailure.
   * A custom Wasm import must catch exceptions itself, clear any partial installation and return a refusal (jit.h). */
  compile?: (bytes: Uint8Array) => WebAssembly.Module;
}

type Pointer = number | bigint;
// What a plain module with compiled code exports beyond the run: the helper of jit.h, the functions of linux.h and the function table.
type Exports = {
  memory: WebAssembly.Memory;
  calloc(n: Pointer, size: Pointer): Pointer;
  free(ptr: Pointer): void;
  __indirect_function_table?: WebAssembly.Table;
  armu_jit_step?: WebAssembly.ExportValue;
  armu_private_jit_bound?(count: number): Pointer;
  armu_jit_slots?(first: number, count: number): number;
  armu_linux_aot_install?(p: Pointer, entries: Pointer, n: number): number;
  armu_linux_aot_header?(p: Pointer, out: Pointer): number;
  armu_linux_jit_stats?(p: Pointer, out: Pointer): number;
  armu_linux_jit_enable?(p: Pointer, cfg: Pointer): number;
  armu_linux_jit_record?(p: Pointer, on: number): number;
};

// The slots of compiled code the layer reserves at the end of the function table (jit.h, armu_jit_slots).
const JIT_SLOTS = 16384;
const DEFAULT_JIT_THRESHOLD = 30_000;
// The smallest module, which a runtime that does not let a program compile WebAssembly refuses.
const EMPTY_MODULE = new Uint8Array([0, 0x61, 0x73, 0x6d, 1, 0, 0, 0]);
const STATS_BYTES = 184;
const PAGE_BYTES = 4096;
// The counters of armu_jit_counters after its size, in its order.
const STATS_NAMES: (keyof JitStats)[] = ['pagesCompiled', 'pagesRefused', 'pagesOverBudget', 'pagesReleased', 'livePages', 'codeBytes', 'entries', 'insns', 'links',
  'misses', 'aotLookups', 'aotMatches', 'aotLoads', 'aotMismatches', 'pagesNoSlot', 'workerRefusals', 'loadFailures', 'lastFailure', 'failureSerial'];
const ERR_NAMES: Record<string, string> = { '-4097': 'ARMU_ERR_ARG', '-4099': 'ARMU_ERR_NOMEM', '-4100': 'ARMU_ERR_BUSY', '-4098': 'ARMU_ERR_SIZE', '-4105': 'ARMU_ERR_STATE', '-4101': 'ARMU_ERR_UNIMPL' };
const hex = (v: bigint): string => BigInt.asUintN(64, v).toString(16).padStart(16, '0');
const address = (v: Pointer): number => (typeof v === 'bigint' ? Number(v) : v >>> 0);

function fitsSlots(m: WebAssembly.Module, env: WebAssembly.ModuleImports, first: number, n: number, wide: boolean, sentinel: WebAssembly.ExportValue): boolean {
  const index = (k: number): number => (wide ? BigInt(k) : k) as number;
  const own = new WebAssembly.Table({ element: 'anyfunc', initial: index(first + n), ...(wide ? { address: 'i64' } : {}) } as WebAssembly.TableDescriptor, sentinel);
  try {
    new WebAssembly.Instance(m, { env: { ...env, tab: own, tbase: index(first) } });
  } catch {
    return false;
  }
  for (let k = 0; k < first; k++) if (own.get(index(k)) !== sentinel) return false;
  return true;
}

/** Whether the module has compiled code: `aot` when it imports the host functions of jit.h, `jit` when it has the compiler too. */
export function compiledFeatures(module: WebAssembly.Module): { aot: boolean; jit: boolean } {
  const aot = WebAssembly.Module.imports(module).some((i) => i.module === 'env' && i.name === 'armu_jit_load');
  const jit = WebAssembly.Module.exports(module).some((e) => e.name === 'armu_linux_jit_enable');
  return { aot, jit };
}

/** The options checked before any module is loaded: a value the layer would refuse is a RangeError or a TypeError here. */
export function checkCompiledOptions(options: CompiledCodeOptions): void {
  const { jit, aot, aotRecord, compile } = options;
  if (jit !== undefined) {
    const { threshold = DEFAULT_JIT_THRESHOLD, maxCodeBytes = 0 } = jit;
    if (!Number.isInteger(threshold) || threshold < 0 || threshold > 0xffffffff) throw new RangeError('jit.threshold is a whole number from 0 to 4294967295');
    if (!Number.isSafeInteger(maxCodeBytes) || maxCodeBytes < 0) throw new RangeError('jit.maxCodeBytes is a whole number from 0');
  }
  if (aot !== undefined && (!Array.isArray(aot) || !aot.every((m) => m instanceof WebAssembly.Module))) throw new TypeError('aot is a list of WebAssembly.Module, the bundles packAot made');
  if (aotRecord !== undefined && typeof aotRecord !== 'function') throw new TypeError('aotRecord is a function (page) => void');
  if (compile !== undefined && typeof compile !== 'function') throw new TypeError('compile is a function (bytes) => WebAssembly.Module');
}

/**
 * The compiled code of one instance: what the host functions of jit.h use, and the options of its session. `x` is set once the instance exists.
 * A module without compiled code has no Compiled, and a session given the options throws.
 */
export class Compiled {
  has: { aot: boolean; jit: boolean };
  x: Exports | null;
  wide: boolean;
  // The installed modules and, by module and function, the words their code was recorded for (readAot), kept outside the module's memory.
  aot: { modules: WebAssembly.Module[]; words: Uint8Array[][] } | null;
  recordError: { error: unknown } | null = null;
  record: ((page: AotPage) => void) | null;
  header: AotHeader | null;
  compile: (bytes: Uint8Array) => WebAssembly.Module;
  // The range of slots of compiled code reserved in the table of the instance.
  slots: { first: number; count: number } | null;
  bounds: { first: number; count: number } | null = null;
  legacyEntries: Map<number, object> | null = null;
  constructor(has: { aot: boolean; jit: boolean }) {
    this.has = has;
    this.x = null;
    this.wide = false;
    this.aot = null;
    this.record = null;
    this.header = null;
    this.slots = null;
    this.compile = (bytes) => new WebAssembly.Module(bytes as Uint8Array<ArrayBuffer>);
  }
  // Once the instance exists: the slots of compiled code, empty entries at the end of its function table, which the core gets.
  pendingGrowth = false;
  attach(x: Exports, wide: boolean): void {
    this.x = x;
    this.wide = wide;
    const t = x.__indirect_function_table;
    if (!(t instanceof WebAssembly.Table) || typeof x.armu_jit_slots !== 'function') throw new ArmuserError('ERR_ARMUSER_MODULE', 'the module has compiled code and does not export its function table and armu_jit_slots');
    const bound = x.armu_private_jit_bound;
    if (bound) this.bounds = { first: address(bound(0)), count: address(bound(1)) };
    else this.legacyEntries = new Map();
    const first = Number(t.length);
    try { t.grow(this.big(JIT_SLOTS) as number); }
    catch { this.pendingGrowth = true; }
    this.slots = { first, count: JIT_SLOTS };
    this.giveSlots();
  }
  /** armu_jit_slots with the range of the instance: at attach, and after a restore (armu_linux_after_restore), whose memory holds the writer's. */
  giveSlots(): void {
    const { first, count } = this.slots as { first: number; count: number };
    this.check('armu_jit_slots', (this.x as Exports).armu_jit_slots!(first, count));
    this.legacyEntries?.clear();
  }
  private big(v: number): Pointer {
    return this.wide ? BigInt(v) : v;
  }
  private bytes(ptr: Pointer, n: Pointer): Uint8Array {
    return new Uint8Array((this.x as Exports).memory.buffer, address(ptr), address(n)).slice();
  }
  private alloc(n: number): number {
    const p = address((this.x as Exports).calloc(this.big(1), this.big(n)));
    if (!p) throw new ArmuserError('ERR_ARMUSER_NOMEM', `the module has no memory left for ${n} bytes`);
    return p;
  }
  private check(entry: string, r: number): void {
    if (r === 0) return;
    const name = ERR_NAMES[r] ?? String(r);
    if (r === -4097) throw new RangeError(`${entry}: a bad argument (${name})`);
    throw new ArmuserError(r === -4101 ? 'ERR_ARMUSER_UNIMPL' : r === -4099 ? 'ERR_ARMUSER_NOMEM' : r === -4100 ? 'ERR_ARMUSER_BUSY' : r === -4105 ? 'ERR_ARMUSER_STATE' : 'ERR_ARMUSER_INTERNAL', `${entry} refused (${name})`);
  }

  /** The host functions of jit.h, imported from env by the module. */
  imports(): WebAssembly.ModuleImports {
    const table = (): WebAssembly.Table => (this.x as Exports).__indirect_function_table as WebAssembly.Table;
    const index = (k: number): number => (this.wide ? BigInt(k) : k) as number;
    const clear = WebAssembly.Table.prototype.set;
    const contains = (first: number, n: number): boolean => {
      if (first === 0 || n === 0 || first + n > Number(table().length)) return false;
      const bounds = this.bounds;
      if (!bounds) return true;
      const v = new DataView((this.x as Exports).memory.buffer), base = v.getUint32(bounds.first, true);
      return first >= base && first + n <= base + v.getUint32(bounds.count, true);
    };
    return {
      armu_jit_load: (_e: Pointer, slot: number, count: number, code: Pointer, size: Pointer, module: number): number => {
        const x = this.x as Exports, t = table(), first = slot >>> 0, n = count >>> 0;
        let reserved = false, failure = 5;
        try {
          if (this.pendingGrowth) {
            const range = this.slots!;
            if (Number(t.length) !== range.first) return 5;
            t.grow(index(range.count));
            this.pendingGrowth = false;
          }
          failure = 4;
          if (!contains(first, n) || (address(code) !== 0 && n > 64)) return -1;
          for (let k = first; k < first + n; k++) if (t.get(index(k)) !== null) return -1;
          reserved = true;
          const env: WebAssembly.ModuleImports = { mem: x.memory, step: x.armu_jit_step as WebAssembly.ImportValue, tab: t };
          if (address(code) !== 0) {
            failure = 6;
            const bytes = this.bytes(code, size);
            failure = 2;
            const compiled = this.compile(bytes);
            failure = 3;
            const inst = new WebAssembly.Instance(compiled, { env });
            failure = 4;
            for (let k = 0; k < n; k++) {
              const name = n === 1 ? 'f' : 'f' + k.toString(16).padStart(2, '0');
              if (typeof inst.exports[name] !== 'function') throw new TypeError('missing page export');
              t.set(index(first + k), inst.exports[name]);
            }
          } else {
            failure = 3;
            const m = this.aot?.modules[module >>> 0];
            if (m === undefined || !fitsSlots(m, env, first, n, this.wide, x.armu_jit_slots!)) return 3;
            // An i64 global takes a BigInt on memory64, which the declared import type does not list.
            new WebAssembly.Instance(m, { env: { ...env, tbase: index(first) } });
          }
          for (let k = first; k < first + n; k++) {
            if (t.get(index(k)) === null) throw new TypeError('empty compiled slot');
          }
          if (this.legacyEntries) {
            for (let k = first; k < first + n; k++) this.legacyEntries.set(k, t.get(index(k)));
          }
          return 0;
        } catch {
          if (reserved) for (let k = first; k < first + n; k++) clear.call(t, index(k), null);
          return failure;
        }
      },
      armu_jit_release: (_e: Pointer, slot: number, count: number): void => {
        try {
          const t = table(), first = slot >>> 0, n = count >>> 0;
          if (!contains(first, n)) return;
          const owned = this.legacyEntries;
          if (owned) {
            for (let k = first; k < first + n; k++) if (owned.get(k) !== t.get(index(k))) return;
          }
          for (let k = first; k < first + n; k++) {
            clear.call(t, index(k), null);
            owned?.delete(k);
          }
        } catch {}
      },
      armu_aot_compare: (_e: Pointer, module: number, fn: number, words: Pointer): number => {
        try {
          const recorded = this.aot?.words[module >>> 0]?.[fn >>> 0];
          if (recorded === undefined) return -1;
          const got = new Uint8Array((this.x as Exports).memory.buffer, address(words), PAGE_BYTES);
          for (let i = 0; i < PAGE_BYTES; i++) if (got[i] !== recorded[i]) return -1;
          return 0;
        } catch { return 8; }
      },
      armu_jit_recorded: (_e: Pointer, key0: bigint, key1: bigint, base: bigint, code: Pointer, size: Pointer, words: Pointer): void => {
        try {
          if (this.record === null || this.header === null) return;
          this.record({ key: hex(key0) + hex(key1), base: BigInt.asUintN(64, base), code: this.bytes(code, size), words: this.bytes(words, PAGE_BYTES), header: this.header });
        } catch (error) { this.recordError ??= { error }; }
      },
    };
  }

  /** What the options need of the build and of the runtime, which no program or snapshot changes: refused before anything is loaded. */
  prepare(options: CompiledCodeOptions): void {
    const { jit, aot, aotRecord, compile } = options;
    if (aot !== undefined && !this.has.aot) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module runs no code compiled ahead of time (jit.h, the feature aot)');
    if ((jit !== undefined || aotRecord !== undefined) && !this.has.jit) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no compiler (jit.h, the feature jit)');
    if (compile !== undefined) this.compile = compile;
    if (jit !== undefined) {
      try { this.compile(EMPTY_MODULE); }
      catch (error) { throw new ArmuserError('ERR_ARMUSER_NO_COMPILE', 'the runtime does not let the loader compile WebAssembly, which jit needs: use aot', { cause: error }); }
    }
  }

  /** The options (checkCompiledOptions has checked their values) given to the run p: before it runs, and again after a restore. */
  apply(p: Pointer, options: CompiledCodeOptions): void {
    this.prepare(options);
    const { jit, aot, aotRecord } = options;
    const x = this.x as Exports;
    if (aot !== undefined) this.install(p, aot);
    if (jit !== undefined) {
      const size = jit.groupPages ? 24 : 16;
      const cfg = this.alloc(size);
      try {
        const v = new DataView(x.memory.buffer);
        v.setUint32(cfg, size, true);
        if (size === 24) v.setBigUint64(cfg + 16, 1n, true);
        v.setUint32(cfg + 4, jit.threshold ?? DEFAULT_JIT_THRESHOLD, true);
        v.setBigUint64(cfg + 8, BigInt(jit.maxCodeBytes ?? 0), true);
        this.check('armu_linux_jit_enable', (x.armu_linux_jit_enable as NonNullable<Exports['armu_linux_jit_enable']>)(p, this.big(cfg)));
      } finally {
        x.free(this.big(cfg));
      }
    }
    if (aotRecord !== undefined) {
      this.header = this.aotHeader(p);
      this.check('armu_linux_jit_record', (x.armu_linux_jit_record as NonNullable<Exports['armu_linux_jit_record']>)(p, 1));
      this.record = aotRecord;
    }
  }

  /** armu_linux_aot_header of the run p, as `Engine.aotHeader` of @armuser/core gives it: pointer_width, wasm_float, version, features, layout. */
  aotHeader(p: Pointer): AotHeader {
    const x = this.x as Exports;
    const out = this.alloc(32);
    try {
      this.check('armu_linux_aot_header', (x.armu_linux_aot_header as NonNullable<Exports['armu_linux_aot_header']>)(p, this.big(out)));
      const v = new DataView(x.memory.buffer);
      return { pointerWidth: v.getUint32(out, true), wasmFloat: v.getUint32(out + 4, true) !== 0, version: v.getBigUint64(out + 8, true), features: v.getBigUint64(out + 16, true),
        layout: v.getBigUint64(out + 24, true) };
    } finally {
      x.free(this.big(out));
    }
  }

  // armu_linux_aot_install with the entries of the modules' indices (aotEntries). The run copies them.
  private install(p: Pointer, modules: WebAssembly.Module[]): void {
    const x = this.x as Exports;
    const header = this.aotHeader(p);
    const { entries, words } = aotEntries(modules, header);
    const at = this.alloc(Math.max(24, entries.length));
    try {
      new Uint8Array(x.memory.buffer, at, entries.length).set(entries);
      this.check('armu_linux_aot_install', (x.armu_linux_aot_install as NonNullable<Exports['armu_linux_aot_install']>)(p, this.big(at), entries.length / 24));
      this.aot = { modules, words };
    } finally {
      x.free(this.big(at));
    }
  }

  /** armu_linux_jit_stats of the run p: the counters of its engines, live and gone. */
  stats(p: Pointer): JitStats {
    const x = this.x as Exports;
    const out = this.alloc(STATS_BYTES);
    try {
      new DataView(x.memory.buffer).setUint32(out, STATS_BYTES, true);
      this.check('armu_linux_jit_stats', (x.armu_linux_jit_stats as NonNullable<Exports['armu_linux_jit_stats']>)(p, this.big(out)));
      const v = new DataView(x.memory.buffer, out, STATS_BYTES);
      const counters = Object.fromEntries(STATS_NAMES.map((name, k) => [name, Number(v.getBigUint64(8 + 8 * k, true))])) as JitStats;
      counters.workerKeyFailures = Number(v.getBigUint64(176, true));
      return counters;
    } finally {
      x.free(this.big(out));
    }
  }
}
