// @armuser/linux/ffi: functions of an AArch64 Linux shared library, called from JavaScript. The library runs in a process of the Linux layer, loaded by the
// guest's own dynamic linker: the process is the stand-in program of the package (src/ffi/stand_in.c, shipped as @armuser/linux/armuser_ffi_musl.elf), which
// hands over dlopen, dlsym, dlclose, dlerror, malloc and free of its C library and then waits in a host call (include/armuser/linux.h, "Host calls").
// A call is the AAPCS64 registers written on that thread and a return address in the hostcall region; a callback is an address of the region.
// This file uses the loader (armuser.ts) through what it exports, and no Node API and no DOM API. The declarations and the contract of each name
// are the doc comments of its exports.
//
// A call is synchronous JavaScript, so a call that is not `async` works only where the guest need not wait for the embedder: on a host that
// reads its files at once and sleeps inside a step (the memory host does, in virtual time).
import { isElf32 } from './elf32.js';
import { start as startSession, restore as restoreSession, HOSTCALL_REGION_LO, ArmuserError } from './armuser.js';
import { sparse } from './snapshot.js';
import type { DriveHooks, Host, HostcallEvent, LoadOptions, MemoryReport, Outcome, PtyMaster, Session, StartOptions as SessionOptions, SnapshotOptions, SparseSnapshot } from './armuser.js';

/**
 * A type of a parameter or a result, and the JavaScript value it is.
 *   'i8' 'u8' 'i16' 'u16' 'i32' 'u32'   a Number; an argument is cut to the width
 *   'i64' 'u64'                         a BigInt; an argument may be a Number
 *   'isize' 'usize' 'pointer'           a Number, exact below 2^53 (an address always is; SIZE_MAX reads as 2^64); an argument may be a BigInt.
 *                                       A pointer is an address of the guest, 0 for NULL
 *   'f32' 'f64'                         a Number
 *   'bool'                              a boolean
 *   'void'                              a result only: undefined
 *   { struct: [...] }                   a structure by value, as its bytes in the layout of C (a Uint8Array as a result; any buffer of that length
 *                                       as an argument). Taken only where AAPCS64 passes one or two words of integers: at most 16 bytes, no
 *                                       floating-point member, no structure inside. Any other is refused when the function is defined: pass a pointer.
 */
export type Type = 'i8' | 'u8' | 'i16' | 'u16' | 'i32' | 'u32' | 'i64' | 'u64' | 'isize' | 'usize' | 'pointer' | 'f32' | 'f64' | 'bool' | 'void' | { struct: Exclude<Type, 'void' | object>[] };

/** The signature of a function of the guest or of a callback. A variadic function is defined with the parameters of the call it is defined for. */
export interface Definition {
  parameters: Type[];
  /** Default 'void'. */
  result?: Type;
  /**
   * For a function of the guest: it returns a promise and may wait (for a deadline, for the host, for a thread that waits). Without it the call
   * is synchronous and a guest that would have to wait ends (GuestEnded). One async call is in progress at a time: until its promise settles,
   * every other call of the guest throws an ArmuserError (ERR_ARMUSER_BUSY). A callback has no async form: the guest waits for its result.
   */
  async?: boolean;
}
export type Value = number | bigint | boolean | Uint8Array | ArrayBuffer | ArrayBufferView | undefined;
export type GuestFunction = (...args: Value[]) => any;

/** A JavaScript function that the guest calls as a C function. */
export interface Callback extends Disposable {
  /** The function pointer to hand to the guest: an address of the hostcall region. */
  readonly pointer: number;
  /** Releases the address, which a later callback may get. A call of the guest to an address with no open callback ends the guest. */
  close(): void;
  /** Calls `close()` at scope exit. */
  [Symbol.dispose](): void;
}

/** A shared library, loaded by the guest's dynamic linker. */
export interface Library extends Disposable {
  /** The path it was opened with, null for the program itself. */
  readonly path: string | null;
  /** The handle dlopen returned. */
  readonly handle: number;
  /** The functions defined at dlopen, by name. */
  readonly symbols: Record<string, GuestFunction>;
  /** dlsym: the address of a function or a variable, 0 when the library and its dependencies have no such symbol. */
  dlsym(name: string): number;
  /** The function of that name; throws when the library has none. */
  function(name: string, definition: Definition): GuestFunction;
  /** dlclose. */
  close(): void;
  /** Calls `close()` at scope exit. */
  [Symbol.dispose](): void;
}

/**
 * Memory of the guest by address. Every access is a copy and costs one call into the module whatever its size, so a structure or an array is read
 * and written whole (read, readArray, write) and taken apart in JavaScript. An address that is not mapped throws an ArmuserError (ERR_ARMUSER_UNMAPPED) that names it.
 */
export interface GuestMemory {
  /** malloc of the guest's C library; throws a RangeError when it returns NULL for a size above 0. */
  malloc(byteLength: number): number;
  free(pointer: number): void;
  /** The text as UTF-8 with a NUL, in memory of malloc: free it. */
  strdup(text: string): number;
  /** A copy of byteLength bytes. */
  read(address: number, byteLength: number): Uint8Array;
  /** A new typed array of length elements, copied in one call. */
  readArray<T extends ArrayBufferView>(Type: new (length: number) => T, address: number, length: number): T;
  /** Copies the bytes of a buffer or of a view into the guest. */
  write(address: number, source: ArrayBuffer | ArrayBufferView): void;
  /** The NUL-terminated string at address, decoded as UTF-8; getCStringBytes is its bytes. */
  getCString(address: number): string;
  getCStringBytes(address: number): Uint8Array;
  /** A pointer or a size of 8 bytes as a Number. */
  getPointer(address: number): number;
  setPointer(address: number, value: number | bigint): void;
  /** The scalars of DataView, little-endian, at an address. */
  getInt8(address: number): number;
  getUint8(address: number): number;
  getInt16(address: number): number;
  getUint16(address: number): number;
  getInt32(address: number): number;
  getUint32(address: number): number;
  getFloat32(address: number): number;
  getFloat64(address: number): number;
  getBigInt64(address: number): bigint;
  getBigUint64(address: number): bigint;
  setInt8(address: number, value: number): void;
  setUint8(address: number, value: number): void;
  setInt16(address: number, value: number): void;
  setUint16(address: number, value: number): void;
  setInt32(address: number, value: number): void;
  setUint32(address: number, value: number): void;
  setFloat32(address: number, value: number): void;
  setFloat64(address: number, value: number): void;
  setBigInt64(address: number, value: bigint): void;
  setBigUint64(address: number, value: bigint): void;
}

/** What snapshot() returns and restore() takes: the snapshot of the session and what the guest process keeps beside it. Plain data. */
export interface GuestSnapshot {
  format: typeof SNAPSHOT_FORMAT;
  session: SparseSnapshot;
  guest: { pid: number; tid: number; table: number[]; errnoAt: number; libraries: [path: string, handle: number][]; nextSlot: number; freeSlots: number[]; held: boolean };
}

