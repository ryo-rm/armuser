// The core alone: the instruction-level API of include/armuser/cpu.h and mem.h over armuser_core.wasm, for an embedder that does not want the Linux layer.
// It uses no Node API and no DOM API. The headers are the authority for what each call does.
// The module imports only calloc and free (the engine allocates its page map and code cache with them), which this file provides over the module's own
// linear memory. A guest address, a size and a budget are BigInt in results and BigInt or Number in arguments.
import { CpuStateImpl } from './cpu_state.js';
import { moduleRefusal } from './module_version.js';
import { PACKAGE_VERSION } from './version.js';

// The forms of a module the loader takes, as in `@armuser/linux`: written out here so that this package needs nothing of that one.
type ModuleSource = ArrayBuffer | ArrayBufferView | string | URL | Response | WebAssembly.Module;

type Int = bigint | number;

/**
 * The codes `ArmuserError.code` has here. The set is open: a later release adds codes, and a program handles the one it does not know.
 *
 * | Code | The condition |
 * |---|---|
 * | `ERR_ARMUSER_STATE` | the arguments are valid and the object is not in the state the call needs (a freed cpu state) |
 * | `ERR_ARMUSER_BUSY` | the call came while another one runs on the same object |
 * | `ERR_ARMUSER_UNIMPL` | this build of the module has no such thing |
 * | `ERR_ARMUSER_NOMEM` | the module has no memory for the call |
 * | `ERR_ARMUSER_UNMAPPED` | the guest address is not mapped |
 * | `ERR_ARMUSER_MODULE` | the module cannot be had or is not one this loader uses: not fetched, not armuser's, another version |
 * | `ERR_ARMUSER_INTERNAL` | the library or a module broke its own contract; nothing the caller did |
 */
export type ArmuserErrorCode = 'ERR_ARMUSER_NOMEM' | 'ERR_ARMUSER_BUSY' | 'ERR_ARMUSER_UNIMPL' | 'ERR_ARMUSER_UNMAPPED' | 'ERR_ARMUSER_STATE' | 'ERR_ARMUSER_MODULE' | 'ERR_ARMUSER_INTERNAL';

/**
 * What a run returns (armu_event), as a union on `kind` with the members the header gives each kind. The set is open: a later release adds kinds, but only for a
 * caller that asked for them (a run option, a mapping or a function it called), so a loop written against this release never meets one.
 * `fault` is the kind of the fault (`code & ARMU_FAULT_KIND_MASK`) and `protection` is ARMU_FAULT_PROT: the page is mapped without the permission. The sets of
 * `fault` and `access` are open too: a later release adds kinds of fault, and the string 'unknown' stands for one this release does not name.
 */
export type CoreEvent =
  | { kind: 'yield'; reason: 'budget' | 'stop-request' }
  | { kind: 'syscall'; imm: number }
  | { kind: 'hostcall'; addr: bigint }
  | { kind: 'fault'; fault: 'fetch' | 'read' | 'write' | 'undefined' | 'sysreg' | 'brk' | 'align' | (string & {}); protection: boolean; addr: bigint; size: number; insn: number }
  | { kind: 'breakpoint'; addr: bigint }
  | { kind: 'block'; addr: bigint; size: number }
  | { kind: 'no-frame'; access: 'fetch' | 'read' | 'write' | (string & {}); addr: bigint; size: number; insn: number };

/** The module, loaded. Its memory is its own: the engines of one Core share it. */
export interface Core {
  /** The version of the build (armu_version). */
  readonly version: { major: number; minor: number; patch: number };
  /** The linear memory of the module. Every view of it is detached when it grows: read it again after a call. */
  readonly memory: WebAssembly.Memory;
  /** The feature table of the core, in table order (armu_feature_name, armu_feature_mask, armu_feature_requires). */
  features(): Feature[];
  /** The set of every feature the core reports: what an engine has by default (armu_features_default). */
  readonly defaultFeatures: bigint;
  /** The set no engine is without: ARMv8.0 FP and AdvSIMD (armu_features_base). */
  readonly baseFeatures: bigint;
  /** The levels of the Arm architecture, "v8.0" to "v9.5" (armu_level_count, armu_level_name). */
  levels(): string[];
  /**
   * What a level of the architecture makes mandatory (armu_level_features, armu_level_missing). `features` is the set to pass to `newEngine`: the mandatory
   * features that the core has, on top of the base ("v8.0" is `baseFeatures`). Optional features are not in it: OR them in. `missing` names the features
   * the level makes mandatory that no engine of this core has (pointer authentication from v8.3, FEAT_BTI from v8.5, ...), so `features` is then smaller
   * than the level requires. Throws a RangeError for a name that is not in `levels()`.
   */
  level(name: string): { features: bigint; missing: string[] };
  /**
   * armu_engine_new. `features` is a set (the OR of masks) or a list of names; without it, or with 0n, the engine has every feature the core reports.
   * Throws an ArmuserError with code ERR_ARMUSER_UNIMPL for a feature the core does not report (a bit of any word included) and a RangeError for
   * a set without the base or without a feature that one of its features requires. `codeChunkInsns` is armu_config.code_chunk_insns (cpu.h): the instructions of a
   * chunk of decoded code, 32, 64, 128, 256 or 512, or 1024 for whole pages, which is also the default (0); a RangeError for any other number. (`@armuser/linux` takes the same
   * option name with 0 meaning 32, the least memory: its layer runs many small processes.)
   */
  newEngine(options?: { features?: bigint | string[]; codeChunkInsns?: number }): Engine;
}