/**
 * The process of the guest that holds the libraries.
 *
 * Threads. The thread of the stand-in program (tid) runs every call the embedder starts. Threads that a library starts run in step() and in the
 * steps of a call in progress, and at no other time: between two calls nothing of the guest runs. In a call they get turns when its thread gives its
 * own up (sched_yield, a wait, a join) and not while it computes, except that a call first runs to its end the turn of another thread that the
 * budget of the last step() cut short. A callback is answered whatever thread calls it, and a function called from inside a callback runs on the
 * thread that called the callback.
 *
 * Errors. A fault, an exit, a signal that ends the process, a synchronous call that would have to wait, a call past the budget and an exception
 * thrown by a callback (the caller gets that exception itself) end the guest: `ended` is set and every later call throws it. A refused argument,
 * a failed dlopen and a missing symbol throw and leave the guest usable.
 */
export interface GuestProcess extends Disposable {
  /** The controlling terminal installed by stdioPty, or null. */
  readonly ptyMaster: PtyMaster | null;
  readonly pid: number;
  /** The thread that runs the calls. */
  readonly tid: number;
  readonly memory: GuestMemory;
  /** Null, or why the guest cannot be called any more. */
  readonly ended: GuestEnded | null;
  /** close() was called: every later call throws an ArmuserError (ERR_ARMUSER_STATE). */
  readonly closed: boolean;
  /** errno of the thread that runs the calls, as the last call left it. */
  errno: number;
  /** The calls of guest functions in progress: 0 outside every call, 1 in a callback of a function the embedder called, and so on. */
  readonly callDepth: number;
  /** Inside a callback: the thread of the guest that called it. 0 outside. */
  readonly callingTid: number;
  /**
   * dlopen with RTLD_NOW, and RTLD_GLOBAL with `global` (the symbols of the library then resolve references of libraries loaded later). The path
   * is one of the root, or a name for the dynamic linker to search; null is the program itself, whose symbols are those of the C library. The
   * dependencies, the thread-local storage, the constructors and the indirect functions of the library are the dynamic linker's. `symbols`
   * defines functions at once. Throws with the text of dlerror. After restore(), a path the snapshot holds is answered from it, without the file.
   */
  dlopen(path: string | null, symbols?: Record<string, Definition>, options?: { global?: boolean }): Library;
  /** The function at an address of the guest: a symbol, or a function pointer the guest handed out. */
  function(pointer: number, definition: Definition): GuestFunction;
  /**
   * A function pointer for the guest that calls fn with the arguments of the definition and returns its result to the guest. It may be called
   * from inside any call, to any depth, and fn may call the guest. With `pointer` the callback is made at that address: the address of a
   * callback of a snapshot that the restored guest still holds.
   */
  callback(definition: Definition, fn: (...args: any[]) => Value | void, options?: { pointer?: number }): Callback;
  /**
   * Runs the other threads of the guest while no call is in progress, for at most `budget` charges (the budget of the loader's step; default
   * 2^24): 'yield' when the budget was used and a thread could run on, 'wait' when every thread waits. Callbacks of those threads are answered
   * inside.
   */
  step(budget?: number): 'yield' | 'wait';
  /** After 'wait': the nanoseconds to the earliest deadline of a waiting thread, or null when none has one. */
  timeoutNs(): number | null;
  /**
   * The guest as it is, with its libraries loaded and initialised, when no call is in progress; only the plain module has one. What it does not
   * hold is JavaScript: after restore() the embedder opens its libraries again by path (answered from the snapshot), defines its functions
   * again, and makes again, at its address, every callback whose address the guest still holds.
   */
  snapshot(options?: SnapshotOptions): GuestSnapshot;
  /** The memory report of the run (the loader's Session.memoryReport): what the memory of the guest is made of, for choosing memoryBytes. */
  memoryReport(): MemoryReport;
  /** Frees the session. */
  close(): void;
  /** Calls `close()` at scope exit. */
  [Symbol.dispose](): void;
}

export interface StartOptions extends LoadOptions {
  /** Replace the three standard streams with a controlling terminal. */
  stdioPty?: SessionOptions['stdioPty'];
  /** Inherited guest and host descriptor pairs. */
  fds?: SessionOptions['fds'];
  /** The stand-in program for the C library of the root: the bytes of @armuser/linux/armuser_ffi_musl.elf for a root with musl. */
  elf: Uint8Array;
  /** The files of the host are the root: the dynamic linker and the C library the stand-in names, and the libraries. */
  host: Host;
  /** Environment strings of the stand-in ("LD_LIBRARY_PATH=/opt/lib"). */
  env?: string[];
  /** Guest memory of each process, in bytes: as `memoryBytes` of the loader's `start`. */
  memoryBytes?: number;
  codeChunkInsns?: number;
  /** Ends the guest when the steps of one call of the embedder were charged this many (default: no limit). */
  budget?: number;
}


const REGION = HOSTCALL_REGION_LO, REGION_SIZE = 1 << 20;
const SLOT_BYTES = 16;                         // the distance of two addresses of the region that mean something here
const SLOT_PARK = 0, SLOT_RETURN = 1, SLOT_FIRST = 16, SLOTS = REGION_SIZE / SLOT_BYTES;
const RETURN_LO = (REGION + SLOT_RETURN * SLOT_BYTES) % 4294967296, RETURN_HI = Math.floor((REGION + SLOT_RETURN * SLOT_BYTES) / 4294967296);
const X30 = 240, SP = 248, PC = 256, V0 = 304; // offsets in armu_cpu_state (cpu.h)
const TWO32 = 4294967296;
const STEP = 1 << 30;                          // the budget of one step of a synchronous call: the call goes on until the guest returns
const SLICE = 1 << 24;                         // the budget of one step of an async call and of step(): between two the event loop runs
const CALL_COST = 1024;                        // ARMU_LINUX_CALL_COST
const RTLD_NOW = 2, RTLD_GLOBAL = 256;         // dlfcn.h of AArch64 Linux, musl and glibc alike
/** The name of the format of `GuestProcess.snapshot()`, for good: a restore of a snapshot of another kind (of `@armuser/linux` or `@armuser/node-api`) is refused at this name. */
export const SNAPSHOT_FORMAT = 'ffi-1';

/** The guest cannot be called any more: every later call throws this error. */
// `status` is the exit status of the process, `stop` what stopped the run (as the result of run() names them), `cause` the exception of a callback.
export class GuestEnded extends Error {
  /** The exit status, when the process exited during a call. */
  status: number | null;
  /** What stopped the run (a fault names its signal and address), as the message of the loader's stop outcome. */
  stop: string | null;
  /** @internal */
  constructor(message: string, { status = null, stop = null, cause }: { status?: number | null; stop?: string | null; cause?: unknown } = {}) {
    super(message, cause === undefined ? undefined : { cause });
    this.name = 'GuestEnded';
    this.status = status;
    this.stop = stop;
  }
}

// Types. The numbers order the cases of the two switches below.
const VOID = 0, BOOL = 1, I8 = 2, U8 = 3, I16 = 4, U16 = 5, I32 = 6, U32 = 7, I64 = 8, U64 = 9, ISIZE = 10, USIZE = 11, POINTER = 12, F32 = 13, F64 = 14, STRUCT = 15;
const KINDS: Record<string, number> = { void: VOID, bool: BOOL, i8: I8, u8: U8, i16: I16, u16: U16, i32: I32, u32: U32, i64: I64, u64: U64, isize: ISIZE, usize: USIZE, pointer: POINTER, f32: F32, f64: F64 };
const SIZES: number[] = [0, 1, 1, 1, 2, 2, 4, 4, 8, 8, 8, 8, 8, 4, 8];

// The kind and the size in bytes of a type. A structure by value is taken only where AAPCS64 passes it as one or two words of integers: at most
// 16 bytes, with no floating-point member (which may make it a homogeneous aggregate, passed in vector registers) and no structure inside. Anything
// else is refused here, by name, when the function is defined.
function typeOf(type: Type, what: string): { kind: number; size: number } {
  if (typeof type === 'string') {
    const kind = KINDS[type];
    if (kind === undefined) throw new TypeError(`${what}: '${type}' is no type (${Object.keys(KINDS).join(', ')}, or { struct: [...] })`);
    return { kind, size: SIZES[kind] };
  }
  if (type === null || typeof type !== 'object' || !Array.isArray(type.struct)) throw new TypeError(`${what}: a type is a name or { struct: [...] }`);
  let size = 0, align = 1;
  for (const member of type.struct) {
    if (typeof member !== 'string') throw new TypeError(`${what}: a struct with a struct inside is not passed by value here: pass a pointer to it`);
    const m = typeOf(member, what);
    if (m.kind === VOID) throw new TypeError(`${what}: void is no member of a struct`);
    if (m.kind === F32 || m.kind === F64) throw new TypeError(`${what}: a struct with a floating-point member is not passed by value here: pass a pointer to it`);
    size = Math.ceil(size / m.size) * m.size + m.size;
    align = Math.max(align, m.size);
  }
  size = Math.ceil(size / align) * align;
  if (size === 0) throw new TypeError(`${what}: an empty struct is not passed by value here`);
  if (size > 16) throw new TypeError(`${what}: a struct of ${size} bytes is not passed by value here (AAPCS64 passes more than 16 bytes by reference): pass a pointer to it`);
  return { kind: STRUCT, size };
}

interface Plan {
  count: number;
  kinds: Uint8Array;
  sizes: Uint8Array;
  at: Uint32Array;
  onStack: Uint8Array;
  words: boolean;
  result: number;
  resultSize: number;
  resultAt: number;
  stackBytes: number;
  stackArray: Uint8Array | null;
  stackView: DataView | null;
  what: string;
}
// Where AAPCS64 puts the arguments of a function with these parameters: for each, its kind, its size, and its offset in the registers
// (armu_cpu_state) or, with onStack, in the stack area of the call. An argument that finds no register of its class is on the stack, in slots of 8
// bytes in the order of the parameters; a structure is in registers whole or on the stack whole. A variadic function of AArch64 Linux takes its
// arguments the same way, so it is defined with the parameters of the call.
function compile(definition: Definition, what: string): Plan {
  if (definition === null || typeof definition !== 'object' || !Array.isArray(definition.parameters)) throw new TypeError(`${what}: a definition is { parameters: [...], result }`);
  const count = definition.parameters.length, kinds = new Uint8Array(count), sizes = new Uint8Array(count), at = new Uint32Array(count), onStack = new Uint8Array(count);
  let general = 0, vector = 0, stack = 0;
  definition.parameters.forEach((type, i) => {
    const t = typeOf(type, `${what}, parameter ${i}`), words = Math.ceil(t.size / 8);
    if (t.kind === VOID) throw new TypeError(`${what}, parameter ${i}: void is no parameter`);
    kinds[i] = t.kind;
    sizes[i] = t.size;
    if (t.kind === F32 || t.kind === F64) {
      if (vector < 8) { at[i] = V0 + 16 * vector++; return; }
    } else if (general + words <= 8) {
      at[i] = 8 * general;
      general += words;
      return;
    } else {
      general = 8;
    }
    onStack[i] = 1;
    at[i] = stack;
    stack += 8 * words;
  });
  const result = typeOf(definition.result ?? 'void', `${what}, result`);
  const stackBytes = Math.ceil(stack / 16) * 16, stackArray = stackBytes ? new Uint8Array(stackBytes) : null;
  // words: every parameter is a pointer or a size in a general register, which is read without looking at its kind.
  const words = stack === 0 && kinds.every((k) => k === POINTER || k === USIZE);
  return { count, kinds, sizes, at, onStack, words, result: result.kind, resultSize: result.size, resultAt: result.kind === F32 || result.kind === F64 ? V0 : 0,
    stackBytes, stackArray, stackView: stackArray && new DataView(stackArray.buffer), what };
}

const word = (v: DataView, at: number): number => v.getUint32(at + 4, true) * TWO32 + v.getUint32(at, true);
function setWord(v: DataView, at: number, value: number): void {
  v.setUint32(at, value >>> 0, true);
  v.setUint32(at + 4, Math.floor(value / TWO32) >>> 0, true);
}
function bad(what: string, i: number, kind: number): TypeError {
  const name = kind === STRUCT ? 'struct' : Object.keys(KINDS).find((k) => KINDS[k] === kind);
  return new TypeError(`${what}${i < 0 ? ', result' : `, argument ${i}`}: ${kind === STRUCT ? 'the bytes of the struct were expected' : `a number${kind >= I64 && kind <= POINTER ? ' or a bigint' : ''} was expected for ${name}`}`);
}

// One value written where a register or a stack slot is: 8 bytes for an integer (extended by its sign or with zeros, so that a callee that reads
// the whole register reads the value), the low bytes of the slot for floating point.
function put(view: DataView, at: number, kind: number, size: number, x: unknown, what: string, i: number): void {
  switch (kind) {
    case BOOL:
      view.setUint32(at, x ? 1 : 0, true); view.setUint32(at + 4, 0, true);
      return;
    case I8: case I16: case I32: {
      if (typeof x !== 'number') throw bad(what, i, kind);
      const n = kind === I8 ? (x << 24) >> 24 : kind === I16 ? (x << 16) >> 16 : x | 0;
      view.setInt32(at, n, true); view.setInt32(at + 4, n >> 31, true);
      return;
    }
    case U8: case U16: case U32:
      if (typeof x !== 'number') throw bad(what, i, kind);
      view.setUint32(at, kind === U8 ? x & 255 : kind === U16 ? x & 65535 : x >>> 0, true); view.setUint32(at + 4, 0, true);
      return;
    case I64: case U64: case ISIZE: case USIZE: case POINTER:
      if (typeof x === 'number') setWord(view, at, x);
      else if (typeof x === 'bigint') view.setBigUint64(at, BigInt.asUintN(64, x), true);
      else throw bad(what, i, kind);
      return;
    case F32:
      if (typeof x !== 'number') throw bad(what, i, kind);
      view.setFloat32(at, x, true);
      return;
    case F64:
      if (typeof x !== 'number') throw bad(what, i, kind);
      view.setFloat64(at, x, true);
      return;
    default: {
      const bytes = x instanceof ArrayBuffer ? new Uint8Array(x) : ArrayBuffer.isView(x) ? new Uint8Array(x.buffer, x.byteOffset, x.byteLength) : null;
      if (bytes === null || bytes.length !== size) throw bad(what, i, kind);
      for (let k = 0; k < 8 * Math.ceil(size / 8); k++) view.setUint8(at + k, k < size ? bytes[k] : 0);
    }
  }
}
// One value read from there. A 64-bit integer is a BigInt; a pointer and a size are Numbers, exact below 2^53, which every address is.
function get(view: DataView, at: number, kind: number, size: number): Value {
  switch (kind) {
    case BOOL: return view.getUint8(at) !== 0;
    case I8: return view.getInt8(at);
    case U8: return view.getUint8(at);
    case I16: return view.getInt16(at, true);
    case U16: return view.getUint16(at, true);
    case I32: return view.getInt32(at, true);
    case U32: return view.getUint32(at, true);
    case I64: return view.getBigInt64(at, true);
    case U64: return view.getBigUint64(at, true);
    case ISIZE: return view.getInt32(at + 4, true) * TWO32 + view.getUint32(at, true);
    case USIZE: case POINTER: return view.getUint32(at + 4, true) * TWO32 + view.getUint32(at, true);
    case F32: return view.getFloat32(at, true);
    case F64: return view.getFloat64(at, true);
    default: return new Uint8Array(view.buffer, view.byteOffset + at, size).slice();
  }
}