/** One architecture feature of the core. */
export interface Feature {
  /** The Arm name: "FEAT_LSE". */
  name: string;
  /** Its bit in a set of features. The bit of a name never changes between versions. */
  mask: bigint;
  /** The set of the features it cannot be selected without. */
  requires: bigint;
}

/** One guest address space (armu_engine). */
export interface Engine {
  /** The set of the features of this engine (armu_engine_features): what its ID registers report and its instructions are. */
  readonly features: bigint;
  /** AT_HWCAP and AT_HWCAP2 of Linux arm64 for the features of this engine, HWCAP_CPUID included (armu_engine_hwcaps); a later word of the report is a member more. */
  hwcaps(): { hwcap: bigint; hwcap2: bigint };
  /** armu_mem_map_direct, with host memory the engine borrows from the module's memory until `free`. */
  mapDirect(lo: Int, size: Int, protection: { read?: boolean; write?: boolean; execute?: boolean }): void;
  /**
   * armu_mem_region_set_exec: in a direct region mapped without `execute`, the pages of [addr, addr + size) become executable (`exec` true) or not
   * executable again; a fetch anywhere else in the region is a fault of kind `fetch` with `protection`.
   */
  regionSetExec(addr: Int, size: Int, exec: boolean): void;
  /** armu_mem_map with zeroed pages that the engine owns. */
  map(addr: Int, size: Int, protection: { read?: boolean; write?: boolean; execute?: boolean }): void;
  /** armu_mem_unmap. */
  unmap(addr: Int, size: Int): void;
  /** armu_mem_protect. */
  protect(addr: Int, size: Int, protection: { read?: boolean; write?: boolean; execute?: boolean }): void;
  /** armu_mem_read: a copy. Throws an ArmuserError with code ERR_ARMUSER_UNMAPPED and transfers nothing if a byte is unmapped. */
  read(addr: Int, n: number): Uint8Array;
  /** armu_mem_write, which also invalidates the code it overlaps. */
  write(addr: Int, bytes: Uint8Array): void;
  /** armu_code_invalidate. */
  codeInvalidate(addr: Int, size: Int): void;
  /** The bytes the engine holds for decoded code now (armu_code_cache_bytes). */
  readonly codeCacheBytes: number;
  /** armu_engine_set_breakpoints: replaces the set; the empty list clears it. */
  setBreakpoints(addrs: Int[]): void;
  /** armu_engine_set_hostcall_region. */
  setHostcallRegion(lo: Int, size: Int): void;
  /** armu_cpu_new. */
  newCpu(): Cpu;
  /** Frees the cpus that are left, the engine and the memory of its direct region. */
  free(): void;
}

/** One guest thread (armu_cpu). */
export interface Cpu {
  /** The state, read and written in place between runs. */
  readonly state: CpuState;
  /**
   * armu_cpu_run: runs until an event. `budget` 0 or none is no limit; `exact`, `blockEvents` and `trapSysreg` are ARMU_RUN_EXACT, ARMU_RUN_BLOCK_EVENTS and
   * ARMU_RUN_TRAP_SYSREG (ARMU_RUN_MEM_HOOK needs a C callback linked into the module: it has no form here). Throws an ArmuserError with code ERR_ARMUSER_BUSY
   * for a cpu that runs, and ERR_ARMUSER_NOMEM when the allocator has no memory for the decoded code of the pc: no event of the guest, the state unchanged, and the same run
   * succeeds when memory is there again.
   */
  run(options?: { budget?: Int; exact?: boolean; blockEvents?: boolean; trapSysreg?: boolean }): CoreEvent;
  /** armu_cpu_request_stop. */
  requestStop(): void;
  /** armu_cpu_clear_exclusive. */
  clearExclusive(): void;
  /** armu_sysreg_read: `enc` is bits 20:5 of the MRS word. */
  sysregRead(enc: number): bigint;
  /** armu_sysreg_write. */
  sysregWrite(enc: number, value: Int): void;
  /** armu_event_text: the instruction class or register of the last fault. The text is for people and may change in any release. */
  eventText(): string;
  /** armu_cpu_free. The `state` of a freed cpu is dead: every read and write of it throws an ArmuserError with code ERR_ARMUSER_STATE, since its block may be another cpu's by then. */
  free(): void;
}