interface Frame { tid: number; done: boolean; held: boolean; pcLo: number; pcHi: number; lrLo: number; lrHi: number; spLo: number; spHi: number }
type GuestState = GuestSnapshot['guest'];
type CallbackFunction = Parameters<GuestProcess['callback']>[1];

const unmapped = (address: number): ArmuserError => new ArmuserError('ERR_ARMUSER_UNMAPPED', `guest address 0x${address.toString(16)} is not mapped`);
const utf8 = new TextDecoder(), encoder = new TextEncoder();
const SMALL = 1024;

// DataView, whose one-byte accessors are called here with the byte order argument too, as the others are.
type ByteView = DataView & {
  getInt8(byteOffset: number, littleEndian: boolean): number;
  getUint8(byteOffset: number, littleEndian: boolean): number;
  setInt8(byteOffset: number, value: number, littleEndian: boolean): void;
  setUint8(byteOffset: number, value: number, littleEndian: boolean): void;
};
// Guest memory of the process, by address. Every access is a copy (the memory of a process is no one range of the module's), and each costs a call
// into the module whatever its size: read a structure or an array whole and take it apart here.
class GuestMemoryImpl implements GuestMemory {
  guest: GuestProcessImpl;
  bytes8: Uint8Array;
  view8: ByteView;
  parts: Uint8Array[];
  small: Uint8Array;
  constructor(guest: GuestProcessImpl) {
    this.guest = guest;
    this.bytes8 = new Uint8Array(8);
    this.view8 = new DataView(this.bytes8.buffer) as ByteView;
    this.parts = [1, 2, 4, 8].map((n) => this.bytes8.subarray(0, n));
    // A small read is copied here first and its result is a slice of this: a typed array of its own buffer costs more to make than the copy.
    this.small = new Uint8Array(SMALL);
  }
  fill(address: number, bytes: Uint8Array): void {
    const g = this.guest, n = g.session.memRead(g.pid, address, bytes);
    if (n !== bytes.length) throw unmapped(address + n);
  }
  read(address: number, byteLength: number): Uint8Array {
    if (byteLength <= SMALL) {
      this.fill(address, byteLength === SMALL ? this.small : this.small.subarray(0, byteLength));
      return this.small.slice(0, byteLength);
    }
    const out = new Uint8Array(byteLength);
    this.fill(address, out);
    return out;
  }
  readArray<T extends ArrayBufferView>(Type: new (length: number) => T, address: number, length: number): T {
    const byteLength = length * (Type as unknown as { BYTES_PER_ELEMENT: number }).BYTES_PER_ELEMENT;
    if (byteLength <= SMALL) {
      this.fill(address, byteLength === SMALL ? this.small : this.small.subarray(0, byteLength));
      return (new (Type as unknown as new (buffer: ArrayBufferLike, byteOffset: number, length: number) => T & { slice(): T })(this.small.buffer, 0, length)).slice();
    }
    const out = new Type(length);
    this.fill(address, new Uint8Array(out.buffer));
    return out;
  }
  store(address: number, bytes: Uint8Array): void {
    const g = this.guest, n = g.session.memWrite(g.pid, address, bytes);
    if (n !== bytes.length) throw unmapped(address + n);
  }
  write(address: number, source: ArrayBuffer | ArrayBufferView): void {
    this.store(address, source instanceof Uint8Array ? source : source instanceof ArrayBuffer ? new Uint8Array(source) : new Uint8Array(source.buffer, source.byteOffset, source.byteLength));
  }
  // The scalars, under the names of DataView with an address for the offset; little-endian, as the guest is.
  getInt8(address: number): number { this.fill(address, this.parts[0]); return this.view8.getInt8(0, true); }
  setInt8(address: number, value: number): void { this.view8.setInt8(0, value, true); this.store(address, this.parts[0]); }
  getUint8(address: number): number { this.fill(address, this.parts[0]); return this.view8.getUint8(0, true); }
  setUint8(address: number, value: number): void { this.view8.setUint8(0, value, true); this.store(address, this.parts[0]); }
  getInt16(address: number): number { this.fill(address, this.parts[1]); return this.view8.getInt16(0, true); }
  setInt16(address: number, value: number): void { this.view8.setInt16(0, value, true); this.store(address, this.parts[1]); }
  getUint16(address: number): number { this.fill(address, this.parts[1]); return this.view8.getUint16(0, true); }
  setUint16(address: number, value: number): void { this.view8.setUint16(0, value, true); this.store(address, this.parts[1]); }
  getInt32(address: number): number { this.fill(address, this.parts[2]); return this.view8.getInt32(0, true); }
  setInt32(address: number, value: number): void { this.view8.setInt32(0, value, true); this.store(address, this.parts[2]); }
  getUint32(address: number): number { this.fill(address, this.parts[2]); return this.view8.getUint32(0, true); }
  setUint32(address: number, value: number): void { this.view8.setUint32(0, value, true); this.store(address, this.parts[2]); }
  getFloat32(address: number): number { this.fill(address, this.parts[2]); return this.view8.getFloat32(0, true); }
  setFloat32(address: number, value: number): void { this.view8.setFloat32(0, value, true); this.store(address, this.parts[2]); }
  getFloat64(address: number): number { this.fill(address, this.parts[3]); return this.view8.getFloat64(0, true); }
  setFloat64(address: number, value: number): void { this.view8.setFloat64(0, value, true); this.store(address, this.parts[3]); }
  getBigInt64(address: number): bigint { this.fill(address, this.parts[3]); return this.view8.getBigInt64(0, true); }
  setBigInt64(address: number, value: bigint): void { this.view8.setBigInt64(0, value, true); this.store(address, this.parts[3]); }
  getBigUint64(address: number): bigint { this.fill(address, this.parts[3]); return this.view8.getBigUint64(0, true); }
  setBigUint64(address: number, value: bigint): void { this.view8.setBigUint64(0, value, true); this.store(address, this.parts[3]); }
  getPointer(address: number): number {
    this.fill(address, this.bytes8);
    return word(this.view8, 0);
  }
  setPointer(address: number, value: number | bigint): void {
    put(this.view8, 0, POINTER, 8, value, 'setPointer', 0);
    this.store(address, this.bytes8);
  }
  // The bytes of the NUL-terminated string at address, without the NUL. A piece may be short where the memory ends after the string.
  getCStringBytes(address: number): Uint8Array {
    const g = this.guest, parts: Uint8Array[] = [];
    for (let at = address; ; at += 256) {
      const piece = new Uint8Array(256), n = g.session.memRead(g.pid, at, piece);
      const chunk = piece.subarray(0, n), end = chunk.indexOf(0);
      parts.push(end < 0 ? chunk : chunk.subarray(0, end));
      if (end >= 0) break;
      if (n < 256) throw unmapped(at + n);
    }
    if (parts.length === 1) return parts[0];
    const all = new Uint8Array(parts.reduce((n, c) => n + c.length, 0));
    let at = 0;
    for (const c of parts) { all.set(c, at); at += c.length; }
    return all;
  }
  getCString(address: number): string { return utf8.decode(this.getCStringBytes(address)); }
  malloc(byteLength: number): number {
    const at = this.guest.libc.malloc(byteLength);
    if (at === 0 && byteLength !== 0) throw new RangeError(`the guest has no memory for ${byteLength} bytes`);
    return at;
  }
  free(pointer: number): void { this.guest.libc.free(pointer); }
  strdup(text: string): number {
    const bytes = encoder.encode(`${text}\0`), at = this.malloc(bytes.length);
    this.write(at, bytes);
    return at;
  }
}
/** A JavaScript function that the guest calls at `pointer`, until close(). */
class CallbackImpl implements Callback {
  declare guest: GuestProcessImpl;
  declare slot: number;
  declare plan: Plan;
  declare fn: CallbackFunction;
  declare readonly pointer: number;
  constructor(guest: GuestProcessImpl, slot: number, plan: Plan, fn: CallbackFunction) {
    Object.assign(this, { guest, slot, plan, fn, pointer: REGION + slot * SLOT_BYTES });
  }
  [Symbol.dispose](): void { this.close(); }
  close(): void {
    const g = this.guest;
    if (g.callbacks[this.slot] !== this) return;
    g.callbacks[this.slot] = undefined;
    g.freeSlots.push(this.slot);
  }
}