/** armu_cpu_state: 1024 bytes with the layout of cpu.h. A write takes effect at the next `run`. After the cpu is freed (or its engine) every access throws. */
export interface CpuState {
  /** X0..X30: any other `n` is a RangeError, as it is for `setX`. */
  x(n: number): bigint;
  setX(n: number, value: Int): void;
  sp: bigint;
  pc: bigint;
  tpidrEl0: bigint;
  tpidrroEl0: bigint;
  pstate: number;
  fpcr: number;
  fpsr: number;
  /** V0..V31 as 16 little-endian bytes: a copy. Any other `n`, or another length for `setV`, is a RangeError. */
  v(n: number): Uint8Array;
  setV(n: number, bytes: Uint8Array): void;
  /** All 1024 bytes, as a copy; restore the whole of them, so that fields added later travel with old callers. */
  save(): Uint8Array;
  restore(bytes: Uint8Array): void;
}

// What the module exports: functions of the C API, by name.
// A pointer into the module's memory, or a size_t, as the module hands it over and takes it: a Number of wasm32, a BigInt of wasm64.
type Pointer = number | bigint;
// A handle of the C API as a method passes it: null once the object is freed.
type Handle = Pointer | null;
// What the module exports that this file calls, with the prototypes of cpu.h and mem.h: an int32_t or uint32_t is a Number, a uint64_t a BigInt.
interface Exports {
  memory: WebAssembly.Memory;
  armu_version(): number;
  armu_strerror(err: number): Pointer;
  armu_feature_words(): Pointer;
  armu_feature_count(): number;
  armu_feature_name(k: number): Pointer;
  armu_feature_mask(k: number, set: Pointer, words: Pointer): number;
  armu_feature_requires(k: number, set: Pointer, words: Pointer): number;
  armu_features_default(set: Pointer, words: Pointer): number;
  armu_features_base(set: Pointer, words: Pointer): number;
  armu_level_count(): number;
  armu_level_name(k: number): Pointer;
  armu_level_features(level: Pointer, set: Pointer, words: Pointer, missing: Pointer): number;
  armu_level_missing(level: Pointer, i: number): Pointer;
  armu_engine_new(cfg: Pointer, out: Pointer): number;
  armu_engine_free(e: Handle): void;
  armu_engine_features(e: Handle, set: Pointer, words: Pointer): number;
  armu_engine_hwcaps(e: Handle, words: Pointer, n: Pointer): number;
  armu_engine_set_breakpoints(e: Handle, addrs: Pointer, n: Pointer): number;
  armu_engine_set_hostcall_region(e: Handle, lo: bigint, size: bigint): number;
  armu_mem_map_direct(e: Handle, lo: bigint, size: bigint, host: Pointer, prot: number): number;
  armu_mem_region_set_exec(e: Handle, addr: bigint, size: bigint, exec: number): number;
  armu_mem_map(e: Handle, addr: bigint, size: bigint, prot: number, host: Pointer): number;
  armu_mem_unmap(e: Handle, addr: bigint, size: bigint): number;
  armu_mem_protect(e: Handle, addr: bigint, size: bigint, prot: number): number;
  armu_mem_read(e: Handle, addr: bigint, buf: Pointer, n: Pointer): number;
  armu_mem_write(e: Handle, addr: bigint, buf: Pointer, n: Pointer): number;
  armu_code_invalidate(e: Handle, addr: bigint, size: bigint): number;
  armu_code_cache_bytes(e: Handle): bigint;
  armu_cpu_new(e: Handle, out: Pointer): number;
  armu_cpu_free(c: Handle): void;
  armu_cpu_state_ptr(c: Handle): Pointer;
  armu_cpu_run(c: Handle, budget: bigint, flags: number, ev: Pointer): number;
  armu_cpu_request_stop(c: Handle): void;
  armu_cpu_clear_exclusive(c: Handle): void;
  armu_sysreg_read(c: Handle, enc: number, val: Pointer): number;
  armu_sysreg_write(c: Handle, enc: number, val: bigint): number;
  armu_event_text(c: Handle, buf: Pointer, n: Pointer): Pointer;
}
interface Allocator { calloc(a: Pointer, b: Pointer): Pointer; free(ptr: Pointer): void; attach(m: WebAssembly.Memory): void }