/** A shared library that the guest's dynamic linker loaded. */
class LibraryImpl implements Library {
  declare guest: GuestProcessImpl;
  declare readonly path: string | null;
  declare readonly handle: number;
  declare readonly symbols: Record<string, GuestFunction>;
  constructor(guest: GuestProcessImpl, path: string | null, handle: number, symbols: Record<string, Definition>) {
    Object.assign(this, { guest, path, handle, symbols: {} });
    for (const [name, definition] of Object.entries(symbols)) this.symbols[name] = this.function(name, definition);
  }
  dlsym(name: string): number {
    const g = this.guest, at = g.memory.strdup(name);
    try {
      return g.libc.dlsym(this.handle, at);
    } finally {
      g.memory.free(at);
    }
  }
  function(name: string, definition: Definition): GuestFunction {
    const at = this.dlsym(name);
    if (at === 0) throw new Error(`${this.path ?? 'the program'} has no symbol ${name}`);
    return this.guest.function(at, definition, name);
  }
  [Symbol.dispose](): void { this.close(); }
  close(): void {
    const g = this.guest;
    if (g.libraries.get(this.path ?? '') !== this.handle) return;
    g.libraries.delete(this.path ?? '');
    if (g.libc.dlclose(this.handle) !== 0) throw new Error(`dlclose ${this.path}: ${g.dlerror()}`);
  }
}

/** The functions of LIBC with their C types (every pointer and handle is a number). */
interface Libc {
  dlopen(path: number, flags: number): number;
  dlsym(handle: number, name: number): number;
  dlclose(handle: number): number;
  dlerror(): number;
  malloc(size: number): number;
  free(pointer: number): void;
}
const LIBC: Record<string, Definition> = {
  dlopen: { parameters: ['pointer', 'i32'], result: 'pointer' },
  dlsym: { parameters: ['pointer', 'pointer'], result: 'pointer' },
  dlclose: { parameters: ['pointer'], result: 'i32' },
  dlerror: { parameters: [], result: 'pointer' },
  malloc: { parameters: ['usize'], result: 'pointer' },
  free: { parameters: ['pointer'], result: 'void' },
};

/** The process of the guest that holds the libraries. */
class GuestProcessImpl implements GuestProcess {
  get ptyMaster(): PtyMaster | null { return this.session.ptyMaster; }
  declare session: Session;
  declare host: Host & DriveHooks;
  declare budget: number | undefined;
  declare pid: number;
  declare tid: number;
  declare table: number[];
  declare errnoAt: number;
  declare ended: GuestEnded | null;
  declare closed: boolean;
  waitNs: number | null;
  libraries: Map<string, number>;
  callbacks: (CallbackImpl | undefined)[];
  nextSlot: number;
  freeSlots: number[];
  frames: Frame[];
  current: number;
  answering: number;
  awaiting: boolean;
  held: boolean;
  early: Set<number>;
  charged: number;
  steps: number;
  memory: GuestMemoryImpl;
  libc: Libc;
  // state is what the stand-in handed over and what this object keeps beside the session: { pid, tid, table, errnoAt, libraries, nextSlot, freeSlots, held }.
  constructor(session: Session, host: Host & DriveHooks, state: GuestState, budget: number | undefined) {
    this.waitNs = null;   // after a step that returned a wait: its timeoutNs
    Object.assign(this, { session, host, budget, pid: state.pid, tid: state.tid, table: state.table, errnoAt: state.errnoAt, ended: null, closed: false });
    this.libraries = new Map(state.libraries);   // path ('' for the program) -> handle
    this.callbacks = [];                          // slot -> Callback
    this.nextSlot = state.nextSlot;
    this.freeSlots = state.freeSlots.slice();
    this.frames = [];        // the calls of guest functions in progress, the innermost last
    this.current = this.tid; // the thread a call runs on: the stand-in's, or the one whose callback is being answered
    this.answering = 0;      // the callbacks in progress
    this.awaiting = false;   // an async call waits for the host or for the event loop
    this.held = state.held;  // the stand-in's thread is held (linux.h, "Holding"), so that step() runs the other threads and not it
    this.early = new Set();  // the threads held because a call of theirs returned while a call of another thread was the innermost
    this.charged = 0;
    this.steps = 0;          // counts the steps, for whoever holds registers over a call of JavaScript
    this.memory = new GuestMemoryImpl(this);
    const libc: Record<string, GuestFunction> = {};
    Object.keys(LIBC).forEach((name, i) => { libc[name] = this.function(this.table[i], LIBC[name], name); });
    this.libc = libc as unknown as Libc;
  }
  get callDepth(): number { return this.frames.length; }
  get callingTid(): number { return this.answering === 0 ? 0 : this.current; }
  get errno(): number { return this.memory.getInt32(this.errnoAt); }
  set errno(value: number) { this.memory.setInt32(this.errnoAt, value); }