// ARMU_PROT_* of a protection object. A member mem.h has no bit for is refused, as the header refuses a bit it does not list: the room of a later one.
const PROT_BITS: Record<string, number> = { read: 1, write: 2, execute: 4 };
function protBits(protection: object): number {
  if (protection === null || typeof protection !== 'object') throw new TypeError('a protection is an object { read, write, execute }');
  let bits = 0;
  for (const [name, on] of Object.entries(protection)) {
    if (!Object.hasOwn(PROT_BITS, name)) throw new TypeError(`a protection has no member ${name}`);
    if (on !== undefined && typeof on !== 'boolean') throw new TypeError(`${name} of a protection is true or false`);
    if (on) bits |= PROT_BITS[name];
  }
  return bits;
}
// The ARMU_ERR_* codes of cpu.h that a call here can return, and the code of the error each one throws. ARMU_ERR_ARG is the caller's misuse, and a RangeError.
const ARMU_ERR_ARG = -4097, ARMU_ERR_NOMEM = -4099;
const CODES: Record<number, ArmuserErrorCode> = { [-4099]: 'ERR_ARMUSER_NOMEM', [-4100]: 'ERR_ARMUSER_BUSY', [-4101]: 'ERR_ARMUSER_UNIMPL', [-4102]: 'ERR_ARMUSER_UNMAPPED', [-4105]: 'ERR_ARMUSER_STATE' };
// ARMU_FAULT_*: the kind of a fault is the code under ARMU_FAULT_KIND_MASK, and ARMU_FAULT_PROT is a modifier.
const FAULT_KINDS = [undefined, 'fetch', 'read', 'write', 'undefined', 'sysreg', 'brk', 'align'];
const FAULT_KIND_MASK = 0xff, FAULT_PROT = 0x100;
const EVENT_SIZE = 64, PAGE = 4096;
// A pointer or a size that comes out of the module, as a Number: a wasm32 module hands an i32 over signed, so an address at or above 2 GiB arrives negative.
const address = (v: Pointer): number => (typeof v === 'bigint' ? Number(v) : v >>> 0);

/**
 * A failure of a call that is not a bad argument. `code` is the contract (a program tests it, never `instanceof`, since `@armuser/linux` has a class of its own);
 * `message` is for people, the text of armu_strerror or of the loader, and may change in any release.
 */
export class ArmuserError extends Error {
  override readonly name: 'ArmuserError';
  readonly code: ArmuserErrorCode | (string & {});
  constructor(code: string, message: string, options?: ErrorOptions) {
    super(message, options);
    this.name = 'ArmuserError';
    this.code = code;
  }
}

// calloc and free over the memory of the module, which grows when the blocks run out. Blocks are 16-byte aligned and sized in multiples of 16; a freed block
// goes to the list of its size and is zeroed when it is handed out again. A request that cannot be met is NULL, which the core reports as ARMU_ERR_NOMEM.
function allocator(): Allocator {
  let memory!: WebAssembly.Memory, top = 0;
  const sizes = new Map<number, number>(), free = new Map<number, number[]>();
  const calloc = (a: Pointer, b: Pointer): Pointer => {
    const wide = typeof a === 'bigint';
    // a size_t of wasm32 arrives as a signed i32: read it as unsigned
    const want = wide ? Number(a) * Number(b) : ((a as number) >>> 0) * ((b as number) >>> 0);
    const size = Math.max(16, Math.ceil(want / 16) * 16);
    const null_ = wide ? 0n : 0;
    if (!Number.isSafeInteger(size)) return null_;
    let p = free.get(size)?.pop();
    if (p !== undefined) {
      new Uint8Array(memory.buffer, p, size).fill(0);
    } else {
      if (top === 0) top = memory.buffer.byteLength;
      p = top;
      const need = p + size - memory.buffer.byteLength;
      if (need > 0) {
        try { memory.grow((wide ? BigInt(Math.ceil(need / 65536)) : Math.ceil(need / 65536)) as number); } catch { return null_; }
      }
      top += size;
      sizes.set(p, size);
    }
    return wide ? BigInt(p) : p;
  };
  const release = (ptr: Pointer): void => {
    const p = typeof ptr === 'bigint' ? Number(ptr) : ptr >>> 0, size = sizes.get(p);
    if (size === undefined) return;   // NULL, or not ours
    if (!free.has(size)) free.set(size, []);
    free.get(size)!.push(p);
  };
  return { calloc, free: release, attach: (m: WebAssembly.Memory) => { memory = m; } };
}

/**
 * The core alone: the instruction-level API of include/armuser/cpu.h and include/armuser/mem.h over `armuser_core.wasm`, for an embedder that does not want
 * the Linux layer. The headers (https://github.com/ryo-rm/armuser/blob/main/include/armuser/cpu.h and mem.h) say more of what each call does; this file gives the JavaScript forms. A guest address, a size and a budget are
 * `bigint | number` in arguments and `bigint` in results; a call that the header says returns a negative code throws instead: a RangeError for a bad argument
 * (ARMU_ERR_ARG), an ArmuserError for the other codes. A feature set is a `bigint`, the 64-bit words of the header from the lowest.
 * An object a call returns gains members in a later release, and an options object gains optional members; `Core`, `Engine`, `Cpu` and `CpuState` are received, never implemented or subclassed.
 *
 * Loads the core. The module imports only calloc and free, which the loader provides over the module's own memory: calloc(n, size) returns n * size zeroed bytes aligned to 8, or 0 when memory is short or the product overflows; free(0) does nothing.
 * Before any other call, a module that does not export `armu_version`, or is of another major version than the loader's or older than it, is refused with an ArmuserError with code ERR_ARMUSER_MODULE.
 * A module that cannot be fetched or read is refused with the same code.
 * Not expressible here: armu_mem_set_hook and ARMU_RUN_MEM_HOOK (the callback is a C function linked into the module), the host pointer of armu_mem_map and
 * the `host` of armu_mem_map_direct beyond the memory the loader allocates (a pointer into the module's memory).
 */
// The decoder of the module is not reachable from here: only the engine and the cpu are.
export async function loadCore(options: { module: ModuleSource }): Promise<Core> {
  const { module } = options;
  let compiled: WebAssembly.Module;
  if (module instanceof WebAssembly.Module) compiled = module;
  else if (module instanceof ArrayBuffer || ArrayBuffer.isView(module)) compiled = await WebAssembly.compile(module as BufferSource);
  else {
    let response: Response;
    if (typeof module === 'string' || (typeof URL === 'function' && module instanceof URL)) {
      try { response = await fetch(module); }
      catch (error) { throw new ArmuserError('ERR_ARMUSER_MODULE', 'could not fetch the module', { cause: error }); }
    } else if (typeof (module as Response)?.arrayBuffer === 'function') response = module as Response;
    else throw new TypeError('module is bytes, a URL, a Response or a WebAssembly.Module');
    if (response.ok === false) throw new ArmuserError('ERR_ARMUSER_MODULE', `could not read the module: ${response.status}`);
    let bytes: ArrayBuffer;
    try { bytes = await response.arrayBuffer(); }
    catch (error) { throw new ArmuserError('ERR_ARMUSER_MODULE', 'could not read the module', { cause: error }); }
    compiled = await WebAssembly.compile(bytes);
  }
  const alloc = allocator();
  const x = (await WebAssembly.instantiate(compiled, { env: { calloc: alloc.calloc, free: alloc.free } })).exports as unknown as Exports;
  // Before any other call: a module of another release is not read as if it were this one's.
  if (typeof x.armu_version !== 'function') throw new ArmuserError('ERR_ARMUSER_MODULE', 'the module does not export armu_version: it is not a core of armuser');
  const refusal = moduleRefusal(x.armu_version() >>> 0, PACKAGE_VERSION);
  if (refusal !== null) throw new ArmuserError('ERR_ARMUSER_MODULE', refusal);
  alloc.attach(x.memory);
  return new CoreImpl(x, alloc);
}