  usable(): void {
    if (this.ended !== null) throw this.ended;
    if (this.closed) throw new ArmuserError('ERR_ARMUSER_STATE', 'the guest was closed');
    if (this.awaiting) throw new ArmuserError('ERR_ARMUSER_BUSY', 'an async call of the guest is in progress: await it before the next call');
  }
  end(error: GuestEnded): GuestEnded {
    this.ended ??= error;
    return this.ended;
  }
  dlerror(): string {
    const at = this.libc.dlerror();
    return at === 0 ? 'no error' : this.memory.getCString(at);
  }
  dlopen(path: string | null, symbols: Record<string, Definition> = {}, { global = false }: { global?: boolean } = {}): Library {
    this.usable();
    const key = path ?? '';
    let handle: number | undefined = this.libraries.get(key);
    if (handle === undefined) {
      const at = path === null ? 0 : this.memory.strdup(path);
      try {
        handle = this.libc.dlopen(at, RTLD_NOW | (global ? RTLD_GLOBAL : 0));
      } finally {
        if (at !== 0 && this.ended === null) this.memory.free(at);
      }
      if (handle === 0) throw new Error(`dlopen ${path}: ${this.dlerror()}`);
      this.libraries.set(key, handle);
    }
    return new LibraryImpl(this, path, handle, symbols);
  }
  function(pointer: number, definition: Definition, name: string = `the function at 0x${pointer.toString(16)}`): GuestFunction {
    // oxlint-disable-next-line typescript/no-this-alias
    const plan = compile(definition, name), guest = this;
    if (typeof pointer !== 'number' || !(pointer > 0)) throw new TypeError(`${name}: a function is at an address`);
    if (definition.async) return (...args) => guest.callAsync(pointer, plan, args);
    return (...args) => guest.call(pointer, plan, args);
  }
  callback(definition: Definition, fn: CallbackFunction, { pointer }: { pointer?: number } = {}): Callback {
    if (typeof fn !== 'function') throw new TypeError('a callback is a function');
    const plan = compile(definition, 'callback');
    if (definition.async) throw new TypeError('callback: the guest waits for the result of a callback: it is no async function');
    let slot: number;
    if (pointer !== undefined) {
      slot = (pointer - REGION) / SLOT_BYTES;
      if (!Number.isInteger(slot) || slot < SLOT_FIRST || slot >= SLOTS) throw new RangeError(`0x${Number(pointer).toString(16)} is no address of a callback`);
      if (this.callbacks[slot] !== undefined) throw new ArmuserError('ERR_ARMUSER_STATE', `the callback at 0x${pointer.toString(16)} is open`);
      const free = this.freeSlots.indexOf(slot);
      if (free >= 0) this.freeSlots.splice(free, 1);
      this.nextSlot = Math.max(this.nextSlot, slot + 1);
    } else {
      slot = this.freeSlots.length !== 0 ? this.freeSlots.pop()! : this.nextSlot++;
      if (slot >= SLOTS) { this.nextSlot--; throw new RangeError(`the guest has ${SLOTS - SLOT_FIRST} callbacks open: close some`); }
    }
    return (this.callbacks[slot] = new CallbackImpl(this, slot, plan, fn));
  }