class CoreImpl implements Core {
  x: Exports;
  alloc: Allocator;
  memory: WebAssembly.Memory;
  wide: boolean;
  big: (v: Pointer) => Pointer;
  version: { major: number; minor: number; patch: number };
  constructor(x: Exports, alloc: Allocator) {
    this.x = x;
    this.alloc = alloc;
    this.memory = x.memory;
    this.wide = typeof x.armu_strerror(0) === 'bigint';
    this.big = this.wide ? BigInt : Number;
    const v = x.armu_version();
    this.version = { major: v >>> 16, minor: (v >>> 8) & 255, patch: v & 255 };
  }
  dv(): DataView { return new DataView(this.memory.buffer); }
  bytes(ptr: Pointer, n: number): Uint8Array { return new Uint8Array(this.memory.buffer, address(ptr), n); }
  // A zeroed block of the module's memory. 0 if the memory could not grow, and for a size a wasm32 module cannot count: the allocator would read it modulo
  // 2^32 and hand back a small block for a large request.
  malloc(n: number): number {
    if (!this.wide && n > 0xffffffff) return 0;
    return Number(this.alloc.calloc(this.big(1), this.big(Math.max(1, n))));
  }
  release(ptr: Pointer): void { this.alloc.free(this.big(ptr)); }
  readPointer(at: number): Pointer { return this.wide ? this.dv().getBigUint64(at, true) : this.dv().getUint32(at, true); }
  cstring(ptr: Pointer): string {
    const heap = this.bytes(0, this.memory.buffer.byteLength);
    let end = address(ptr);
    while (heap[end] !== 0) end++;
    return new TextDecoder().decode(heap.subarray(address(ptr), end));
  }
  // Throws for a negative result of a function of the core: a RangeError for ARMU_ERR_ARG, an ArmuserError for the others.
  check(code: number): number {
    if (code >= 0) return code;
    const message = this.cstring(this.x.armu_strerror(code));
    if (code === ARMU_ERR_ARG) throw new RangeError(message);
    throw new ArmuserError(CODES[code] ?? 'ERR_ARMUSER_INTERNAL', message);
  }
  nomem(): ArmuserError {
    return new ArmuserError('ERR_ARMUSER_NOMEM', this.cstring(this.x.armu_strerror(ARMU_ERR_NOMEM)));
  }
  // A feature set is an array of 64-bit words, a bigint here: word i is bits 64 * i and up.
  get setWords(): number { return Number(this.x.armu_feature_words()); }
  readSet(at: number, words: number): bigint {
    let set = 0n;
    for (let i = words - 1; i >= 0; i--) set = (set << 64n) | this.dv().getBigUint64(at + 8 * i, true);
    return set;
  }
  // The set a function that fills a set (armu_features_default and its peers) gives, with the words of this module.
  setOf(fill: (out: Pointer, words: Pointer) => number): bigint {
    const words = this.setWords, out = this.malloc(8 * words);
    if (!out) throw this.nomem();
    try {
      this.check(fill(this.big(out), this.big(words)));
      return this.readSet(out, words);
    } finally {
      this.release(out);
    }
  }
  // The feature table of the core (armu_feature_name, armu_feature_mask, armu_feature_requires), in table order. mask is the feature's bit in a set of features.
  features(): Feature[] {
    const list: Feature[] = [];
    for (let k = 0; k < this.x.armu_feature_count(); k++) {
      list.push({
        name: this.cstring(this.x.armu_feature_name(k)),
        mask: this.setOf((out, words) => this.x.armu_feature_mask(k, out, words)),
        requires: this.setOf((out, words) => this.x.armu_feature_requires(k, out, words)),
      });
    }
    return list;
  }
  // The set of every feature the core reports (armu_features_default), and the set no engine is without (armu_features_base).
  get defaultFeatures(): bigint { return this.setOf((out, words) => this.x.armu_features_default(out, words)); }
  get baseFeatures(): bigint { return this.setOf((out, words) => this.x.armu_features_base(out, words)); }
  // The levels of the Arm architecture by name (armu_level_count, armu_level_name): "v8.0" ... "v9.5".
  levels(): string[] {
    const list: string[] = [];
    for (let k = 0; k < this.x.armu_level_count(); k++) list.push(this.cstring(this.x.armu_level_name(k)));
    return list;
  }
  // The set of a level and the names of what it makes mandatory that the core lacks (armu_level_features, armu_level_missing). An unknown name is a RangeError.
  level(name: string): { features: bigint; missing: string[] } {
    const text = new TextEncoder().encode(String(name));
    if (text.includes(0)) throw new RangeError('a level name has no NUL');
    const words = this.setWords;
    const at = this.malloc(text.length + 8 + 8 * words + 8);
    if (!at) throw this.nomem();
    try {
      this.bytes(at, text.length).set(text);   // the block is zeroed: the name ends with its NUL
      const out = at + ((text.length + 8) & ~7), counted = out + 8 * words;
      this.check(this.x.armu_level_features(this.big(at), this.big(out), this.big(words), this.big(counted)));
      const missing: string[] = [];
      for (let i = 0, n = this.dv().getUint32(counted, true); i < n; i++) missing.push(this.cstring(this.x.armu_level_missing(this.big(at), i)));
      return { features: this.readSet(out, words), missing };
    } finally {
      this.release(at);
    }
  }
  // A new engine: one guest address space with its code cache. features is a set (a BigInt: the OR of masks) or a list of names; without it, or with 0n,
  // the engine has every feature the core reports. codeChunkInsns is armu_config.code_chunk_insns: 0, or the instructions of a chunk of decoded code.
  newEngine({ features = 0n, codeChunkInsns = 0 }: { features?: bigint | string[]; codeChunkInsns?: number } = {}): Engine {
    if (!Number.isInteger(codeChunkInsns) || codeChunkInsns < 0 || codeChunkInsns > 0xffffffff) throw new RangeError('codeChunkInsns must be an unsigned 32-bit integer');
    let set = features as bigint;
    if (Array.isArray(features)) {
      const ids = new Map(this.features().map((f) => [f.name, f.mask]));
      set = 0n;
      for (const name of features) {
        if (!ids.has(name)) throw new ArmuserError('ERR_ARMUSER_UNIMPL', `the core has no feature ${name}`);
        set |= ids.get(name)!;
      }
      if (set === 0n) throw new RangeError('a list of features must name at least the base features');
    }
    // armu_config: size, code_chunk_insns, the pointer to the words of the set, their count, reserved; the pointer is as wide as the module's.
    const P = this.wide ? 8 : 4;
    const words = set === 0n ? 0 : Math.max(1, Math.ceil(set.toString(2).length / 64));
    const cfg = this.malloc(16 + P), out = this.malloc(8), at = words === 0 ? 0 : this.malloc(8 * words);
    try {
      if (!cfg || !out || (words !== 0 && !at)) throw this.nomem();
      const v = this.dv();
      v.setUint32(cfg, 16 + P, true);
      v.setUint32(cfg + 4, codeChunkInsns, true);
      for (let i = 0; i < words; i++) v.setBigUint64(at + 8 * i, BigInt.asUintN(64, set >> BigInt(64 * i)), true);
      if (this.wide) v.setBigUint64(cfg + 8, BigInt(at), true);
      else v.setUint32(cfg + 8, at, true);
      v.setUint32(cfg + 8 + P, words, true);
      this.check(this.x.armu_engine_new(this.big(cfg), this.big(out)));
      return new EngineImpl(this, this.readPointer(out));
    } finally {
      this.release(cfg);
      this.release(out);
      if (at) this.release(at);
    }
  }
}

const u64 = (n: Int): bigint => BigInt.asUintN(64, BigInt(n));