  // Writes the call on the thread and keeps what the thread had: the frame holds pc, x30 and sp of the host call the thread is parked in.
  enter(address: number, plan: Plan, args: Value[]): Frame {
    if (args.length !== plan.count) throw new TypeError(`${plan.what}: ${plan.count} arguments were expected, ${args.length} were given`);
    this.usable();
    const session = this.session, tid = this.current;
    const state = session.hostcallState(tid);
    if (state === null) throw this.end(new GuestEnded(`thread ${tid} of the guest is not parked in a host call`));
    let v = state.bytes;
    const frame = { tid, done: false, held: false, pcLo: v.getUint32(PC, true), pcHi: v.getUint32(PC + 4, true), lrLo: v.getUint32(X30, true), lrHi: v.getUint32(X30 + 4, true),
      spLo: v.getUint32(SP, true), spHi: v.getUint32(SP + 4, true) };
    const { kinds, sizes, at, onStack, stackView } = plan;
    for (let i = 0; i < plan.count; i++) put(onStack[i] ? stackView! : v, at[i], kinds[i], sizes[i], args[i], plan.what, i);
    if (plan.stackBytes !== 0) {
      // The arguments on the stack go below sp, where nothing of the guest is live, and sp moves down for the call. The write may give the page
      // memory, which may move the memory of the module: the registers are asked for again.
      const sp = frame.spHi * TWO32 + frame.spLo - plan.stackBytes;
      if (session.memWrite(this.pid, sp, plan.stackArray!) !== plan.stackBytes) throw new RangeError(`${plan.what}: the stack of the guest has no room for the arguments`);
      v = session.hostcallState(tid)!.bytes;
      setWord(v, SP, sp);
    }
    v.setUint32(X30, RETURN_LO, true); v.setUint32(X30 + 4, RETURN_HI, true);
    setWord(v, PC, address);
    if (this.frames.length === 0) this.charged = 0;
    this.frames.push(frame);
    // A held thread is parked, and its registers were the embedder's until here: now it runs.
    if (this.held && tid === this.tid) { session.hostcallResume(tid); this.held = false; }
    return frame;
  }
  // The function has returned: its result, and the thread as it was parked before the call.
  leave(frame: Frame, plan: Plan): Value {
    const session = this.session, v = session.hostcallState(frame.tid)!.bytes;
    const out = plan.result === VOID ? undefined : get(v, plan.resultAt, plan.result, plan.resultSize);
    v.setUint32(PC, frame.pcLo, true); v.setUint32(PC + 4, frame.pcHi, true);
    v.setUint32(X30, frame.lrLo, true); v.setUint32(X30 + 4, frame.lrHi, true);
    v.setUint32(SP, frame.spLo, true); v.setUint32(SP + 4, frame.spHi, true);
    this.frames.pop();
    // A thread that returned while a call of another thread was the innermost was held, and still is. Inside a callback it goes on when the
    // callback has been answered (answer); the stand-in's thread with no call left stays held, as step() leaves it.
    if (frame.held && this.frames.length === 0 && this.answering === 0) {
      this.early.delete(frame.tid);
      this.held = true;
    }
    return out;
  }
  call(address: number, plan: Plan, args: Value[]): Value {
    const frame = this.enter(address, plan, args);
    this.until(frame, false);
    return this.leave(frame, plan);
  }
  async callAsync(address: number, plan: Plan, args: Value[]): Promise<Value> {
    if (this.frames.length !== 0 || this.answering !== 0) throw new ArmuserError('ERR_ARMUSER_BUSY', `${plan.what}: an async call starts when no call is in progress`);
    const frame = this.enter(address, plan, args);
    for (;;) {
      const r = this.until(frame, true);
      if (r === 0) break;
      this.awaiting = true;
      try {
        if (r === 'yield') await new Promise((resolve) => setTimeout(resolve, 0));
        else await this.waitForHost();
      } finally {
        this.awaiting = false;
      }
      if (this.ended !== null) throw this.ended;
      if (this.closed) throw new ArmuserError('ERR_ARMUSER_STATE', 'the guest was closed');
    }
    return this.leave(frame, plan);
  }
  // Every thread of the guest waits: the host waits, for the earliest deadline on its own clock or for something new, as drive() has it wait.
  async waitForHost(): Promise<void> {
    const ns = this.waitNs;
    if (typeof this.host?.wait !== 'function') throw this.end(new GuestEnded(`the guest waits ${ns === null ? 'for the host' : `${ns} ns`} and the host has no wait()`));
    const done = new AbortController();
    try {
      await this.host.wait(ns, done.signal);
    } finally {
      done.abort();
    }
  }
  // The innermost unfinished call of the thread.
  frameOf(tid: number): Frame | null {
    for (let i = this.frames.length - 1; i >= 0; i--) if (this.frames[i].tid === tid && !this.frames[i].done) return this.frames[i];
    return null;
  }
  // Steps the guest until the call of the frame, which is the innermost, has returned: 0. Every thread runs in these steps; a callback of any of
  // them is answered here, and a return of another thread's call is kept (the thread held) until that call is the innermost again. With mayWait
  // the result is 'yield' after a step that used its budget and 'wait' when every thread waits; without, the first goes on and the second
  // ends the guest.
  until(frame: Frame, mayWait: boolean): 0 | 'yield' | 'wait' {
    const session = this.session;
    for (;;) {
      // An inner call ended the guest and a callback above it caught the exception: nothing of the call is left to run.
      if (this.ended !== null) throw this.ended;
      if (frame.done) return 0;
      const budget = this.budget === undefined ? (mayWait ? SLICE : STEP) : Math.max(1, Math.min(mayWait ? SLICE : STEP, this.budget - this.charged));
      const outcome = session.step(budget), used = session.charged();
      this.steps++;
      if (outcome.kind === 'hostcall') {
        const event = session.hostcall()!;
        // The step ran the guest up to the host call, which may be most of its budget: it is charged what the layer charged it (drive() does the
        // same). The return of the call is charged too, without ending it: what it ran counts against a call that it is nested in.
        if (event.tid === frame.tid && event.addr === REGION + SLOT_RETURN * SLOT_BYTES && event.pid === this.pid) { this.charged += used; return 0; }
        this.charge(used);
        this.event(event);
        continue;
      }
      if (outcome.kind === 'yield') {
        this.charge(used);
        if (mayWait) return 'yield';
        continue;
      }
      // A wait is charged at least one turn of a waiting thread, so that a guest that waits in a loop meets the budget too.
      if (outcome.kind === 'wait' && mayWait) { this.waitNs = outcome.timeoutNs; this.charge(Math.max(used, Math.min(budget, CALL_COST))); return 'wait'; }
      throw this.end(this.over(outcome, 'during a call'));
    }
  }
  charge(n: number): void {
    this.charged += n;
    if (this.budget !== undefined && this.charged >= this.budget) throw this.end(new GuestEnded(`the call reached its limit of ${this.budget} instructions`));
  }
  // What a step that neither yielded nor called the host says about the guest.
  over(outcome: Outcome, when: string): GuestEnded {
    if (outcome.kind === 'exit') return new GuestEnded(`the guest exited with status ${outcome.code} ${when}`, { status: outcome.code });
    if (outcome.kind === 'signal') return new GuestEnded(`the guest stopped ${when}: ${outcome.message}`, { stop: outcome.message });
    if (outcome.kind === 'stop') return new GuestEnded(`the guest stopped ${when}: ${outcome.message}`, { stop: outcome.message });
    if (outcome.kind === 'wait') {
      const ns = outcome.timeoutNs;
      return new GuestEnded(`the guest waits ${ns === null ? 'for the host' : `${ns} ns`} in a synchronous call: define the function with async: true`);
    }
    // A page source or a host answered FETCH_FIRST (linux.h, "Fetch"). The calls of this guest do not fetch: the frames of a call are on the stack of the
    // thread, and the round that would bring the contents is drive's. The guest is over, and the message says what it wanted.
    if (outcome.kind === 'fetch') {
      const asked = this.session.fetchRequests().map((q) => (q.kind === 'pages' ? `${q.count} pages from page ${q.page} of block ${q.block}` : `${q.length} bytes at ${q.offset} of ${q.path}`));
      const stop = `the guest needs contents that are not at hand (${asked.join(', ')}): a call fetches nothing, so give the host and the page source the contents at once`;
      return new GuestEnded(`${stop} ${when}`, { stop });
    }
    return new GuestEnded(`the Linux layer returned the outcome kind ${outcome.kind}`);
  }
  // A host call that is not the return of the innermost call.
  event(event: HostcallEvent): void {
    const slot = (event.addr - REGION) / SLOT_BYTES;
    if (event.pid !== this.pid) throw this.end(new GuestEnded(`process ${event.pid}, a child of the guest, called the host: a fork that returns into a call is not supported`));
    if (slot === SLOT_RETURN) {
      const f = this.frameOf(event.tid);
      if (f === null) throw this.end(new GuestEnded(`thread ${event.tid} of the guest returned to the embedder from no call`));
      f.done = true;
      f.held = true;
      this.early.add(event.tid);
      this.session.hostcallHold(event.tid);
      return;
    }
    const callback = this.callbacks[slot];
    if (callback === undefined) throw this.end(new GuestEnded(`the guest called 0x${event.addr.toString(16)}, where no callback is open`));
    this.answer(callback, event);
  }
  // Calls the function of the callback with the arguments the thread brought and writes its result where the thread reads it. The function may call
  // the guest: such a call runs on this thread, below the frame that waits here, as it would in one address space.
  answer(callback: CallbackImpl, event: HostcallEvent): void {
    const session = this.session, tid = event.tid, plan = callback.plan;
    let v = event.state!.bytes;
    if (plan.stackBytes !== 0) {
      const sp = word(v, SP), n = session.memRead(this.pid, sp, plan.stackArray!);
      if (n !== plan.stackBytes) throw this.end(new GuestEnded(`a callback was called with a stack that ends at 0x${(sp + n).toString(16)}`));
      v = session.hostcallState(tid)!.bytes;
    }
    const before = this.current, steps = this.steps, fn = callback.fn;
    this.current = tid;
    this.answering++;
    let result: unknown;
    try {
      if (plan.words) {
        // The usual callback, a few pointers and sizes: no array of arguments is made for it.
        switch (plan.count) {
          case 0: result = fn(); break;
          case 1: result = fn(word(v, 0)); break;
          case 2: result = fn(word(v, 0), word(v, 8)); break;
          case 3: result = fn(word(v, 0), word(v, 8), word(v, 16)); break;
          case 4: result = fn(word(v, 0), word(v, 8), word(v, 16), word(v, 24)); break;
          case 5: result = fn(word(v, 0), word(v, 8), word(v, 16), word(v, 24), word(v, 32)); break;
          case 6: result = fn(word(v, 0), word(v, 8), word(v, 16), word(v, 24), word(v, 32), word(v, 40)); break;
          case 7: result = fn(word(v, 0), word(v, 8), word(v, 16), word(v, 24), word(v, 32), word(v, 40), word(v, 48)); break;
          default: result = fn(word(v, 0), word(v, 8), word(v, 16), word(v, 24), word(v, 32), word(v, 40), word(v, 48), word(v, 56));
        }
      } else {
        const { kinds, sizes, at, onStack, stackView } = plan, args = new Array(plan.count);
        for (let i = 0; i < plan.count; i++) args[i] = get(onStack[i] ? stackView! : v, at[i], kinds[i], sizes[i]);
        result = fn.apply(undefined, args);
      }
    } catch (e) {
      // The frames of the guest below the callback cannot be unwound: the guest is over, and the caller gets the exception itself.
      this.end(new GuestEnded(`a callback threw while the guest waited for it: ${(e as Error | undefined)?.message ?? e}`, { cause: e }));
      throw e;
    }
    this.answering--;
    this.current = before;
    // A call inside the function ended the guest and the function caught that: its result has no thread to go to.
    if (this.ended !== null) throw this.ended;
    if (plan.result !== VOID) {
      // The function may have stepped the guest, or grown the memory of the module by a write: the registers are asked for again then.
      if (this.steps !== steps || v.buffer.byteLength === 0) {
        const state = session.hostcallState(tid);
        if (state === null) throw this.end(new GuestEnded(`thread ${tid} of the guest went away while its callback was answered`));
        v = state.bytes;
      }
      try {
        put(v, plan.resultAt, plan.result, plan.resultSize, result, 'callback', -1);
      } catch (e) {
        this.end(new GuestEnded(`a callback returned what its result type does not take: ${(e as Error).message}`, { cause: e }));
        throw e;
      }
    }
    // A call the function made on this thread returned while it was held (event): the thread goes on from here.
    if (this.early.size !== 0 && this.early.delete(tid)) session.hostcallResume(tid);
  }
  // Runs the other threads of the guest, for at most budget charges (linux.h, armu_linux_step): 'yield' when the budget is used up and a thread
  // could run on, 'wait' when every thread waits (timeoutNs() says until when). The stand-in's thread is held meanwhile.
  step(budget: number = SLICE): 'yield' | 'wait' {
    this.usable();
    if (this.frames.length !== 0 || this.answering !== 0) throw new ArmuserError('ERR_ARMUSER_BUSY', 'step() is for when no call is in progress: during a call the threads of the guest run already');
    const session = this.session;
    if (!this.held) { session.hostcallHold(this.tid); this.held = true; }
    for (let left = budget; left > 0;) {
      const outcome = session.step(left);
      this.steps++;
      if (outcome.kind === 'yield') break;
      if (outcome.kind === 'wait') { this.waitNs = outcome.timeoutNs; return 'wait'; }
      if (outcome.kind !== 'hostcall') throw this.end(this.over(outcome, 'in step()'));
      left -= session.charged();
      this.event(session.hostcall()!);
    }
    return 'yield';
  }
  timeoutNs(): number | null {
    return this.waitNs;
  }
  memoryReport(): MemoryReport {
    return this.session.memoryReport();
  }
  snapshot(options?: SnapshotOptions): GuestSnapshot {
    this.usable();
    if (this.frames.length !== 0 || this.answering !== 0) throw new ArmuserError('ERR_ARMUSER_BUSY', 'a snapshot is taken when no call is in progress');
    return { format: SNAPSHOT_FORMAT, session: sparse(this.session.snapshot(options)),
      guest: { pid: this.pid, tid: this.tid, table: this.table, errnoAt: this.errnoAt, libraries: [...this.libraries], nextSlot: this.nextSlot, freeSlots: this.freeSlots.slice(), held: this.held } };
  }
  [Symbol.dispose](): void { this.close(); }
  close(): void {
    if (this.closed) return;
    this.closed = true;
    this.session.free();
  }
}