class EngineImpl implements Engine {
  core: CoreImpl;
  ptr: Pointer | null;
  cpus: Set<CpuImpl>;
  blocks: number[];
  constructor(core: CoreImpl, ptr: Pointer) {
    this.core = core;
    this.ptr = ptr;
    this.cpus = new Set();
    this.blocks = [];   // host memory of the direct region, which the engine borrows until it is freed
  }
  // The set of the features of this engine (armu_engine_features).
  get features(): bigint { return this.core.setOf((out, words) => this.core.x.armu_engine_features(this.ptr, out, words)); }
  // AT_HWCAP and AT_HWCAP2 of Linux arm64 for the features of this engine (armu_engine_hwcaps): the first two words of the report.
  hwcaps(): { hwcap: bigint; hwcap2: bigint } {
    const { core } = this;
    const out = core.malloc(16);
    if (!out) throw core.nomem();
    try {
      core.check(core.x.armu_engine_hwcaps(this.ptr, core.big(out), core.big(2)));
      return { hwcap: core.dv().getBigUint64(out, true), hwcap2: core.dv().getBigUint64(out + 8, true) };
    } finally {
      core.release(out);
    }
  }
  // The direct region [lo, lo + size): the fast path of the core. Its host memory is a block of the module's memory that this engine keeps until free().
  mapDirect(lo: Int, size: Int, protection: { read?: boolean; write?: boolean; execute?: boolean }): void {
    const prot = protBits(protection);
    const { core } = this;
    const s = Number(size);
    const block = core.malloc(s + PAGE);
    if (!block) throw core.nomem();
    const host = Math.ceil(block / PAGE) * PAGE;   // lo is a page multiple, and an atomic access needs the host address to agree with the guest address in its low bits (mem.h)
    try {
      core.check(core.x.armu_mem_map_direct(this.ptr, u64(lo), u64(size), core.big(host), prot));
    } catch (e) {
      core.release(block);
      throw e;
    }
    this.blocks.push(block);
  }
  // The pages [addr, addr + size) of a direct region mapped without `execute` become executable (exec true) or not executable again (armu_mem_region_set_exec).
  regionSetExec(addr: Int, size: Int, exec: boolean): void { this.core.check(this.core.x.armu_mem_region_set_exec(this.ptr, u64(addr), u64(size), exec ? 1 : 0)); }
  // 4 KiB pages at any address, zeroed and owned by the engine. (A page that borrows host memory has no form here: its host pointer is a pointer into the module.)
  map(addr: Int, size: Int, protection: { read?: boolean; write?: boolean; execute?: boolean }): void { const prot = protBits(protection); this.core.check(this.core.x.armu_mem_map(this.ptr, u64(addr), u64(size), prot, this.core.big(0))); }
  unmap(addr: Int, size: Int): void { this.core.check(this.core.x.armu_mem_unmap(this.ptr, u64(addr), u64(size))); }
  protect(addr: Int, size: Int, protection: { read?: boolean; write?: boolean; execute?: boolean }): void { const prot = protBits(protection); this.core.check(this.core.x.armu_mem_protect(this.ptr, u64(addr), u64(size), prot)); }
  // Host access: ignores the protection of the pages, and fails with UNMAPPED, transferring nothing, if a byte is unmapped.
  read(addr: Int, n: number): Uint8Array {
    const { core } = this;
    const buf = core.malloc(n);
    if (!buf) throw core.nomem();
    try {
      core.check(core.x.armu_mem_read(this.ptr, u64(addr), core.big(buf), core.big(n)));
      return core.bytes(buf, n).slice();
    } finally {
      core.release(buf);
    }
  }
  write(addr: Int, bytes: Uint8Array): void {
    const { core } = this;
    // Allocating the transfer buffer can grow the module and detach an input view of its memory.
    if (bytes.buffer === core.memory.buffer) bytes = new Uint8Array(bytes);
    const buf = core.malloc(bytes.length);
    if (!buf) throw core.nomem();
    try {
      core.bytes(buf, bytes.length).set(bytes);
      core.check(core.x.armu_mem_write(this.ptr, u64(addr), core.big(buf), core.big(bytes.length)));
    } finally {
      core.release(buf);
    }
  }
  codeInvalidate(addr: Int, size: Int): void { this.core.check(this.core.x.armu_code_invalidate(this.ptr, u64(addr), u64(size))); }
  get codeCacheBytes(): number { return Number(this.core.x.armu_code_cache_bytes(this.ptr)); }
  // The addresses at which a run stops with a BREAKPOINT event before the fetch; the empty list clears them.
  setBreakpoints(addrs: Int[]): void {
    const { core } = this;
    const buf = core.malloc(addrs.length * 8);
    if (!buf) throw core.nomem();
    try {
      const v = core.dv();
      addrs.forEach((a, i) => v.setBigUint64(buf + i * 8, u64(a), true));
      core.check(core.x.armu_engine_set_breakpoints(this.ptr, core.big(buf), core.big(addrs.length)));
    } finally {
      core.release(buf);
    }
  }
  setHostcallRegion(lo: Int, size: Int): void { this.core.check(this.core.x.armu_engine_set_hostcall_region(this.ptr, u64(lo), u64(size))); }
  newCpu(): Cpu {
    const { core } = this;
    const out = core.malloc(8);
    if (!out) throw core.nomem();
    try {
      core.check(core.x.armu_cpu_new(this.ptr, core.big(out)));
      const cpu = new CpuImpl(this, core.readPointer(out));
      this.cpus.add(cpu);
      return cpu;
    } finally {
      core.release(out);
    }
  }
  // Frees the cpus that are left, then the engine, then the host memory of the direct region.
  free(): void {
    if (this.ptr === null) return;
    for (const cpu of this.cpus) cpu.free();
    this.core.x.armu_engine_free(this.ptr);
    for (const block of this.blocks) this.core.release(block);
    this.ptr = null;
    this.blocks = [];
  }
}

class CpuImpl implements Cpu {
  core: CoreImpl;
  #engine: EngineImpl | null;
  ptr: Pointer | null;
  event: number;
  stateAt: number;
  state: CpuStateImpl;
  constructor(engine: EngineImpl, ptr: Pointer) {
    const { core } = engine;
    this.core = core;
    this.#engine = engine;
    this.ptr = ptr;
    this.event = core.malloc(EVENT_SIZE);
    if (!this.event) {
      core.x.armu_cpu_free(ptr);
      throw core.nomem();
    }
    this.stateAt = address(core.x.armu_cpu_state_ptr(ptr));
    // The state is a view of the cpu's block: once the cpu is freed the block belongs to whatever the allocator hands it to next, so every access then throws.
    this.state = new CpuStateImpl(() => core.dv(), this.stateAt, () => new ArmuserError('ERR_ARMUSER_STATE', 'the cpu of this state was freed'));
  }
  // Runs until an event (armu_cpu_run): budget is a number of instructions (0 or none = no limit), and exact, blockEvents and trapSysreg are the run flags of cpu.h.
  // The event has the members that cpu.h gives its kind.
  run({ budget = 0n, exact = false, blockEvents = false, trapSysreg = false }: { budget?: Int; exact?: boolean; blockEvents?: boolean; trapSysreg?: boolean } = {}): CoreEvent {
    const { core } = this;
    const flags = (exact ? 1 : 0) | (blockEvents ? 2 : 0) | (trapSysreg ? 4 : 0);
    core.check(core.x.armu_cpu_run(this.ptr, u64(budget), flags, core.big(this.event)));
    const v = core.dv();
    const kind = v.getUint32(this.event, true), code = v.getUint32(this.event + 4, true), addr = v.getBigUint64(this.event + 8, true);
    const insn = v.getUint32(this.event + 16, true), size = v.getUint32(this.event + 20, true);
    switch (kind) {
      case 1: return { kind: 'yield', reason: code === 1 ? 'budget' : 'stop-request' };
      case 2: return { kind: 'syscall', imm: code };
      case 3: return { kind: 'hostcall', addr };
      case 4: return { kind: 'fault', fault: FAULT_KINDS[code & FAULT_KIND_MASK] ?? 'unknown', protection: (code & FAULT_PROT) !== 0, addr, size, insn };
      case 5: return { kind: 'breakpoint', addr };
      case 6: return { kind: 'block', addr, size };
      case 7: return { kind: 'no-frame', access: FAULT_KINDS[code & FAULT_KIND_MASK] ?? 'unknown', addr, size, insn };
      default: throw new ArmuserError('ERR_ARMUSER_INTERNAL', `an event of kind ${kind}`);
    }
  }
  requestStop(): void { this.core.x.armu_cpu_request_stop(this.ptr); }
  clearExclusive(): void { this.core.x.armu_cpu_clear_exclusive(this.ptr); }
  sysregRead(enc: number): bigint {
    const { core } = this;
    const out = core.malloc(8);
    if (!out) throw core.nomem();
    try {
      core.check(core.x.armu_sysreg_read(this.ptr, enc, core.big(out)));
      return core.dv().getBigUint64(out, true);
    } finally {
      core.release(out);
    }
  }
  sysregWrite(enc: number, value: Int): void { this.core.check(this.core.x.armu_sysreg_write(this.ptr, enc, u64(value))); }
  // The name of the last fault: the instruction class or the register.
  eventText(): string {
    const { core } = this;
    let size = 256;
    for (;;) {
      const buf = core.malloc(size);
      if (!buf) throw core.nomem();
      try {
        const full = address(core.x.armu_event_text(this.ptr, core.big(buf), core.big(size)));
        if (full < size) return new TextDecoder().decode(core.bytes(buf, full));
        size = full + 1;
      } finally {
        core.release(buf);
      }
    }
  }
  free(): void {
    if (this.#engine === null) return;
    this.core.x.armu_cpu_free(this.ptr);
    this.core.release(this.event);
    this.state.kill();
    this.ptr = null;
    this.#engine.cpus.delete(this);
    this.#engine = null;
  }
}