/**
 * @armuser/linux/ffi: functions of an AArch64 Linux shared library, called from JavaScript. The library runs in a process of the Linux layer: the stand-in
 * program of the package (@armuser/linux/armuser_ffi_musl.elf) starts in a root that holds the dynamic linker and the C library it names, loads libraries
 * with that C library's dlopen, and runs their functions on its thread when the embedder calls them.
 *
 * Starts the stand-in program and returns when it waits for calls.
 */
export function start(options: StartOptions): Promise<GuestProcess>;
export async function start({ elf, budget, argv = ['armuser-ffi'], ...options }: StartOptions & { argv?: string[] }): Promise<GuestProcess> {
  if (isElf32(elf)) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'FFI and Node-API require AArch64, ELF32 is unsupported');
  let session: Session;
  try {
    session = await startSession({ ...options, elf, argv, hostcallRegionSize: REGION_SIZE });
  } catch (e) {
    if (e instanceof ArmuserError) throw new ArmuserError(e.code, `the stand-in program did not start: ${e.message}`, { cause: e });
    throw e;
  }
  const fail = (why: string): Error => { if ((session as unknown as { p: unknown }).p) session.free(); return new Error(`the stand-in program did not start: ${why}`); };
  // The program starts: its dynamic linker loads the C library, and it parks with the table of stand_in.c in x0.
  for (;;) {
    const outcome = session.step(SLICE);
    if (outcome.kind === 'yield') continue;
    if (outcome.kind === 'hostcall') break;
    throw fail(outcome.kind === 'exit' ? `it exited with status ${outcome.code}` : outcome.kind === 'stop' ? outcome.message : outcome.kind === 'signal' ? `it was killed by ${outcome.signal}` : outcome.kind === 'wait' ? 'it waits for the host' : outcome.kind === 'fetch' ? 'it needs contents that are not at hand, and start fetches nothing' : `the Linux layer returned the outcome kind ${(outcome as { kind: string }).kind}`);
  }
  const event = session.hostcall()!;
  if (event.addr !== REGION + SLOT_PARK * SLOT_BYTES) throw fail(`it called the host at 0x${event.addr.toString(16)}`);
  const words = new BigUint64Array(7);
  if (session.memRead(event.pid, Number(event.state!.x(0)), new Uint8Array(words.buffer)) !== 56) throw fail('its table is not in its memory');
  const table = Array.from(words, Number);
  return new GuestProcessImpl(session, options.host, { pid: event.pid, tid: event.tid, table: table.slice(0, 6), errnoAt: table[6], libraries: [], nextSlot: SLOT_FIRST, freeSlots: [], held: false }, budget);
}

/** Goes on from a snapshot in a new instance of the same build of the module (the loader's restore). Rejects with an ArmuserError (ERR_ARMUSER_FORMAT) for what `GuestProcess.snapshot()` did not return. */
export async function restore(options: LoadOptions & { host: Host; snapshot: GuestSnapshot; budget?: number }): Promise<GuestProcess> {
  const { snapshot, budget, ...rest } = options;
  if (snapshot?.format !== SNAPSHOT_FORMAT || snapshot.guest === undefined) throw new ArmuserError('ERR_ARMUSER_FORMAT', 'the snapshot is not one of GuestProcess.snapshot()');
  const session = await restoreSession({ ...rest, snapshot: snapshot.session });
  return new GuestProcessImpl(session, rest.host, snapshot.guest, budget);
}
