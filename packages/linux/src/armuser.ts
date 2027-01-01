// The loader of the Linux layer: runs an AArch64 or ARM EABI5 Linux program, static or dynamically linked, on the WebAssembly build of crates/wasm, with any host that implements the host table
// (include/armuser/host.h). It uses no Node API and no DOM API: only WebAssembly, TextEncoder, TextDecoder, setTimeout, setImmediate or MessageChannel where there is one, performance.now, AbortController, the
// ReadableStream and WritableStream of a connection from outside and, to fingerprint a build, crypto.subtle. The contract of the snapshot is in include/armuser/linux.h.

import { logs, reader, unsupported, type Log, type StreamAction, type Tape, type Replay } from './tape.js';
import { fingerprint } from './digest.js';
export { fingerprint } from './digest.js';
export { record, type ReplayCheckpoint, type ReplayOptions, type ReplayTarget, encodeTape, decodeTape, packTape, unpackTape, TAPE_FORMAT, TAPE_COUNTING, type Tape, type TapeHeader, type Recording, type Replay } from './tape.js';
import { configured } from './stdio.js';
import type { CpuState, JitStats } from '@armuser/core';
import { Compiled, checkCompiledOptions, compiledFeatures, type CompiledCodeOptions } from './compiled.js';
export type { AotHeader, AotPage, JitStats } from '@armuser/core';
export type { CompiledCodeOptions } from './compiled.js';
import type { DriveHooks, Host, IoctlCall } from './host.js';
import type { ArmuserErrorCode } from './error.js';
export type { DriveHooks, Host, IoctlCall, KillCall, ProcessExit } from './host.js';
/** The plain module (`armuser_linux.wasm`) as the loader takes it: its bytes, a URL to fetch (a string or a URL), a Response, or a compiled module. */
export type ModuleSource = ArrayBuffer | ArrayBufferView | string | URL | Response | WebAssembly.Module;

/** What `start` and `restore` take to name the module. */
export interface LoadOptions {
  /**
   * The plain module `armuser_linux.wasm` of this package, or `armuser_linux_threads.wasm`, the plain module over a shared memory: the loader knows that one
   * by the memory it imports and gives it a new shared memory with a maximum of 4 GiB. A host function of that module gets a copy of each buffer. That
   * module exports mutable globals (its stack pointer and TLS base, which workers set for themselves), so its sessions have no `compactSnapshot`.
   */
  module: ModuleSource;
  /**
   * The build fingerprint to use instead of the SHA-256 of the module bytes. Needed with a `WebAssembly.Module`, which cannot be hashed, and where
   * crypto.subtle is absent, if the session is to be snapshotted or restored. Use `fingerprint(bytes)` to get it: any other spelling than 64 lowercase hex digits is a TypeError.
   */
  fingerprint?: string;
}

/** A host for one start and independent seeks, with no live inputs or external effects. */
export function replay(tape: Tape): Replay {
  return reader(tape, start);
}

// An Emscripten ES module can start a run. Only the plain module can restore one.
type Starting<T extends LoadOptions> = Omit<T, 'module'> & ({ module: ModuleSource; glue?: never } | { glue: URL; module?: never });

// armu_linux_config.groups_len at most.
const GROUPS_MAX = 65536;

export interface StartOptions extends LoadOptions, CompiledCodeOptions {
  /** An AArch64 or little-endian ARM EABI5 (hard-float or soft-float) Linux ELF file, static or dynamically linked (its interpreter and libraries are read through the host). Give `elf` or `path`. */
  elf?: Uint8Array;
  /** The program as a file of the guest, run as `execve` runs it (linux.h, armu_linux_exec_path): from `cwd`, following links, through the interpreter of a `#!` line. Files that are not at hand are brought by `DriveHooks.supplyFile`. */
  path?: string;
  /** The working directory the program starts in, an absolute path. Default "/". */
  cwd?: string;
  /** The user and the group of the run, whole numbers from 0 to 2^32 - 2. Default 0. A user other than 0 has no capabilities. */
  uid?: number;
  gid?: number;
  /** The supplementary groups, at most 65536. Default none. */
  groups?: number[];
  /** The argument strings, argv[0] included. A string that holds a NUL is a TypeError, in `env` too. */
  argv: string[];
  /** The environment strings, each `NAME=value`. Default: none. */
  env?: string[];
  /** The host table, with the hooks `drive` awaits beside it. */
  host: Host & DriveHooks;
  /** Guest memory each process may hold, in bytes, a multiple of 1048576 from 1048576 to 1099511627776 (1 TiB): the limit of the pages it touches, not of what it maps (linux.h, "Memory"); any other value is a RangeError. Default 67108864. */
  memoryBytes?: number;
  /** Total bytes reported by sysinfo and /proc/meminfo, a nonnegative safe integer. Free and available memory subtract the calling process's
   * held bytes, down to zero. Zero (default) reports the process memory size and its free bytes. Does not change any limit. */
  reportedMemoryBytes?: number;
  /** Give CLOCK_MONOTONIC, CLOCK_BOOTTIME and uptime the host monotonic reading unchanged, including after snapshot restore or a core restart.
   * Changing this option at core restart preserves the remaining time of interval timers. When true at both save and restart,
   * ITIMER_REAL keeps its absolute host deadline. Use the same host time base across restores in that case.
   * Default false counts from start and resumes the saved time. CLOCK_REALTIME is unaffected. */
  monotonicPassthrough?: boolean;
  /**
   * armu_linux_config.code_chunk_insns (linux.h): the instructions the engine of each process decodes together, 32, 64, 128, 256 or 512, or 1024 for
   * whole pages. Default 0, the layer's choice, 32: the least memory for decoded code. 1024 is for a guest that spends its time in calls. Any other
   * number is a RangeError. Not the meaning of the same 0 in `@armuser/core`, where it is 1024 (whole pages).
   */
  codeChunkInsns?: number;
  /**
   * armu_linux_config.first_touch_frames (linux.h, "First touch"): record, for every page of guest memory at its first touch and for every mmap, brk and mremap
   * call, the program counter and the return addresses of the frame records of the thread, at most this many (1 to 128). Read it with `Session.firstTouch()`.
   * Default 0: off, and nothing costs anything. The run is slower, since every page of every mapping is handed out when it is touched.
   */
  firstTouchFrames?: number;
  /**
   * armu_linux_config.profile_period (diagnostics.h, "Profile"): sample every thread each time it has run this many instructions, and every system call,
   * into a profile in pprof's format. Read it with `Session.profile()`. A whole number from 1 to 2^53 - 1. Default 0: off, and nothing costs anything.
   */
  profilePeriod?: number;
  /**
   * armu_linux_config.profile_limit (diagnostics.h, "Profile"): the most bytes of tables the profile holds; samples past it are dropped and counted in the
   * profile. A whole number from 0 to 2^53 - 1, at most 4 GiB - 1 on the wasm32 module. With profiling enabled a nonzero limit must be at least 864 bytes for the sample types. Default 0: 64 MiB.
   */
  profileLimitBytes?: number;
  /**
   * Keep turns on the stepping thread even with workers attached. Default false. Steps on that thread count
   * instructions exactly in every engine. A snapshot retains this option.
   */
  exactBudget?: boolean;
  /** Prefer the direct region for eligible private anonymous read/write mappings of at least 1 MiB (linux.h, armu_linux_set_direct_mmap).
   * A mapping that fits returns a lower address and takes its pages immediately, which can increase peak memory. Guest accesses can still
   * reach the block after munmap, and rewriting code there requires instruction-cache maintenance. Ignored with first-touch recording
   * or a page source. Default false. */
  directMmap?: boolean;
  /** A run in which every thread waits for what nothing in the run and no host event can end waits for `Session.sendSignal`: a step returns `wait` with a
   * null timeout where it would stop as a deadlock (linux.h, armu_linux_set_wait_for_signal). Default false. */
  waitForSignal?: boolean;
  /**
   * For a run that `Session.compactSnapshot` will be asked of: the address space, in bytes, that the plain module sets aside, before it allocates
   * anything, for what a compact snapshot keeps (the state of the layer; not the guest pages and not the decoded code). The start fails by name
   * when the module cannot grow by it. Too small a reserve is found when the snapshot is asked for, which then throws by name and leaves the session
   * running. In bytes, a multiple of 1048576 from 0 to 4293918720; any other value is a RangeError. Default 0: no reserve, and the session has no compact snapshot.
   */
  compactReserveBytes?: number;
  /**
   * Size in bytes of the hostcall region of every process. For ELF64 it starts at `HOSTCALL_REGION_LO` and holds at most 2^47 bytes.
   * For ARM EABI it starts at 0xffff1000 and holds at most 0xf000 bytes. A branch into the region ends the step with a hostcall outcome.
   * The default of zero disables host calls.
   */
  hostcallRegionSize?: number;
  /**
   * armu_linux_config.processors (linux.h): the processors the guest is told of, a whole number from 1 to 64; any other value is a RangeError. Default 1.
   * Only the plain module over a shared memory (`armuser_linux_threads.wasm`) takes more than 1: another module refuses it with an ArmuserError
   * (ERR_ARMUSER_UNIMPL). A restore keeps the processors of the snapshot.
   */
  processors?: number;
  /** Install one controlling terminal on descriptors 0, 1 and 2. Both dimensions are integers from 1 through 65535. Only for start of a program. */
  stdioPty?: { rows: number; columns: number };
  /** Guest and host descriptor pairs installed before stdioPty. A new host stream is read/write and owned by the run. */
  fds?: readonly (readonly [fd: number, hostFd: number])[];
}

/**
 * An ELF core file to start from (include/armuser/diagnostics.h, "Starting from a core file"): its size in bytes, and `read`, which returns the `length`
 * bytes at `offset` of the file in a Uint8Array of that length, synchronously. The run reads the headers and the notes when it starts and a page when
 * the guest first touches it, so `read` must answer for as long as the session lives; a throw or a wrong length is a failure of the host.
 */
export interface CoreFile {
  size: number | bigint;
  read(offset: bigint, length: number): Uint8Array;
}
/** What `start` takes to start from a core file instead of a program: `core` in place of `elf`, `argv` and `env`, which the core holds. */
export interface CoreStartOptions extends Omit<StartOptions, 'elf' | 'path' | 'argv' | 'env' | 'cwd' | 'stdioPty' | 'fds'> {
  core: CoreFile;
}

/**
 * The registers of a thread that is parked in a host call, read and written in place: the members of `CpuState` of `@armuser/core`, and `bytes`, the 1024 bytes of
 * armu_cpu_state themselves for an embedder that reads many registers of a call (cpu.h has the layout: x[n] at 8 * n, sp at 248, pc at 256,
 * v[n] at 304 + 16 * n, little-endian), a new view at each read. Good until the next `step`; `memRead` and `memWrite` keep it good, though they may grow the memory of the module.
 */
export interface HostcallState extends CpuState {
  readonly bytes: DataView;
}

/** A host call of the guest (linux.h, "Host calls"): what `Session.hostcall()` returns after an outcome of kind 'hostcall'. */
export interface HostcallEvent {
  /** The process and the thread that entered the hostcall region. */
  pid: number;
  tid: number;
  /** The address entered. For ARM EABI, bit zero is clear even on a Thumb call. */
  addr: number;
  /** The registers of that thread, as `Session.hostcallState(tid)` gives them; null if the thread is not parked any more. */
  state: HostcallState | null;
}

export interface DriveOptions {
  /**
   * Stop the run once the charges of its steps reach this many. A step charges the instructions the guest ran and 1024 for each system call and
   * each turn of a waiting thread (armu_linux_step in linux.h), so the limit ends a guest that computes, one that makes a system call in every turn of a
   * loop, and one that sleeps on a host with a virtual clock. Default: no limit.
   */
  budget?: number;
  /** Rejects the run with `signal.reason` when it aborts. It is checked between the steps of the run, each of which returns within its budget, and it ends a wait for the host. */
  signal?: AbortSignal;
  /**
   * Answers the host calls of the guest: called for each outcome of kind 'hostcall' with the event and the session. It reads the arguments and writes the result in
   * `event.state` (see `Session.hostcallState`), and the thread goes on when it has returned, or when the promise it returned has resolved. A run whose guest calls
   * the host without this function stops by name. A host call is charged 1024, as a system call is.
   */
  hostcall?: (event: HostcallEvent, session: Session) => void | Promise<void>;
}

/** How `Session.profile` reads the profile. */
export interface ProfileOptions {
  /** Leave the addresses without names. Default false. */
  raw?: boolean;
  /** Empty the profile after it is read. Default false. */
  clear?: boolean;
}

export interface RunOptions extends Omit<StartOptions, 'stdioPty'>, DriveOptions {
  /**
   * Called once the run is over and before the session is freed, with the session and the result: the initial process is still there with the memory it
   * had, so `memoryReport()` and `firstTouch()` see the run as it ended.
   */
  ended?: (session: Session, result: RunOutcome) => void | Promise<void>;
}

/** A mapping of a process, with the fields of one record of /proc/PID/smaps (linux.h, "Memory report"). Sizes are bytes. */
export interface Mapping {
  start: number;
  end: number;
  /** What the guest asked for the mapping (PROT_READ, PROT_WRITE, PROT_EXEC; linux.h, "Protection", says what it holds); the form `Engine.map` of `@armuser/core` takes. */
  prot: { read: boolean; write: boolean; execute: boolean };
  /** MAP_SHARED. */
  shared: boolean;
  /** The offset in the file; 0 for anonymous memory. */
  offset: number;
  /** The path of a file mapping, `[heap]` or `[stack]`, and '' for anonymous memory. */
  name: string;
  sizeBytes: number;
  /** What the process holds for the mapping. */
  rssBytes: number;
  /** What the process holds that no file has; null for a mapping of a file and for a shared one, where the layer does not know it. */
  privateDirtyBytes: number | null;
}

export interface ProcessMemory {
  pid: number;
  /** The sum of the sizes and of the rss of the mappings. */
  mappedBytes: number;
  rssBytes: number;
  /** The memory configured for each process, what it holds now and at most, and what its block has free. */
  memoryBytes: number;
  heldBytes: number;
  peakBytes: number;
  freeBytes: number;
  /** The bytes of decoded code the engine of the process holds (armu_code_cache_bytes). */
  codeCacheBytes: number;
  mappings: Mapping[];
}

export interface MemoryReport {
  run: {
    processes: number;
    mappings: number;
    memoryBytes: number;
    /** Summed over the live processes. */
    heldBytes: number;
    /** The most any one process held at a time. */
    peakBytes: number;
    freeBytes: number;
    codeCacheBytes: number;
    /** The size of the linear memory of the module. */
    wasmMemoryBytes: number;
  };
  /** The live processes, the initial one first. It stays after it exited, with the memory it had then. */
  processes: ProcessMemory[];
}

export interface TouchChain {
  /** 'instruction': pages first touched by an instruction. 'call': pages first touched by a system call, or by the loader (no addresses). 'mmap', 'brk', 'mremap': calls. The set is open: a later release adds members, and a program handles one it does not know. */
  kind: 'instruction' | 'call' | 'mmap' | 'brk' | 'mremap';
  /** Pages, or calls. */
  events: number;
  bytes: number;
  /** The program counter first, then the return addresses of the frame records, up to `firstTouchFrames` of them. */
  addresses: number[];
}

export interface FirstTouch {
  frames: number;
  /** The most distinct chains the record keeps. What would make one more is in `droppedEvents` and `droppedBytes`, and in no chain. */
  chainsMax: number;
  droppedEvents: number;
  droppedBytes: number;
  /** Every page that was first touched, those of the dropped chains too. */
  pages: number;
  chains: TouchChain[];
}

/** Why a run stopped: what `armu_linux_outcome.reason` names (linux.h, ARMU_STOP_*). The set is open: a later release adds reasons, and a program handles one it does not know as a stop. */
export type StopReason = 'unimplemented' | 'deadlock' | 'host' | 'memory' | 'internal';

/** The name of a signal of Linux on AArch64: "SIGTERM", "SIGSEGV", the real-time ones as "SIGRTMIN+2", or "SIG" and the number for one without a name. */
export type SignalName = string;

/**
 * What a step returned (linux.h, `armu_linux_outcome`), as a union on `kind`. The set of kinds is open, but a later kind comes only to a caller that asked
 * for it (an option of `start`, as `hostcallRegionSize` for `hostcall`): a loop written against this release never meets one.
 */
export type Outcome =
  /** The initial process ended with `exit` or `exit_group`; `code` is its status, 0 to 255, as `child_process` reports `status`. */
  | { kind: 'exit'; code: number }
  /** A signal ended the initial process, as `wait(2)` reports a child killed by one: `signal` is its name, `signo` its number, `message` says where a fault happened. */
  | { kind: 'signal'; signal: SignalName; signo: number; coreDumped: boolean; pid: number; message: string }
  /** The run cannot go on: a system call, flag or instruction that is not implemented, a deadlock, a host failure with no errno, no memory. `message` is for people. */
  | { kind: 'stop'; reason: StopReason; message: string; pid: number }
  /** The budget ran out, or a write to swap failed and ended the step early (`Session.setSwapOut`): step again. */
  | { kind: 'yield' }
  /**
   * Every thread of the guest waits: for the host (a read or a write the host answered with EAGAIN, a wait for events on a standard stream), or for a
   * deadline the host's `sleep` did not wait for. `timeoutNs` says for how long, or is null when only the host can end the wait. Call `step` again when
   * that time has passed on the host's clock or the host has something new, or `wait`; a snapshot may be taken meanwhile.
   */
  | { kind: 'wait'; timeoutNs: number | null }
  /**
   * The run needs contents that are not at hand: a page source or a function of the host answered FETCH_FIRST (linux.h, "Fetch"). No guest thread waits and
   * no time of the guest passes. `fetchRequests()` lists what is wanted; `supply` brings it, and the step that asked is made again from its start.
   */
  | { kind: 'fetch' }
  /**
   * A thread of the guest entered the hostcall region (linux.h, "Host calls"); only a run started with `hostcallRegionSize` returns it. The thread is parked,
   * with its registers the embedder's to read and write (`hostcall()`), and the next `step` returns it to the guest unless `hostcallHold` keeps it.
   */
  | { kind: 'hostcall'; pid: number; tid: number; addr: number };

/** What a run ended with: the outcome that ends it (an exit, a signal or a stop), or a yield when `budget` ended it and the session still runs. */
export type RunOutcome = Extract<Outcome, { kind: 'exit' | 'signal' | 'stop' | 'yield' }>;

/** One thing a step wants after a fetch outcome (linux.h, `armu_fetch_request`). `pid` is the process whose step asked. The set is open: a later release adds members, and a program handles one it does not know. */
export type FetchRequest =
  | { kind: 'pages'; block: number; page: number; count: number; pid: number }
  /** `length` bytes at `offset` of the file the host opened by `path` as the host fd `fd`; the range may reach past the end of the file. */
  | { kind: 'file'; fd: number; path: string; offset: number; length: number; pid: number };

/** A mapping of a device of the host that the layer made as `Host.mappable` granted (linux.h, `armu_device_mapping`): `length` bytes at `addr` of the process `pid` map the device `rdev`, `ino` from `offset`. `prot` is the PROT_* of the mapping now. */
export interface DeviceMapping {
  pid: number;
  addr: bigint;
  length: bigint;
  offset: bigint;
  rdev: bigint;
  ino: bigint;
  prot: number;
}

/**
 * The page source of an embedder whose pages are not in memory: resolves to the `count * 4096` bytes of the pages `[page, page + count)` of
 * block `block`, as they were stored, for 1 to 16 pages. `drive` awaits it for every request of pages after a fetch outcome, at most 16 requests
 * at a time and all of them together, keeps what it resolved to until the step that asked has asked again (1 MiB at most), and holds
 * nothing afterwards: what stays in memory beyond that is the embedder's own cache, and its bound. `signal` aborts with the run. A rejection
 * ends `drive` with it: the layer never makes up a page. Each answer is an array of its own: the calls of a round all run before the first
 * answer is copied out. Reading ahead is the embedder's: the layer asks for what a step needs and no more.
 */
export type FetchPages = (block: number, page: number, count: number, signal: AbortSignal) => Promise<Uint8Array>;

/**
 * A copy of the state of a run (include/armuser/linux.h, "Snapshot and restore"). It holds the whole linear memory of the plain module, which
 * is every byte the Linux layer allocates from, the values of the mutable globals the module exports, the handle of the run, and the
 * fingerprint of the build. It does not hold what the host holds: files, their contents and the host's handles. A restore needs an instance of the same
 * build (same fingerprint, refused by name otherwise) and a host over the same files, which reopens the files the run held at the position it kept.
 * A snapshot is trusted as the module is. The checks of its shape, fingerprint and process tree cannot validate arbitrary linear memory.
 * Restore only snapshots that came from `snapshot` or `save` and were kept where nobody else writes.
 */
export interface Snapshot {
  format: 1;
  /** The SHA-256, in hex, of the bytes of the module the snapshot was taken from. */
  fingerprint: string;
  memory: Uint8Array;
  globals: [name: string, value: number | bigint][];
  /** The handle of the run, opaque; a bigint in a memory64 module. */
  handle: number | bigint;
  /** A host stop returned by `drive` itself. Its diagnostic lives outside the module. */
  driverStop?: { message: string; pid: number };
}

/** What `snapshot` and `save` take. */
export interface SnapshotOptions {
  /** Drop the decoded code before the copy. Default false. */
  dropCodeCache?: boolean;
}

/** A snapshot without its all-zero 4096-byte pages: `pages` holds each other page by number. `dense` is its inverse. */
export interface SparseSnapshot extends Omit<Snapshot, 'memory'> {
  /** The size of the memory in bytes. */
  size: number;
  pages: [number, Uint8Array][];
  /** The bytes the pages hold. `restore` refuses a snapshot whose pages hold another number. */
  bytes: number;
}

/**
 * A sparse snapshot whose pages arrive, as a stream of a stored snapshot delivers them: `restore` writes each into the memory when it comes and keeps
 * none, so the memory of the module is the only copy. A page is read during the step of the iteration that yields it, so the iterable may reuse its buffer.
 */
export interface ArrivingSnapshot extends Omit<SparseSnapshot, 'pages' | 'bytes'> {
  pages: AsyncIterable<[number, Uint8Array]>;
  /** The bytes the pages hold. When given, `restore` refuses a stream that yields another number of pages (a stream that was cut short) with an ArmuserError (ERR_ARMUSER_FORMAT). */
  bytes?: number;
}

/**
 * A snapshot that leaves the guest pages out (include/armuser/linux.h, "Compact snapshot and the page source"), in the stored format 'compact-1',
 * which `@armuser/linux` describes byte for byte at `compactSnapshot`. `head` is what a restore needs at once: the build fingerprint, the memory the
 * layer keeps, and the index of the groups. `groups` holds the guest pages, in groups of adjacent pages, which only the page source reads: store
 * the two together or apart. Trusted as a `Snapshot` is.
 */
export interface CompactSnapshot {
  format: 'compact-1';
  head: Uint8Array;
  groups: Uint8Array;
}

/** What `Session.compactSnapshot` takes. */
export interface CompactOptions {
  /** The 4096-byte pages stored together as one group: 1, 2, 4, 8 or 16. Larger groups compress better and make the page source read more for one page. Default 4. */
  groupPages?: 1 | 2 | 4 | 8 | 16;
  /**
   * Compresses one group: returns a raw deflate stream (RFC 1951, no wrapper) of `pages`, as `zlib.deflateRawSync` of Node does. A group is stored
   * deflated where that is shorter. Default: none, and every group is stored as its pages. With `deflate`, `inflate` is required.
   */
  deflate?: (pages: Uint8Array) => Uint8Array;
  /** The inverse, for the session that goes on: the `size` bytes that the raw deflate stream `bytes` inflates to, as `zlib.inflateRawSync` of Node does. */
  inflate?: (bytes: Uint8Array, size: number) => Uint8Array;
}

/**
 * The function that gives guest pages back to a run that was restored from a compact snapshot: the `count * 4096` bytes of the pages
 * `[page, page + count)` of block `block`, as they were stored. It is called synchronously inside a step (and by `setResidentLimit`), for
 * 1 to 16 pages at a time, and the bytes are read before the next call, so it may return a view of a buffer it reuses. If it throws, the step
 * ends as with a host function that throws. Whether it inflates from bytes held in memory or reads elsewhere is the embedder's choice.
 * A source that holds only a part of the pages (a bounded cache) returns FETCH_FIRST for the others: the step ends with a fetch outcome, and the
 * source is asked again when the embedder has stepped again.
 */
export type PageSource = (block: number, page: number, count: number) => Uint8Array | typeof FETCH_FIRST;

/** What the page source of a run has done (linux.h, `armu_page_source_totals`). Sizes are bytes; the counts begin at the compact snapshot. */
export interface PageSourceTotals {
  /** The blocks the source serves. */
  blocks: number;
  /** The guest pages of all processes that have memory now. */
  residentBytes: number;
  /** The most `residentBytes` was at a time. */
  residentPeakBytes: number;
  /** The resident limit; 0 is none. */
  residentLimitBytes: number;
  /** The pages that are in the source and have no memory. */
  sourceBytes: number;
  /** Pages the source gave the guest; one that was evicted and brought in again counts again. */
  pagesBroughtIn: number;
  pagesEvicted: number;
  /** Calls of the page source, those that compare a page of a lazy area before its eviction included. */
  sourceCalls: number;
  /** Evictions that ended with more resident than the limit: the other pages had been stored to, or the step that asked needed them. */
  evictionsAboveLimit: number;
  /** The part of `sourceBytes` the run wrote out through its `SwapOut`; 0 without swap. */
  swapBytes: number;
  /** Pages the `SwapOut` took; a page written out again counts again. */
  pagesSwappedOut: number;
  /** Calls of the `SwapOut` that failed: their pages stayed resident. */
  swapOutFailures: number;
}

/**
 * The place a run writes pages to (linux.h, "Swap"): keeps `bytes`, the `count * 4096` bytes of the pages `[page, page + count)` of `block`, and
 * returns true once it holds them, synchronously. Anything else, a throw included, is a failure that keeps the pages resident. The run's
 * `PageSource` must give back, for `(block, page)`, the bytes last written there: the blocks written are numbered from `PageSourceTotals.blocks`
 * on, one for each process that writes, and are never those of the compact snapshot. A block of a process that ended serves the next one.
 * It must give written blocks at once, never `FETCH_FIRST`: a fork reads them inside the step and would stop the run by name.
 */
export type SwapOut = (block: number, page: number, count: number, bytes: Uint8Array) => boolean;

/**
 * A connection from outside the run to a socket the guest listens at (include/armuser/linux.h, "Connections from outside"): the client's end, as two
 * streams of bytes. `readable` gives what the guest writes and closes when the guest ends its writing or closes; it fails with an ArmuserError whose
 * `code` is "ECONNRESET" when the guest resets the connection. Closing `writable` is the half-close: the guest reads the end and may still answer.
 * Aborting it resets the connection. A write resolves once the layer holds its bytes, which is at most 65536 bytes ahead of the guest's reads, and
 * fails with an ArmuserError whose `code` is "EPIPE" once the guest closed. The bytes move between two steps of the session.
 */
export interface Connection {
  readable: ReadableStream<Uint8Array>;
  writable: WritableStream<Uint8Array>;
}

/** What `Session.attachWorkers` takes as a worker: anything that posts a message with a transfer list, as a Node `Worker`, a web `Worker` and a `MessagePort` do. The list holds one MessagePort, which the worker answers on. */
export interface WorkerLike {
  postMessage(message: unknown, transfer: never[]): void;
}
/** The options of `Session.attachWorkers` and `detachWorkers`. */
export interface AttachWorkersOptions {
  /** How long to wait for the workers to attach or to leave, in milliseconds; 10000 by default. */
  timeoutMs?: number;
}

/** Linux termios2. The control characters occupy 19 bytes. Speeds are in bits per second. */
export interface Termios2 {
  c_iflag: number;
  c_oflag: number;
  c_cflag: number;
  c_lflag: number;
  c_line: number;
  c_cc: Uint8Array;
  c_ispeed: number;
  c_ospeed: number;
}

/** The master of the guest's controlling terminal. Calls run between steps. */
export interface PtyMaster {
  /** Accepts a prefix of at most 4096 bytes. Keep the suffix and retry it after ready() if the count is zero. */
  write(bytes: Uint8Array): number;
  /** Resolves when input fits. Rejects on close, run end or session failure. */
  ready(): Promise<void>;
  /** Echo and guest output, copied on demand through the last visible byte. Cancellation closes the master. */
  readonly readable: ReadableStream<Uint8Array>;
  /** Changes the window size in cells and signals the foreground group on change. */
  resize(rows: number, columns: number): void;
  /** Returns a copy of the current slave settings. */
  getattr(): Termios2;
  /** Applies the settings immediately without flushing queued input. */
  setattr(attributes: Termios2): void;
  /** Hangs up the terminal and discards any unread bytes. */
  close(): void;
}

/** A run in progress. A program receives a session and does not implement or subclass it; a later release adds members. */
export interface Session extends Disposable {
  /**
   * "running"; "saving" while the function of `save` has not settled; "saved" once it resolved; "failed" once an exception left a step (a HostError
   * or any other exception of a host function, or a trap of the module): the module stopped in the middle of a call, so nothing runs or copies it
   * again; "freed" after `free`. `step` and `snapshot` need "running".
   * While a step runs, which is when a host function is called, every method except `notify`, `connect`, `charged` and `state` throws an ArmuserError (ERR_ARMUSER_BUSY): they
   * are for between two steps. `notify` and `connect` are what a host function may call. The set of states is open: a later release adds members, and a program handles one it does not know.
   */
  readonly state: 'running' | 'saving' | 'saved' | 'failed' | 'freed';
  /** The fingerprint of the build, or null for a module that could not be hashed. */
  readonly fingerprint: string | null;
  /**
   * One step: runs the guest until its charges reach `budget` (default 0: no limit) and returns the outcome. It returns within the budget whatever the
   * guest does: instructions are charged, and 1024 for each system call and each turn of a waiting thread. After an exit, a signal or a stop every later
   * step returns the same outcome. This includes a stop from `drive`, even after restore.
   * Throws an ArmuserError (ERR_ARMUSER_STATE) if the session is not running, one (ERR_ARMUSER_INTERNAL) when an attached
   * worker overflowed its stack (`attachWorkers`), which fails the session, and a RangeError unless `budget` is a whole number from 0 to 4294967295.
   * On replay, stop at the next recorded step or sooner if the budget runs out. A hostcall outcome exposes the parked
   * registers until the next step supplies the recorded answer. With no recorded step left and no final outcome, throws ERR_ARMUSER_STATE.
   */
  step(budget?: number): Outcome;
  /** After a step that returned a wait: waits as the host of the session waits (`DriveHooks.wait`), until the time of the outcome has passed or something new has come. Rejects with `signal.reason` when it aborts. */
  wait(signal?: AbortSignal): Promise<void>;
  /** After a step that returned a fetch: brings what `fetchRequests()` lists (`fetchPages` of `restore`, `DriveHooks.supplyFile`), all together. Rejects with an ArmuserError when nobody can bring a request, and with `signal.reason` when it aborts. */
  supply(signal?: AbortSignal): Promise<void>;
  /**
   * armu_linux_charged: what the last `step` was charged, as its budget counts, with 1024 for the host call that ended it. A step that returns before
   * its budget (a hostcall, a wait or a fetch) may have run the guest for most of it: an embedder that limits a guest over many steps adds
   * this. 0 before the first step and once the session is not running.
   */
  charged(): number;
  /**
   * Tells the run that the host has something new for a thread that waits for it: from a host function while a step runs (a write of the guest that
   * the embedder answers on standard input at once), or between two steps, where it ends a `wait` or a drive that waits for the host. A `wait` that
   * starts after it and before the next step returns at once.
   */
  notify(): void;
  /**
   * Sends a signal to the run, as a process outside the pid namespace of the guest does (linux.h, armu_linux_send_signal): a handler sees si_pid 0 and
   * si_uid 0. `signal` is a whole number from 0 to 64 or a name as `Outcome` gives it ('SIGTERM', 'SIGRTMIN+3', 'SIG32'); 0 sends nothing and tells whether the
   * target exists. `target.pid` names a process of the run (0 or absent: the initial one) and `target.tid` one of its threads (0 or absent: the process).
   * `target.pgid`, alone, names a process group of the run and the signal goes to every process of it, as kill(2) with a negative pid does; a group is named as getpgid(2) names it. A group whose processes all exited and were not waited for exists.
   * Returns true when the signal was sent, or, for 0, when the target exists: a real-time signal dropped at a full queue and a signal to a process that
   * exited and was not waited for also return true, as kill(2) succeeds. Returns false when the run has ended or the target does not exist.
   * The guest acts on it in the next step, before the target's next instruction; a drive that waits for the host steps again. It ends no wait that blocks
   * inside a step (a host whose sleep blocks, and a `hostcall` function of `drive` whose promise has not settled).
   * Between two steps. Throws a RangeError for a signal that is no whole number from 0 to 64, a pid or tid that is no whole
   * number from 0 to 2147483647 and a pgid that is none from 1 to 2147483647, a TypeError for a name that is none or a value of another type, and for a pgid with a pid or tid, and an ArmuserError: ERR_ARMUSER_STATE when the session is not running, ERR_ARMUSER_UNIMPL for a module without the entry.
   * SIGSTOP stops the process. SIGCONT resumes it even when blocked or ignored. SIGKILL ends a stopped process.
   */
  sendSignal(signal: number | SignalName, target?: { pid?: number; tid?: number; pgid?: number }): boolean;
  /**
   * Connects to the socket the guest listens at, at the wildcard address or a loopback address, as a client on the guest's own machine: the guest
   * accepts a connection from 127.0.0.1 (or ::1) and a port the layer chooses. Resolves once the connection is in the queue of the listener, waiting
   * while that queue is full; rejects with an ArmuserError whose `code` is "ECONNREFUSED" when no socket listens at the port (a server that has not
   * started yet: try again after the guest has run). Something must step the session meanwhile: `drive`, which a connection wakes, or `step`.
   * A connection is not in a snapshot: after `restore` the guest reads a reset on it, and `save` and `free` fail its streams.
   * Rejects with a RangeError unless `port` is a whole number from 1 to 65535, and, instead of throwing, when the session is not running.
   */
  connect(port: number): Promise<Connection>;
  /**
   * What the memory of the run is made of (include/armuser/linux.h, "Memory report"): for each live process its mappings with the fields of smaps, and its
   * totals, and the totals of the run. Between two steps. Computed when asked, so it costs nothing before, and it is the same after a snapshot and a restore.
   */
  memoryReport(): MemoryReport;
  /** The record of first touches (linux.h, "First touch"), or null for a run started without `firstTouchFrames`. */
  firstTouch(): FirstTouch | null;
  /**
   * The profile of the run (diagnostics.h, "Profile") as the bytes of pprof's profile.proto, not compressed, which `go tool pprof` and Perfetto open: or null
   * for a run started without `profilePeriod`. Between two steps, and after the run ended. Its functions are named from the symbol tables of the ELF files
   * the guest mapped (`symbolizeProfile` of `@armuser/linux/diagnostics`), read through the host as the guest would read them, and the program the run
   * started with from its bytes; `raw` leaves the addresses alone, for a symbolizer of your own. Each call reads the files again within a total byte budget. Further files use their name
   * and offset. `clear` empties the profile once it is read and named (armu_linux_profile_clear), so a long run is taken in windows.
   */
  profile(options?: ProfileOptions): Uint8Array | null;
  /** After an outcome of kind 'hostcall': the event (armu_linux_hostcall), or null when no step has returned one. Between two steps. Throws an ArmuserError (ERR_ARMUSER_STATE) on a session that is not "running". */
  hostcall(): HostcallEvent | null;
  /**
   * armu_linux_hostcall_state_ptr: the registers of the thread `tid`, which is parked in a host call, read and written in place; null for any other
   * thread. For ARM EABI the low 32 bits of x0 to x3 hold the first four integer argument words. Read further words at sp.
   * Write an integer result with `setX(0, value)`. Resume copies back r0 to r12, sp, LR (x14) and Q0 to Q15. The other fields are read-only.
   * For AArch64 the arguments are in x0 to x7, the result goes to x0 and pc already holds the return address.
   * To call a function of the guest on the thread first, keep pc and x30, write the arguments, the function to pc and an address of the region to x30,
   * and step: its return is one more outcome of kind 'hostcall', at that address (linux.h has the rules). The object is good until the next `step`; ask again after each.
   */
  hostcallState(tid: number): HostcallState | null;
  /** armu_linux_hostcall_hold: keeps the parked thread `tid` out of the steps that follow, until `hostcallResume`. False for a thread that is not parked. */
  hostcallHold(tid: number): boolean;
  /** armu_linux_hostcall_resume: the parked thread `tid` goes on at its next turn, from its registers as they are. False for a thread that is not parked. */
  hostcallResume(tid: number): boolean;
  /**
   * armu_linux_mem_read: copies guest memory of the process `pid` at `addr` into `bytes` and returns the bytes copied: fewer than `bytes.length` where
   * the memory of the process ends (linux.h, armu_linux_mem_read). Between two steps. Throws a RangeError for a pid that names no live process, and an ArmuserError (ERR_ARMUSER_UNIMPL) for a page that a
   * fetching page source does not give at once: a copy fetches nothing.
   */
  memRead(pid: number, addr: number | bigint, bytes: Uint8Array): number;
  /** armu_linux_mem_write: the same from `bytes` into guest memory; decoded code under the bytes is dropped. */
  memWrite(pid: number, addr: number | bigint, bytes: Uint8Array): number;
  /**
   * armu_linux_core_write (include/armuser/diagnostics.h, "Core file"): writes the state of the process `pid` as an ELF core file, which a debugger
   * opens with the program, and returns its size. The file goes to `sink` in pieces at increasing offsets; the bytes between two pieces are zeros, and
   * the file ends at the size returned, past the last piece. Each piece is a copy. Between two steps, also of a process a signal killed until the next
   * step. Pages a page source holds are read without bringing them in. Throws a RangeError for a pid that names no process of the run, an ArmuserError
   * (ERR_ARMUSER_UNIMPL) for an ARM EABI process or a page that a fetching page source does not give at once, and what `sink` throws, which ends the file there.
   */
  writeCore(pid: number, sink: (offset: bigint, bytes: Uint8Array) => void): bigint;
  /**
   * Releases the process handle of the module. With workers attached (`attachWorkers`) it takes them back first, blocking until none is attached. Throws
   * an ArmuserError (ERR_ARMUSER_TIMEOUT) if one has not left within 10 seconds: the workers have then been asked to leave, those whose message was
   * not yet taken will not attach, the session is still running and a later free tries again. Throws an ArmuserError (ERR_ARMUSER_INTERNAL) when a worker
   * overflowed its stack: the session has failed, and a second free ends it. An `attachWorkers` or `detachWorkers` still in progress does not hold free
   * back: free takes every worker back, the one being attached included, and the call in progress then neither calls the module nor posts again
   * (`attachWorkers` rejects, `detachWorkers` resolves). So free cleans up after an error whatever is still pending.
   */
  free(): void;
  /** Calls `free()` at scope exit. */
  [Symbol.dispose](): void;
  /**
   * Hands the run to `workers`, which then run its guest threads beside the thread that steps it, and resolves once the run counts every one of them
   * (armu_linux_workers_attached). A worker is a Node `Worker` of worker_threads, a web `Worker` or a `MessagePort`: the embedder makes it and it stays the
   * embedder's. Its script is `import '@armuser/linux/worker';`, which answers the message posted here and ignores the embedder's own; at the other end of a
   * MessagePort, `answerAttach` of that entry does. Workers attach between steps, or while `drive` runs; a step goes on with the workers it has.
   * Only a session of `armuser_linux_threads.wasm` takes workers, and only on a thread that can block, so a page steps it in a worker, not on its main
   * thread. The guest sees `processors` of `start`, whatever the number of workers. A run with a page source, a fetch, a resident limit, `exactBudget`,
   * first touches, a hostcall region or more than one process runs its threads on the stepping thread alone.
   * The embedder keeps each attached worker's thread alive until `detachWorkers` or `free` has resolved: a worker whose thread is terminated, or traps,
   * while it is attached never leaves, the next step that stops the workers blocks forever, and the session cannot be freed (linux.h, armu_linux_worker_run).
   * Rejects with an ArmuserError, the workers of this call taken back, except that a worker of the call that entered stays attached when the taking back runs out of time,
   * and the workers attached before still attached (a worker of the call that did
   * attach makes every worker leave and those attached before attach again; one of them that has not attached again in time is let go, and the
   * board keeps only the workers attached and those still on their way, which a later attach, detach or snapshot lets go once they are done): ERR_ARMUSER_UNIMPL for a module without a shared memory, a thread that cannot block,
   * or when shared memory cannot be posted (crossOriginIsolated is false or the SharedArrayBuffer constructor is unavailable);
   * ERR_ARMUSER_BUSY past 64 workers, or while another attach or detach of the session runs; ERR_ARMUSER_STATE for a session that is not running;
   * ERR_ARMUSER_TIMEOUT when a worker has not attached within `timeoutMs`
   * (default 10000), which a worker whose script is not that entry, or whose message was not delivered, gives (when a worker of the call attached, taking
   * the workers back and attaching the others again takes up to `timeoutMs` more, so the call settles within about twice `timeoutMs`); ERR_ARMUSER_INTERNAL for a worker
   * that refused the message (a worker of another release) or trapped, and for one that overflowed its stack into the memory of the run, which fails
   * the session. What a worker's `postMessage` throws, after the workers of the call are taken back. A TypeError for a worker without
   * postMessage, a RangeError unless `timeoutMs` is a positive number.
   */
  attachWorkers(workers: readonly WorkerLike[], options?: AttachWorkersOptions): Promise<void>;
  /**
   * Asks the attached workers to leave and resolves once none is attached: each is then back in its event loop, and attaches again to this session or another.
   * Snapshots need none attached. Nothing to do resolves at once. Rejects with an ArmuserError: ERR_ARMUSER_TIMEOUT when a worker has not left within
   * `timeoutMs` (default 10000), ERR_ARMUSER_BUSY while another attach or detach of the session runs, ERR_ARMUSER_STATE for a session that failed,
   * before or during the call, whose workers cannot be asked and are terminated by the embedder, and ERR_ARMUSER_INTERNAL when a worker overflowed its stack into the memory of
   * the run, which fails the session.
   */
  detachWorkers(options?: AttachWorkersOptions): Promise<void>;
  /**
   * Copies the state of the run. Throws an ArmuserError (ERR_ARMUSER_FINGERPRINT) if the build is not known, and one (ERR_ARMUSER_STATE) while workers are attached to the run, and one (ERR_ARMUSER_INTERNAL) when a worker that left is found with its stack canary changed, which fails the session. With `dropCodeCache` the decoded code of the
   * guest is dropped first (include/armuser/linux.h, `armu_linux_drop_code_cache`): the snapshot has fewer non-zero bytes, and the run, or its restore, decodes
   * again what it executes, which costs its first steps some milliseconds. The default is false.
   */
  snapshot(options?: SnapshotOptions): Snapshot;
  /**
   * Takes a snapshot and passes it to `store`. The session is stopped from the call until `store` has resolved, and stays stopped: `step` throws. If `store`
   * throws or rejects, the session is running as it was and the returned promise rejects with the same error, so a snapshot that was not stored costs nothing.
   * Throws as `snapshot` does, ERR_ARMUSER_INTERNAL included, and the session then has failed. The snapshot is a copy, valid after `store` returns.
   */
  save(store: (snapshot: Snapshot) => void | Promise<void>, options?: SnapshotOptions): Promise<void>;
  /**
   * A compact snapshot of the run: what the layer keeps, and the guest pages apart, for a `restore` whose instance begins with the kept memory alone
   * and gets a page when the run first touches it. Only a session of the plain module started with `compactReserveBytes`. The decoded code is dropped.
   * The session goes on afterwards as a restore of the snapshot does, reading its pages from the returned snapshot, which must be kept for as long
   * as the session steps; it has no second compact snapshot. Throws an ArmuserError by name, the session running as it was except for ERR_ARMUSER_INTERNAL: ERR_ARMUSER_STATE for a session that is not running, a run
   * that has ended, one without the reserve, one that has a page source already, or one that workers are attached to; ERR_ARMUSER_NOMEM when the kept memory outgrew the reserve or there is no memory;
   * ERR_ARMUSER_UNIMPL for a build without a compact snapshot, a module that exports a mutable global (`armuser_linux_threads.wasm` does), or a run
   * that records first touches; ERR_ARMUSER_INTERNAL when a worker that left is found with its stack canary changed, which fails the session.
   */
  compactSnapshot(options?: CompactOptions): CompactSnapshot;
  /**
   * The resident limit of a run that has a page source, in bytes; 0 is none, the default. Above it the layer evicts, inside a step, at its end and at
   * this call, pages that hold what the page source gave for them and were not stored to since (a page of a lazy area: that still equal what the
   * source returns, which it asks to compare), and brings them in again when they are touched. Pages the run stored to stay, so the resident bytes
   * can stay above the limit (PageSourceTotals.evictionsAboveLimit); inside a step they grow by a sixteenth of the limit (64 KiB to 1 MiB) before an
   * eviction, and by what one stretch or system call holds; no access fails or waits because of it. Throws an ArmuserError (ERR_ARMUSER_STATE) for a run
   * without a page source, and a RangeError unless `bytes` is a multiple of 1048576 from 0 to 4293918720.
   */
  setResidentLimit(bytes: number): void;
  /**
   * Swap: with it the resident limit also takes the pages the run stored to, and those that never were in the page source (fresh memory, the
   * break, the stack), writing them out through `swapOut` first; a later touch brings them back through the page source. Resident bytes can still
   * exceed the limit after a step if a swap write fails or the step has to keep pages while it waits for a fetch; a step with a failed write
   * that ends above the limit inside it yields before its budget, so that there is a chance to make room. A snapshot of the run holds
   * what is written out only in the store: keep a copy of its written blocks with it. Throws an ArmuserError (ERR_ARMUSER_STATE) for a run
   * without a `pageSource` function (one restored with `fetchPages` alone too).
   */
  setSwapOut(swapOut: SwapOut): void;
  /** What the page source of the run has done, or null for a run without one. Between two steps. */
  pageSourceTotals(): PageSourceTotals | null;
  /**
   * armu_linux_jit_stats: the counters of compiled code of the engines of the run, those of the processes that have gone included (linux.h, "Compiled code").
   * Between two steps. Throws an ArmuserError (ERR_ARMUSER_UNIMPL) where the module has no compiled code.
   */
  jitStats(): JitStats;
  /** After an outcome of kind 'fetch': what the step wants, 1 to 16 requests; an empty list after any other result. Between two steps. Throws an ArmuserError (ERR_ARMUSER_UNIMPL) where the module does not fetch. */
  fetchRequests(): FetchRequest[];
  /** armu_linux_device_mappings: the mappings of devices of the host that the processes hold, in the order of the process list and by address within a process. Between two steps; read the pages with `memRead` and change them with `memWrite`. Throws an ArmuserError (ERR_ARMUSER_UNIMPL) where the module has no devices of the host. */
  deviceMappings(): DeviceMapping[];
  /** Install an inherited host stream before the first step. A repeated source shares its open description.
   * Out-of-range descriptors give EBADF, occupied slots EEXIST and late calls EPERM. */
  installFd(fd: number, hostFd: number): void;
  /** The master installed by stdioPty or restored with the session, otherwise null. */
  readonly ptyMaster: PtyMaster | null;
}


// A pointer into the memory of the module, or a size_t, as the module hands it over and takes it: a Number of wasm32, a BigInt of memory64.
type Pointer = number | bigint;
type Dyn = Record<string, unknown>;
// What the plain module exports that this file calls, with the prototypes of the entry points of crates/wasm/src/lib.rs: an int32_t or uint32_t is a Number,
// a uint64_t a BigInt, a pointer or a size_t a Pointer, and the handle of a run (the process) a Pointer.
interface Exports {
  memory: WebAssembly.Memory;
  calloc(count: Pointer, size: Pointer): Pointer;
  free(ptr: Pointer): void;
  armu_version(): number;
  // processors is a parameter of the module over a shared memory alone; another module drops it, as WebAssembly drops an argument a function does not declare.
  armu_wasm_linux_new(memMib: number, codeChunkInsns: number, firstTouchFrames: number, exactBudget: number, hostcallRegionSize: bigint, profilePeriod: bigint, profileLimit: bigint, hostDevices: number, uid: number, gid: number, cwd: Pointer, groups: Pointer, groupsLen: number, processors: number): Pointer;
  armu_wasm_linux_new_with_reported_memory?(...args: [...Parameters<Exports['armu_wasm_linux_new']>, bigint]): Pointer;
  armu_wasm_linux_new_with_options?(...args: [...Parameters<Exports['armu_wasm_linux_new']>, bigint, number]): Pointer;
  armu_wasm_linux_exec_source(p: Pointer, size: bigint, strings: Pointer, argc: number, envc: number): number;
  armu_wasm_linux_exec_path(p: Pointer, path: Pointer, strings: Pointer, argc: number, envc: number): number;
  armu_wasm_linux_step(p: Pointer, budget: number, out: Pointer): number;
  armu_wasm_linux_charged(p: Pointer): bigint;
  armu_wasm_linux_instructions(p: Pointer): bigint;
  armu_wasm_linux_replay_limit?(p: Pointer): Pointer;
  armu_wasm_linux_replay_restore?(p: Pointer): number;
  armu_wasm_linux_pc(p: Pointer): bigint;
  armu_wasm_linux_host_failed?(p: Pointer): void;
  armu_wasm_linux_notify(p: Pointer): void;
  armu_wasm_linux_send_signal?(p: Pointer, pid: number, tid: number, sig: number): number;
  armu_wasm_linux_set_wait_for_signal?(p: Pointer, enabled: number): number;
  armu_wasm_linux_free(p: Pointer): void;
  armu_wasm_linux_after_restore(p: Pointer): number;
  armu_wasm_linux_drop_code_cache(p: Pointer): number;
  armu_wasm_compact_reserve(mib: number): number;
  armu_wasm_linux_block_read(p: Pointer, block: number, page: number, count: number, dst: Pointer): number;
  armu_wasm_linux_set_page_source(p: Pointer): number;
  armu_wasm_kept_end(): Pointer;
  armu_wasm_linux_set_resident_limit(p: Pointer, mib: number): number;
  armu_wasm_linux_set_swap_out(p: Pointer): number;
  armu_wasm_linux_page_source_totals(p: Pointer, out: Pointer): number;
  armu_wasm_linux_set_direct_mmap?(p: Pointer, enabled: number): number;
  armu_wasm_linux_message(p: Pointer): Pointer;
  armu_wasm_linux_install_fd?(p: Pointer, fd: number, hostFd: number): number;
  armu_wasm_linux_pty_master_open_stdio(p: Pointer, rows: number, columns: number): number;
  armu_wasm_linux_pty_master_write(p: Pointer, master: number, buf: Pointer, n: Pointer): number;
  armu_wasm_linux_pty_master_read(p: Pointer, master: number, buf: Pointer, n: Pointer): number;
  armu_wasm_linux_pty_master_poll(p: Pointer, master: number, events: number): number;
  armu_wasm_linux_pty_master_resize(p: Pointer, master: number, rows: number, columns: number): number;
  armu_wasm_linux_pty_master_getattr?(p: Pointer, master: number, out: Pointer): number;
  armu_wasm_linux_pty_master_setattr?(p: Pointer, master: number, input: Pointer): number;
  armu_wasm_linux_pty_master_close(p: Pointer, master: number): number;
  armu_wasm_linux_pty_master_ended?(p: Pointer, master: number, stop: number): number;
  armu_wasm_linux_conn_open(p: Pointer, port: number): number;
  armu_wasm_linux_conn_read(p: Pointer, conn: number, buf: Pointer, n: Pointer): number;
  armu_wasm_linux_conn_write(p: Pointer, conn: number, buf: Pointer, n: Pointer): number;
  armu_wasm_linux_conn_shutdown(p: Pointer, conn: number, how: number): number;
  armu_wasm_linux_conn_close(p: Pointer, conn: number): number;
  armu_wasm_linux_memory_run(p: Pointer, out: Pointer): number;
  armu_wasm_linux_memory_process(p: Pointer, process: number, out: Pointer): number;
  armu_wasm_linux_memory_mappings(p: Pointer, process: number, first: number, out: Pointer, cap: number, total: Pointer): number;
  armu_wasm_linux_memory_mapping_name(p: Pointer, process: number, start: bigint, buf: Pointer, n: number): number;
  armu_wasm_linux_first_touch_totals(p: Pointer, out: Pointer): number;
  armu_wasm_linux_first_touch_chain(p: Pointer, index: number, out: Pointer, addresses: Pointer, cap: number): number;
  armu_wasm_linux_fetch_requests(p: Pointer, first: number, out: Pointer, cap: number, total: Pointer): number;
  armu_wasm_linux_fetch_path(p: Pointer, index: number, buf: Pointer, n: number): number;
  armu_wasm_linux_device_mappings(p: Pointer, first: number, out: Pointer, cap: number, total: Pointer): number;
  armu_wasm_linux_hostcall(p: Pointer, out: Pointer): Pointer;
  armu_wasm_linux_hostcall_state_ptr(p: Pointer, tid: number): Pointer;
  armu_wasm_linux_hostcall_hold(p: Pointer, tid: number): number;
  armu_wasm_linux_hostcall_resume(p: Pointer, tid: number): number;
  armu_wasm_linux_mem_read(p: Pointer, pid: number, addr: bigint, buf: Pointer, n: Pointer): number;
  armu_wasm_linux_mem_write(p: Pointer, pid: number, addr: bigint, buf: Pointer, n: Pointer): number;
  armu_wasm_linux_ioctl_read(p: Pointer, addr: bigint, buf: Pointer, n: Pointer): number;
  armu_wasm_linux_ioctl_write(p: Pointer, addr: bigint, buf: Pointer, n: Pointer): number;
  armu_wasm_linux_core_write(p: Pointer, pid: number, size: Pointer): number;
  armu_wasm_linux_profile_write(p: Pointer, size: Pointer): number;
  armu_wasm_linux_profile_clear(p: Pointer): number;
  armu_wasm_linux_exec_core(p: Pointer, size: bigint): number;
}
// The same entries by the names the session calls them: underscore first, as Emscripten names them.
type Underscored<T> = { [K in keyof T as K extends `armu_wasm_${infer R}` ? `_armu_wasm_${R}` : never]: T[K] };
// What a session drives: the entries, the allocator and the memory view, and what the loader keeps for the run.
interface ModBase extends Underscored<Exports> {
  inStep?: Pointer;
  hostError?: { error: unknown };
  wide: boolean;
  fetchPages: FetchPages | null;
  fetched: { block: number; page: number; count: number; bytes: Uint8Array }[] | null;
  fetchedUsed: boolean;
  pageSource: PageSource | null;
  swapOut: SwapOut | null;
  coreSink?: ((offset: bigint, bytes: Uint8Array) => number) | null;
  // The read function of the core file the session started from (start with core): 0, or an ARMU_ERR_* code.
  coreSource?: ((offset: bigint, dst: Uint8Array) => number) | null;
  // The read function of the program of start, for the call that loads it: 0, or an ARMU_ERR_* code.
  programSource?: ((offset: bigint, dst: Uint8Array) => number) | null;
  // Whether a connection from outside is open (Session.holdsConnection): the host does not sleep inside a step then, and drive decides in waitForHost.
  holdsConnection?: (() => boolean) | null;
  // What the session makes of the 48 bytes of armu_host_ioctl_call that the module hands over: the IoctlCall of Host.ioctl.
  ioctlCall?: ((raw: Uint8Array) => IoctlCall) | null;
  readonly HEAPU8: Uint8Array;
  _malloc(n: number): number;
  _free(ptr: number): void;
  UTF8ToString(ptr: number): string;
}
interface PlainMod extends ModBase {
  memory: WebAssembly.Memory;
  instance: WebAssembly.Instance;
  /** The compiled module, and whether it is the module over a shared memory, whose memory the loader made and imported. */
  module: WebAssembly.Module;
  shared: boolean;
  /** Compiled code (include/armuser/jit.h), for a module built with it, else null. */
  compiled: Compiled | null;
}
interface GlueMod extends ModBase {
  memory?: undefined;
  instance?: undefined;
  module?: undefined;
  shared?: undefined;
  compiled?: undefined;
}
type Mod = PlainMod | GlueMod;
interface Loaded<M> { m: M; fingerprint: string | null; why?: string; compiled?: WebAssembly.Module }
// setImmediate is of Node and of workerd, and not of the lib this package is checked against.
declare function setImmediate(callback: () => void): unknown;

// A size option in bytes: a whole number of MiB from lo to hi, which is what the module takes (in MiB). A value that is not one is refused, never rounded.
const wholeMiB = (name: string, bytes: number, lo: number, hi: number): number => {
  if (!Number.isInteger(bytes) || bytes % 1048576 !== 0 || bytes < lo || bytes > hi) throw new RangeError(`${name} is a multiple of 1048576 from ${lo} to ${hi}`);
  return bytes / 1048576;
};
const SLICE = 1 << 24;   // the budget of one call into the module (linux.h, armu_linux_step). Between two calls the event loop runs, so a signal or a timer can end the run.
// armu_linux_outcome (linux.h): 64 bytes, little-endian. The names of its kinds and stop reasons are those of ARMU_LINUX_* and ARMU_STOP_*, in order.
const OUTCOME_BYTES = 64;
const KINDS: (Outcome['kind'] | undefined)[] = [undefined, 'exit', 'signal', 'stop', 'yield', 'wait', 'fetch', 'hostcall'];
const REASONS: (StopReason | undefined)[] = [undefined, 'unimplemented', 'deadlock', 'host', 'memory', 'internal'];
const ARMU_LINUX_CORE_DUMPED = 1;
// What armu_wasm_linux_exec returns for a refusal (crates/wasm/src/lib.rs): small ids of the module, in the order of the codes of armu_linux_exec.
const EXEC_CODES: (ArmuserErrorCode | undefined)[] = [undefined, 'ERR_ARMUSER_FORMAT', 'ERR_ARMUSER_UNIMPL', 'ERR_ARMUSER_NOMEM', 'ERR_ARMUSER_HOST', 'ERR_ARMUSER_STATE'];
const idNumber = (id: unknown, what: string): number => {
  if (id === undefined) return 0;
  if (typeof id !== 'number' || !Number.isInteger(id) || id < 0 || id > 0x7fffffff) throw new RangeError(`${what} is a whole number from 0 to 2147483647`);
  return id;
};
const groupNumber = (id: number): number => {
  if (typeof id !== 'number' || !Number.isInteger(id) || id < 1 || id > 0x7fffffff) throw new RangeError('pgid is a whole number from 1 to 2147483647');
  return id;
};
/** ARMU_LINUX_HOSTCALL_REGION_LO, 2^47: the first address of the hostcall region of a run started with `hostcallRegionSize`. */
// ARMU_LINUX_HOSTCALL_REGION_LO: the first address of the hostcall region of a run started with hostcallRegionSize (linux.h, "Host calls"). 2 ** 47, written out for the literal type.
export const HOSTCALL_REGION_LO = 140737488355328 as const;
/**
 * ARMU_HOST_FETCH_FIRST of host.h: what `Host.read`, `Host.write` and `Host.ftruncate` return for a file whose contents are not at hand, and what a
 * `PageSource` returns in place of the bytes for pages that are not. Nothing was done; the step ends with a fetch outcome.
 */
// ARMU_HOST_FETCH_FIRST (host.h, "Fetch first"): what read, write and ftruncate of a host, and a page source, return when the contents are not at hand.
export const FETCH_FIRST: -65536 = -65536;
/** ARMU_HOST_NOT_NOW of host.h: what `Host.ioctl` returns when the answer is not ready: the thread waits and the call is made again at its next turn. */
// ARMU_HOST_NOT_NOW (host.h): ioctl only. Like FETCH_FIRST it is negative and no errno.
export const NOT_NOW: -65537 = -65537;
// How many rounds in a row may ask for exactly what the one before them was given, before the run is stopped by name: the layer counts no attempts (linux.h,
// "Fetch"), so a loop of the embedder that gives the wrong bytes, or a layer that does not take them, would otherwise go on for ever.
const FETCH_REPEATS_MAX = 8;
const YIELD_MS = 4;   // drive gives the event loop a turn once this many milliseconds of run time have passed since the last one
const CALL_COST = 1024;   // ARMU_LINUX_CALL_COST: what a step is charged for a system call or the turn of a waiting thread
const PROCESSORS_MAX = 64;   // armu_linux_config.processors: above 64 is ARMU_ERR_ARG (linux.h)

// A pointer or a size that comes out of the module, as a Number. A wasm32 module hands an i32 over as a signed Number, so an address at or above 2 GiB
// arrives negative: it is the unsigned value that indexes the memory. A memory64 module hands over a BigInt.
const address = (v: Pointer): number => (typeof v === 'bigint' ? Number(v) : v >>> 0);
import type { Head } from './compact.js';
import { COMPACT_FORMAT, GROUP_PAGES, PAGE, SNAPSHOT_FORMAT, groupSource, isZero, parseHead, writePages } from './compact.js';
import { CpuStateImpl, STATE_SIZE } from '@armuser/core/cpu_state';
import { ArmuserError, HostError } from './error.js';
import { moduleRefusal } from '@armuser/core/module_version';
import { PACKAGE_VERSION } from './version.js';
import { copyingImports, decodeText, importsMemory, instantiateShared, keepSharedRun, type SharedExports } from './shared.js';
import { attachWorkers, checkStacks, detachWorkers, releaseWorkers, workersPending } from './workers.js';
import { signalName, signalNumberFrom } from './signals.js';
import { nameProfile } from './profile_symbols.js';
import { buildId, SYMBOL_FILE_BYTES_MAX as MAPPED_FILE_MAX } from './elf_symbols.js';
export { ArmuserError, HostError };
export type { ArmuserErrorCode } from './error.js';
const isHostError = (e: unknown): e is Error => e instanceof HostError || (e as { name?: unknown } | null | undefined)?.name === 'HostError';

// The module as a compiled WebAssembly.Module and, when the bytes were available, their fingerprint.
async function compile(module: ModuleSource, given: string | undefined): Promise<{ compiled: WebAssembly.Module; fingerprint: string | null; why?: string }> {
  // A compact snapshot stores the fingerprint as 32 bytes and a restore compares its lowercase hex, so any other spelling would make a snapshot that no restore accepts.
  if (given !== undefined && !(typeof given === 'string' && /^[0-9a-f]{64}$/.test(given))) throw new TypeError('the fingerprint option is 64 lowercase hex digits (the result of fingerprint(bytes))');
  if (module instanceof WebAssembly.Module) return { compiled: module, fingerprint: given ?? null };
  let bytes: Uint8Array;
  if (module instanceof ArrayBuffer) {
    bytes = new Uint8Array(module);
  } else if (ArrayBuffer.isView(module)) {
    bytes = new Uint8Array(module.buffer, module.byteOffset, module.byteLength);
  } else {
    let response: Response;
    if (typeof module === 'string' || (typeof URL === 'function' && module instanceof URL)) {
      try { response = await fetch(module); }
      catch (cause) { throw new ArmuserError('ERR_ARMUSER_MODULE', 'could not fetch the module', { cause }); }
    } else if (typeof (module as Response)?.arrayBuffer === 'function') response = module as Response;
    else throw new TypeError('module is bytes, a URL, a Response or a WebAssembly.Module');
    if (response.ok === false) throw new ArmuserError('ERR_ARMUSER_MODULE', `could not read the module: ${response.status}`);
    try { bytes = new Uint8Array(await response.arrayBuffer()); }
    catch (cause) { throw new ArmuserError('ERR_ARMUSER_MODULE', 'could not read the module', { cause }); }
  }
  const compiled = await WebAssembly.compile(bytes as BufferSource);
  // The bytes are held, so they are the authority: a given fingerprint is only checked against them. A runtime without crypto.subtle cannot check, and
  // takes the given one.
  let hashed: string;
  try {
    hashed = await fingerprint(bytes);
  } catch (e) {
    if (e instanceof ArmuserError && e.code === 'ERR_ARMUSER_FINGERPRINT') return { compiled, fingerprint: given ?? null, why: e.message };
    throw e;
  }
  if (given !== undefined && given !== hashed) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', `the fingerprint option is not the SHA-256 of the module (option ${given}, module ${hashed})`);
  return { compiled, fingerprint: hashed };
}

// The imports of the plain module are the host table, as the module "armuser_host" (crates/wasm/src/lib.rs): each function is the armu_host function without
// its user argument, with a pointer and a size as i32 in a wasm32 module and as i64 in a memory64 one, and a 64-bit value as i64. The host gets a view of
// the module's memory for each buffer, valid during the call. The module over a shared memory imports its memory too, as env.memory, which the loader
// makes, and its host functions get copies of the buffers (shared.ts).
async function instantiatePlain(compiled: WebAssembly.Module, host: Host & DriveHooks, reserveMiB = 0): Promise<PlainMod> {
  let memory!: WebAssembly.Memory;
  const view = (ptr: Pointer, len: Pointer): Uint8Array => new Uint8Array(memory.buffer, address(ptr), address(len));
  const imports = {
    armu_host_read: (fd: number, buf: Pointer, n: Pointer) => host.read(fd, view(buf, n)),
    armu_host_write: (fd: number, buf: Pointer, n: Pointer) => host.write(fd, view(buf, n)),
    armu_host_seek: (fd: number, offset: bigint, whence: number) => host.seek(fd, offset, whence),
    armu_host_close: (fd: number) => host.close(fd),
    armu_host_open: (path: Pointer, len: Pointer, flags: number, mode: number) => host.open(view(path, len), flags, mode),
    armu_host_stat_path: (path: Pointer, len: Pointer, flags: number, out: Pointer) => host.stat(view(path, len), flags, view(out, 96)),
    armu_host_fstat: (fd: number, out: Pointer) => host.fstat(fd, view(out, 96)),
    armu_host_readdir: (fd: number, buf: Pointer, n: Pointer) => host.readdir(fd, view(buf, n)),
    armu_host_clock: (id: number) => host.clock(id),
    armu_host_random: (buf: Pointer, n: Pointer) => host.random(view(buf, n)),
    armu_host_mkdir: (path: Pointer, len: Pointer, mode: number) => host.mkdir(view(path, len), mode),
    armu_host_unlink: (path: Pointer, len: Pointer, flags: number) => host.unlink(view(path, len), flags),
    armu_host_rename: (from: Pointer, fromLen: Pointer, to: Pointer, toLen: Pointer) => host.rename(view(from, fromLen), view(to, toLen)),
    armu_host_utimens: (path: Pointer, len: Pointer, flags: number, atime: bigint, mtime: bigint) => host.utimens(view(path, len), flags, atime, mtime),
    armu_host_readlink: (path: Pointer, len: Pointer, buf: Pointer, n: Pointer) => host.readlink(view(path, len), view(buf, n)),
    // What host.h gives for a table without sleep, poll and link: -11 is ARMU_ERRNO_EAGAIN (the host does not sleep), every event asked is
    // ready, and -38 is ARMU_ERRNO_ENOSYS.
    // The embedder that holds a connection of the guest may be what the guest waits for: the sleep is handed back, and drive lets it read before the time passes.
    armu_host_sleep: (ns: bigint) => (host.sleep && !m.holdsConnection?.() ? host.sleep(ns) : -11),
    armu_host_chmod: (path: Pointer, len: Pointer, flags: number, mode: number) => host.chmod(view(path, len), flags, mode),
    armu_host_fchmod: (fd: number, mode: number) => host.fchmod(fd, mode),
    armu_host_chown: (path: Pointer, len: Pointer, flags: number, uid: number, gid: number) => host.chown(view(path, len), flags, uid >>> 0, gid >>> 0),
    armu_host_fchown: (fd: number, uid: number, gid: number) => host.fchown(fd, uid >>> 0, gid >>> 0),
    armu_host_symlink: (target: Pointer, targetLen: Pointer, path: Pointer, len: Pointer) => host.symlink(view(target, targetLen), view(path, len)),
    armu_host_link: (from: Pointer, fromLen: Pointer, to: Pointer, toLen: Pointer) => (host.link ? host.link(view(from, fromLen), view(to, toLen)) : -38),
    armu_host_ftruncate: (fd: number, size: bigint) => host.ftruncate(fd, size),
    armu_host_statfs: (path: Pointer, len: Pointer, out: Pointer) => host.statfs(view(path, len), view(out, 96)),
    armu_host_poll: (fd: number, events: number) => (host.poll ? host.poll(fd, events) : events),
    // A host object without the stream functions is a table without them (host.h): -38 is ARMU_ERRNO_ENOSYS.
    armu_host_connect: (kind: number, name: Pointer, len: Pointer) => (host.connect ? host.connect(kind, view(name, len)) : -38),
    armu_host_connect_status: (fd: number) => (host.connectStatus ? host.connectStatus(fd) : -38),
    armu_host_shutdown: (fd: number, how: number) => (host.shutdown ? host.shutdown(fd, how) : -38),
    // The datagram functions likewise.
    armu_host_open_datagram: (kind: number) => (host.openDatagram ? host.openDatagram(kind) : -38),
    armu_host_sendto: (fd: number, name: Pointer, nameLen: Pointer, buf: Pointer, n: Pointer) => (host.sendto ? host.sendto(fd, view(name, nameLen), view(buf, n)) : -38),
    armu_host_recvfrom: (fd: number, name: Pointer, nameLen: Pointer, buf: Pointer, n: Pointer) => (host.recvfrom ? host.recvfrom(fd, view(name, nameLen), view(buf, n)) : -38),
    // The devices of the host: -25 is ARMU_ERRNO_ENOTTY and -19 ARMU_ERRNO_ENODEV, what the layer answers for a table without the function.
    armu_host_ioctl: (fd: number, call: Pointer) => (host.ioctl && m.ioctlCall ? host.ioctl(fd, m.ioctlCall(view(call, 48))) : -25),
    armu_host_mappable: (fd: number, offset: bigint, len: bigint, prot: number) => (host.mappable ? host.mappable(fd, offset, len, prot) : -19),
    armu_host_kill: (call: Pointer): number => {
      if (!host.kill) return -3;
      const v = new DataView(memory.buffer, address(call));
      if (v.getUint32(0, true) < 28) return -5;
      const result = host.kill({
        pid: v.getInt32(4, true),
        sig: v.getUint32(8, true),
        senderPid: v.getInt32(12, true),
        senderUid: v.getUint32(16, true),
        senderEuid: v.getUint32(20, true),
        senderCapKill: v.getUint32(24, true) !== 0,
      });
      return Number.isInteger(result) && result >= -4095 && result <= 0 ? result : -5;
    },
    armu_host_job_change: (pid: number, pgid: number, wstatus: number): number => {
      host.jobChange?.(pid, pgid, wstatus >>> 0);
      return 0;
    },
    armu_host_process_exit: (event: Pointer): number => {
      if (!host.processExit) return 0;
      const at = address(event), v = new DataView(memory.buffer, at);
      const size = v.getUint32(0, true);
      if (size < 72) return 0;
      const name = (offset: number): string => {
        const bytes = new Uint8Array(v.buffer, at + offset, 16);
        const end = bytes.indexOf(0);
        return decodeText(bytes, 0, end < 0 ? bytes.length : end);
      };
      host.processExit({
        size, pid: v.getInt32(4, true), tid: v.getInt32(8, true), wstatus: v.getUint32(12, true),
        signalCode: v.getInt32(16, true), faultAddress: v.getBigUint64(24, true),
        senderPid: v.getInt32(32, true), senderUid: v.getUint32(36, true), comm: name(40), threadComm: name(56),
      });
      return 0;
    },
    // Not of the host table: the page source of a run that has one (linux.h, "Compact snapshot and the page source"; armu_page_source_fn without its
    // user argument). The pages [page, page + count) of the block go to dst. A session without a page source answers a failure, which stops the run
    // by name; a source that throws ends the step as a host function that throws does, and one that returns another number of bytes is a TypeError.
    // FETCH_FIRST goes to the layer as it is: the pages are not at hand (linux.h, "Fetch").
    armu_page_source: (block: number, page: number, count: number, dst: Pointer): number => {
      if (!m.pageSource && !m.fetchPages) return -1;
      // A session with fetchPages and no page source answers FETCH_FIRST for every page that drive has not brought (FetchPages above).
      const bytes = m.pageSource ? m.pageSource(block >>> 0, page >>> 0, count >>> 0) : FETCH_FIRST;
      if (bytes === FETCH_FIRST) {
        const held = m.fetchPages ? broughtPages(m.fetched, block >>> 0, page >>> 0, count >>> 0) : null;
        if (held === null) return FETCH_FIRST;
        view(dst, held.length).set(held);
        return 0;
      }
      if (!(bytes instanceof Uint8Array) || bytes.length !== (count >>> 0) * 4096) throw new TypeError(`the page source returned no ${(count >>> 0) * 4096} bytes for ${count >>> 0} pages`);
      view(dst, bytes.length).set(bytes);
      return 0;
    },
    // Not of the host table either: the sink of the core file the session writes (Session.writeCore).
    armu_core_sink: (offset: bigint, bytes: Pointer, n: Pointer): number => (m.coreSink ? m.coreSink(offset, view(bytes, n)) : ARMU_ERR_HOST),
    armu_program_source: (offset: bigint, dst: Pointer, n: Pointer): number => (m.programSource ? m.programSource(offset, view(dst, n)) : ARMU_ERR_HOST),
    // Nor is the read function of the core file the session started from (start with core).
    armu_core_source: (offset: bigint, dst: Pointer, n: Pointer): number => (m.coreSource ? m.coreSource(offset, view(dst, n)) : ARMU_ERR_HOST),
    // Not of the host table either: the place a run with swap writes pages to (linux.h, "Swap"; armu_swap_out_fn without its user argument). The
    // store gets a copy of the pages [page, page + count) of the block and returns true once it holds them. Anything else, a throw included, is
    // a failure, which keeps the pages resident and loses nothing.
    armu_swap_out: (block: number, page: number, count: number, src: Pointer): number => {
      if (!m.swapOut) return -1;
      // What a round of drive brought of these pages is older than what is written now.
      forgetBrought(m, block >>> 0, page >>> 0, count >>> 0);
      try {
        return m.swapOut(block >>> 0, page >>> 0, count >>> 0, view(src, (count >>> 0) * 4096).slice()) === true ? 0 : -1;
      } catch {
        return -1;
      }
    },
  };
  let m: PlainMod;
  // A module built with compiled code (include/armuser/jit.h) imports the host functions of jit.h from env (compiled.ts).
  const has = compiledFeatures(compiled);
  const jit = has.aot ? new Compiled(has) : null;
  const shared = importsMemory(compiled);
  // Coerce results inside the guard too. An invalid i64 result otherwise throws
  // in the Wasm import adapter after the JavaScript function has returned.
  const guarded = (functions: Record<string, (...args: never[]) => number | bigint>): WebAssembly.ModuleImports =>
    Object.fromEntries(Object.entries(functions).map(([name, call]) => {
      const i64 = name === 'armu_host_seek' || name === 'armu_host_clock';
      const failure = i64 ? BigInt(ARMU_ERR_HOST) : ARMU_ERR_HOST;
      return [name, (...args: never[]) => {
        if (m.hostError) return failure;
        try {
          const value = call(...args);
          return i64 ? BigInt.asIntN(64, value as bigint) : (value as number) | 0;
        } catch (error) {
          if (m.inStep === undefined || !m._armu_wasm_linux_host_failed) throw error;
          m.hostError = { error };
          m._armu_wasm_linux_host_failed(m.inStep);
          return failure;
        }
      }];
    }));
  let instance: WebAssembly.Instance;
  if (shared) {
    const copying = copyingImports(host, () => new Uint8Array(memory.buffer), address);
    ({ instance, memory } = await instantiateShared(compiled, { armuser_host: guarded({ ...imports, ...copying }), env: jit ? jit.imports() : {} }));
  } else {
    instance = await WebAssembly.instantiate(compiled, jit ? { armuser_host: guarded(imports), env: jit.imports() } : { armuser_host: guarded(imports) });
  }
  const x = instance.exports as unknown as Exports & Dyn;
  // Before any other call: a module of another release is not read as if it were this one's.
  if (typeof x.armu_version !== 'function') throw new ArmuserError('ERR_ARMUSER_MODULE', 'the module does not export armu_version: it is not a Linux layer of armuser');
  const refusal = moduleRefusal(x.armu_version() >>> 0, PACKAGE_VERSION);
  if (refusal !== null) throw new ArmuserError('ERR_ARMUSER_MODULE', refusal);
  if (!shared) memory = x.memory;
  // The reserve is set aside before the module has allocated anything, so before the probe below, which calls free (plain.rs, "The areas").
  if (reserveMiB !== 0) {
    if (!x.armu_wasm_compact_reserve) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no compact snapshot');
    const r = x.armu_wasm_compact_reserve(reserveMiB);
    if (r !== 0) throw refused('armu_wasm_compact_reserve', r);
  }
  // Whether the memory is a memory64 one, where a pointer and a size are BigInt at the exports: free(NULL) does nothing in either, and a Number given for an
  // i64 is a TypeError.
  let wide = false;
  try { x.free(0); } catch { wide = true; }
  const big = wide ? BigInt : Number;
  jit?.attach(x as never, wide);
  // The shape of the Emscripten module that the session drives: underscore entry points, _malloc and _free, HEAPU8 and UTF8ToString. calloc and free are
  // the allocator of the module; a pointer is a Number here whatever the width, as with Emscripten's own.
  m = {
    memory,
    instance,
    module: compiled,
    shared,
    wide,
    compiled: jit,
    fetchPages: null,   // the function of restore that fetches pages (drive awaits it after a fetch outcome)
    fetched: null,      // what the last round of drive brought: [{ block, page, count, bytes }], held until the step that asked has run
    fetchedUsed: false, // pages of it were written out since, so they were used
    pageSource: null,   // the page source of the session (restore, Session.compactSnapshot): (block, page, count) => Uint8Array
    swapOut: null,      // the place the session writes pages to (restore, Session.setSwapOut): (block, page, count, bytes) => boolean
    get HEAPU8() { return new Uint8Array(memory.buffer); },
    _malloc: (n: number): number => address(x.calloc(big(1), big(n))),
    _free: (ptr: number): void => x.free(big(ptr)),
    UTF8ToString: (ptr: number): string => {
      const heap = new Uint8Array(memory.buffer);
      let end = ptr;
      while (heap[end] !== 0) end++;
      return decodeText(heap, ptr, end);
    },
  } as PlainMod;
  for (const name of ['new', 'new_with_reported_memory', 'new_with_options', 'exec', 'exec_source', 'exec_path', 'step', 'free', 'message', 'after_restore', 'charged', 'instructions', 'pc', 'replay_limit', 'replay_restore', 'notify', 'send_signal', 'set_wait_for_signal', 'host_failed', 'drop_code_cache', 'set_direct_mmap', ...REPORT]) (m as PlainMod & Dyn)[`_armu_wasm_linux_${name}`] = x[`armu_wasm_linux_${name}`];
  for (const name of [...INBOUND, ...PTY, 'install_fd', 'pty_master_getattr', 'pty_master_setattr', 'pty_master_ended', ...HOSTCALL]) (m as PlainMod & Dyn)[`_armu_wasm_linux_${name}`] = x[`armu_wasm_linux_${name}`];
  for (const name of PAGE_SOURCE) (m as PlainMod & Dyn)[`_armu_wasm_${name}`] = x[`armu_wasm_${name}`];
  for (const name of FETCH) (m as PlainMod & Dyn)[`_armu_wasm_linux_${name}`] = x[`armu_wasm_linux_${name}`];
  return m;
}

// The functions a host table must have (host.h): the others may be absent, and the imports answer for them.
const REQUIRED: (keyof Host)[] = ['read', 'write', 'seek', 'close', 'open', 'stat', 'fstat', 'readdir', 'clock', 'random', 'mkdir', 'unlink', 'rename', 'utimens', 'readlink',
  'chmod', 'fchmod', 'chown', 'fchown', 'symlink', 'ftruncate', 'statfs'];

function load(options: { module: ModuleSource; glue?: undefined; fingerprint?: string }, host: Host & DriveHooks, reserveMiB?: number): Promise<Loaded<PlainMod>>;
function load(options: { module?: ModuleSource; glue?: URL; fingerprint?: string }, host: Host & DriveHooks, reserveMiB?: number): Promise<Loaded<Mod>>;
async function load({ module, glue, fingerprint: given }: { module?: ModuleSource; glue?: URL; fingerprint?: string }, host: Host & DriveHooks, reserveMiB = 0): Promise<Loaded<Mod>> {
  if ((module === undefined) === (glue === undefined)) throw new TypeError('give module: the plain module armuser_linux.wasm');
  // As armu_linux_new refuses a table without a required function: here, by name, and not at the first call of the guest that reaches it.
  const missing = REQUIRED.filter((name) => typeof host?.[name] !== 'function').sort();
  if (missing.length !== 0) throw new TypeError(`the host has no ${missing.join(', ')}`);
  if (glue !== undefined) {
    if (reserveMiB !== 0) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'only the plain module has a compact snapshot: the Emscripten module keeps state in JavaScript');
    const { default: create } = await import(String(glue));
    const m = await create({ host });
    // Emscripten converts the pointers of its own functions, not those of the layer: a memory64 module refuses a null that is a Number.
    try { m._armu_wasm_linux_free(0); } catch { m.wide = true; }
    return { m, fingerprint: null };
  }
  const { compiled, fingerprint: print, why } = await compile(module as ModuleSource, given);
  return { m: await instantiatePlain(compiled, host, reserveMiB), fingerprint: print, why, compiled };
}

// The entry points of the connections from outside the run (linux.h, "Connections from outside"), and the errno numbers they answer with.
// The entry points of the memory report and of the record of first touches (linux.h).
const REPORT = ['memory_run', 'memory_process', 'memory_mappings', 'memory_mapping_name', 'first_touch_totals', 'first_touch_chain'];
// The entry points of the compact snapshot and of the page source (linux.h, "Compact snapshot and the page source"; crates/wasm/src/lib.rs): only the plain module has them.
// The entry points of the list of what a step wants (linux.h, "Fetch"): both modules have them.
const FETCH = ['fetch_requests', 'fetch_path'];
const DEVICE_MAPPINGS_PAGE = 64, DEVICE_MAPPING_BYTES = 64;
const FETCH_REQUESTS_MAX = 16, FETCH_REQUEST_BYTES = 48, FETCH_PAGES = 1;
const PAGE_SOURCE = ['compact_reserve', 'kept_end', 'linux_block_read', 'linux_set_page_source', 'linux_set_resident_limit', 'linux_set_swap_out', 'linux_page_source_totals'];
// The errors of cpu.h that the entry points of the compact snapshot return, by name; what an entry refuses with is an ArmuserError that says which entry and why.
const ARMU_ERR_ARG = -4097, ARMU_ERR_UNIMPL = -4101, ARMU_ERR_STATE = -4105, ARMU_ERR_HOST = -4106;
const ERR_NAMES: Record<string, string> = { '-4097': 'ARMU_ERR_ARG', '-4099': 'ARMU_ERR_NOMEM', '-4100': 'ARMU_ERR_BUSY', '-4101': 'ARMU_ERR_UNIMPL', '-4105': 'ARMU_ERR_STATE', '-4106': 'ARMU_ERR_HOST' };
const ERR_WORDS: Record<string, string> = { '-4097': 'bad argument', '-4099': 'no memory', '-4100': 'busy', '-4101': 'not implemented', '-4105': 'not now', '-4106': 'a host function failed' };
// The loader checks every value before these entries, so ARMU_ERR_ARG from one is the state of the run (linux.h: no reserve, a page source already, a run that ended).
const ERR_CODES: Record<string, ArmuserErrorCode> = { '-4097': 'ERR_ARMUSER_STATE', '-4099': 'ERR_ARMUSER_NOMEM', '-4100': 'ERR_ARMUSER_BUSY', '-4101': 'ERR_ARMUSER_UNIMPL', '-4105': 'ERR_ARMUSER_STATE', '-4106': 'ERR_ARMUSER_HOST' };
// What an entry of the module refuses with: the code of its status; a status without a code is a defect.
const refused = (entry: string, r: number, more = ''): ArmuserError => new ArmuserError(ERR_CODES[r] ?? 'ERR_ARMUSER_INTERNAL', `${entry}: ${ERR_WORDS[r] ?? 'failed'} (${ERR_NAMES[r] ?? r})${more}`);
const HOSTCALL = ['hostcall', 'hostcall_state_ptr', 'hostcall_hold', 'hostcall_resume', 'mem_read', 'mem_write', 'ioctl_read', 'ioctl_write', 'device_mappings', 'core_write', 'exec_core', 'profile_write', 'profile_clear'];
const PTY = ['pty_master_open_stdio', 'pty_master_write', 'pty_master_read', 'pty_master_poll', 'pty_master_resize', 'pty_master_close'] as const;
const INBOUND = ['conn_open', 'conn_read', 'conn_write', 'conn_shutdown', 'conn_close'];
const EAGAIN = 11, EIO = 5, SHUT_RD = 0, SHUT_WR = 1, SHUT_RESET = 3;
const ERRNO: Record<number, string> = { 1: 'EPERM', 5: 'EIO', 9: 'EBADF', 12: 'ENOMEM', 17: 'EEXIST', 22: 'EINVAL', 24: 'EMFILE', 28: 'ENOSPC', 32: 'EPIPE', 104: 'ECONNRESET', 111: 'ECONNREFUSED' };
const CHUNK = 65536;   // what one direction of a connection holds, and the most one call moves
const failure = (r: number, what: string): ArmuserError & { errno: number } => {
  const code = ERRNO[-r] ?? `errno ${-r}`;
  return Object.assign(new ArmuserError(code, `${code}: ${what}`), { errno: -r });
};

function checkWindow(rows: unknown, columns: unknown): void {
  for (const n of [rows, columns]) {
    if (typeof n !== 'number' || !Number.isInteger(n) || n < 1 || n > 65535) throw new RangeError('stdioPty rows and columns are integers from 1 to 65535');
  }
}

function checkStreams(host: Host): void {
  const names = configured(host);
  if (names.length) throw new TypeError('stdioPty conflicts with ' + names.join(', '));
}

function checkPtyExports(m: Mod): void {
  for (const name of PTY) {
    if (typeof m[`_armu_wasm_linux_${name}`] !== 'function') throw new ArmuserError('ERR_ARMUSER_UNIMPL', `stdioPty requires armu_wasm_linux_${name}`);
  }
}

const PTY_BYTES = 4096, POLL_IN = 1, POLL_OUT = 4, POLL_HUP = 16, EBADF = 9;

class Master implements PtyMaster {
  readonly session: SessionImpl;
  readonly handle: number;
  readonly readable: ReadableStream<Uint8Array>;
  controller!: ReadableStreamDefaultController<Uint8Array>;
  private requested = false;
  private readOver = false;
  private closed = false;
  private cancelled = false;
  private waiting: { promise: Promise<void>; resolve: () => void; reject: (error: unknown) => void } | null = null;

  constructor(session: SessionImpl, handle: number) {
    this.session = session;
    this.handle = handle;
    this.readable = new ReadableStream<Uint8Array>({
      start: (controller) => { this.controller = controller; },
      pull: () => {
        this.requested = true;
        session.pump();
      },
      cancel: () => {
        this.readOver = this.cancelled = true;
        session.pump();
      },
    }, { highWaterMark: 0 });
  }

  get live(): boolean { return !this.closed && !this.session.ended; }

  private check(): void {
    this.session.idle('ptyMaster');
    if (this.session.state !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.session.state}`);
    if (this.closed) throw failure(-EBADF, 'ptyMaster is closed');
  }

  private checkLive(): void {
    if (this.session.ended) throw failure(-EIO, 'the guest ended');
  }

  private poll(events: number): number {
    const { m, p } = this.session;
    const r = m._armu_wasm_linux_pty_master_poll(p, this.handle, events);
    if (r < 0) throw failure(r, 'ptyMaster poll');
    return r;
  }

  hasOutput(): boolean { return !this.readOver && (this.poll(POLL_IN) & POLL_IN) !== 0; }

  write(bytes: Uint8Array): number {
    this.check();
    if (!(bytes instanceof Uint8Array)) throw new TypeError('ptyMaster.write takes a Uint8Array');
    const n = Math.min(bytes.length, PTY_BYTES);
    if (!n) return 0;
    this.checkLive();
    const s = this.session, { m, p } = s, big = m.wide ? BigInt : Number;
    const mark = s.log?.entries.length;
    const at = allocate(m, n);
    let r: number;
    try {
      m.HEAPU8.set(bytes.subarray(0, n), at);
      r = s.guarded(() => m._armu_wasm_linux_pty_master_write(p, this.handle, big(at), big(n)));
    } finally {
      if (!s.hostFailed) m._free(at);
    }
    if (r < 0 && r !== -EAGAIN) throw failure(r, 'ptyMaster write');
    s.log?.action({ kind: 'ptyWrite', bytes: bytes.subarray(0, n) }, r === -EAGAIN ? 0 : r, undefined, mark);
    if (r === -EAGAIN) return 0;
    if (r) s.wake();
    return r;
  }

  async ready(): Promise<void> {
    this.check();
    this.checkLive();
    if (this.poll(POLL_OUT) & POLL_OUT) return;
    this.waiting ??= Promise.withResolvers<void>();
    return this.waiting.promise;
  }

  resize(rows: number, columns: number): void {
    this.check();
    checkWindow(rows, columns);
    this.checkLive();
    const { m, p } = this.session;
    const r = m._armu_wasm_linux_pty_master_resize(p, this.handle, rows, columns);
    if (r < 0) throw failure(r, 'ptyMaster resize');
    this.session.log?.action({ kind: 'ptyResize', rows, columns });
    this.session.wake();
  }

  getattr(): Termios2 {
    this.check();
    this.checkLive();
    const { m, p } = this.session;
    if (!m._armu_wasm_linux_pty_master_getattr) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'module lacks pty_master_getattr');
    const at = allocate(m, 44);
    try {
      const r = m._armu_wasm_linux_pty_master_getattr(p, this.handle, m.wide ? BigInt(at) : at);
      if (r < 0) throw failure(r, 'ptyMaster getattr');
      const v = new DataView(m.HEAPU8.buffer, at, 44);
      return {
        c_iflag: v.getUint32(0, true), c_oflag: v.getUint32(4, true), c_cflag: v.getUint32(8, true), c_lflag: v.getUint32(12, true),
        c_line: v.getUint8(16), c_cc: m.HEAPU8.slice(at + 17, at + 36), c_ispeed: v.getUint32(36, true), c_ospeed: v.getUint32(40, true),
      };
    } finally { m._free(at); }
  }

  setattr(attributes: Termios2): void {
    this.check();
    this.checkLive();
    const { m, p } = this.session;
    if (!m._armu_wasm_linux_pty_master_setattr) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'module lacks pty_master_setattr');
    const { c_iflag, c_oflag, c_cflag, c_lflag, c_line, c_cc, c_ispeed, c_ospeed } = attributes;
    if (!(c_cc instanceof Uint8Array) || c_cc.length !== 19) throw new RangeError('c_cc must be a Uint8Array of length 19');
    if (!Number.isInteger(c_line) || c_line < 0 || c_line > 255) throw new RangeError('c_line must be an unsigned byte');
    for (const n of [c_iflag, c_oflag, c_cflag, c_lflag, c_ispeed, c_ospeed]) {
      if (!Number.isInteger(n) || n < 0 || n > 0xffffffff) throw new RangeError('terminal flags and speeds must be unsigned 32-bit integers');
    }
    const at = allocate(m, 44);
    try {
      const v = new DataView(m.HEAPU8.buffer, at, 44);
      v.setUint32(0, c_iflag, true);
      v.setUint32(4, c_oflag, true);
      v.setUint32(8, c_cflag, true);
      v.setUint32(12, c_lflag, true);
      v.setUint8(16, c_line);
      m.HEAPU8.set(c_cc, at + 17);
      v.setUint32(36, c_ispeed, true);
      v.setUint32(40, c_ospeed, true);
      const r = m._armu_wasm_linux_pty_master_setattr(p, this.handle, m.wide ? BigInt(at) : at);
      if (r < 0) throw failure(r, 'ptyMaster setattr');
      this.session.log?.action({ kind: 'ptySetattr', attributes });
    } finally { m._free(at); }
    this.session.wake();
  }

  close(): void {
    this.check();
    const { m, p } = this.session;
    const r = m._armu_wasm_linux_pty_master_close(p, this.handle);
    if (r < 0) throw failure(r, 'ptyMaster close');
    this.session.log?.action({ kind: 'ptyClose' });
    this.closed = true;
    this.waiting?.reject(failure(-EBADF, 'ptyMaster is closed'));
    this.waiting = null;
    this.finish();
    this.session.wake();
  }

  private finish(): void {
    if (!this.readOver) this.controller.close();
    this.readOver = true;
  }

  fail(error: unknown): void {
    this.closed = true;
    this.waiting?.reject(error);
    this.waiting = null;
    if (!this.readOver) this.controller.error(error);
    this.readOver = true;
  }

  pump(): void {
    if (this.closed) return;
    if (this.cancelled) return this.close();
    const { ended } = this.session;
    if (this.waiting && ended) {
      this.waiting.reject(failure(-EIO, 'the guest ended'));
      this.waiting = null;
    } else if (this.waiting && (this.poll(POLL_OUT) & POLL_OUT)) {
      this.waiting.resolve();
      this.waiting = null;
    }
    if (this.readOver || (!this.requested && !ended)) return;
    // HUP can mean a temporary gap between slave opens. Only a final outcome ends the stream.
    if (!this.hasOutput()) {
      if (ended) this.finish();
      return;
    }
    if (!this.requested) return;
    const s = this.session, { m, p } = s, big = m.wide ? BigInt : Number;
    const at = allocate(m, PTY_BYTES);
    try {
      const r = s.guarded(() => m._armu_wasm_linux_pty_master_read(p, this.handle, big(at), big(PTY_BYTES)));
      if (r < 0) throw failure(r, 'ptyMaster read');
      s.log?.action({ kind: 'ptyRead', handle: this.handle, length: PTY_BYTES }, r, m.HEAPU8.slice(at, at + r));
      this.requested = false;
      this.controller.enqueue(m.HEAPU8.slice(at, at + r));
    } finally {
      if (!s.hostFailed) m._free(at);
    }
    if (ended) {
      if (!this.hasOutput()) this.finish();
    } else {
      // This can run just after a WAIT, before drive subscribes.
      s.wake();
    }
  }
}

// One connection from outside: the number the layer gave it once the connect was made (-1 before), the chunks the embedder wrote that the layer has
// not taken yet, and the two streams. The streams only note what the embedder asks; Session.pump does it, between two steps.
class Inbound {
  port!: number;
  resolve!: (connection: Connection) => void;
  reject!: (error: unknown) => void;
  conn!: number;
  out!: { bytes: Uint8Array; at: number; done: () => void; fail: (error: unknown) => void }[];
  readOver!: boolean;
  writeOver!: boolean;
  closing!: { done: () => void; fail: (error: unknown) => void } | null;
  aborted!: unknown;
  cancelled!: boolean;
  unwritable!: unknown;
  controller!: ReadableStreamDefaultController<Uint8Array>;
  readable: ReadableStream<Uint8Array>;
  writable: WritableStream<Uint8Array>;
  constructor(session: SessionImpl, port: number, resolve: (connection: Connection) => void, reject: (error: unknown) => void) {
    // unwritable is the error of a write that comes after the writing failed: the stream itself learns of a failure only from a write.
    Object.assign(this, { port, resolve, reject, conn: -1, out: [], readOver: false, writeOver: false, closing: null, aborted: null, cancelled: false, unwritable: null });
    this.readable = new ReadableStream({
      start: (controller: ReadableStreamDefaultController<Uint8Array>) => { this.controller = controller; },
      pull: () => session.poke(),
      cancel: () => { this.cancelled = true; session.poke(); },
    });
    this.writable = new WritableStream({
      write: (chunk: unknown) => new Promise<void>((done, fail) => {
        if (this.unwritable) return fail(this.unwritable);
        // Anything else, a string for one, would become an empty array: the write would resolve with nothing sent.
        if (!ArrayBuffer.isView(chunk) && !(chunk instanceof ArrayBuffer)) return fail(new TypeError('a chunk written to a connection is bytes: a typed array or an ArrayBuffer'));
        const bytes = ArrayBuffer.isView(chunk) ? new Uint8Array(chunk.buffer, chunk.byteOffset, chunk.byteLength) : new Uint8Array(chunk);
        this.out.push({ bytes, at: 0, done, fail });
        session.poke();
      }),
      close: () => new Promise<void>((done, fail) => {
        if (this.unwritable) return fail(this.unwritable);
        this.closing = { done, fail };
        session.poke();
      }),
      abort: (reason: unknown) => { this.aborted = reason ?? new ArmuserError('ECONNRESET', 'the connection was aborted'); session.poke(); },
    });
  }
  // Both streams end with the error: the reads from here on, and every write that waits.
  fail(error: unknown): void {
    if (!this.readOver) this.controller.error(error);
    this.failWrites(error);
    this.readOver = true;
  }
  // The writes end with the error: those that wait, and those that come.
  failWrites(error: unknown): void {
    this.unwritable ??= error;
    for (const w of this.out.splice(0)) w.fail(error);
    this.closing?.fail(error);
    this.closing = null;
    this.writeOver = true;
  }
}

// The text the module holds for the run (linux.h, armu_linux_message): what stopped it, or why the last exec failed.
const messageOf = (session: SessionImpl): string => session.m.UTF8ToString(address(session.m._armu_wasm_linux_message(session.p)));
const stopOutcome = (reason: StopReason, message: string, pid = 0): Extract<Outcome, { kind: 'stop' }> => ({ kind: 'stop', reason, message, pid });

// The memory of the module for a call, or an exception: malloc answers 0 when the module has none left, and address 0 is the module's own data.
function allocate(m: Mod, bytes: number): number {
  const ptr = m._malloc(bytes);
  if (!ptr) throw new ArmuserError('ERR_ARMUSER_NOMEM', `the module has no memory left for ${bytes} bytes`);
  return ptr;
}

// The registers of a thread that is parked in a host call: the CpuState of the core's loader over the memory of this module. bytes is the 1024 bytes
// themselves, for an embedder that reads the layout of cpu.h. Each access takes the memory from the session, because a copy (memRead, memWrite)
// may give pages memory and so grow the memory of the module, which detaches the buffer it had. It is good until the next step: the thread goes on.
class HostcallStateImpl extends CpuStateImpl implements HostcallState {
  #session: SessionImpl;
  constructor(session: SessionImpl, at: number) {
    super(() => { session.views(); return session.words!; }, at);
    this.#session = session;
  }
  get bytes(): DataView { return new DataView(this.#session.buffer(), this.at, STATE_SIZE); }
  #words?: Uint32Array;
  registerWords(): Uint32Array {
    const buffer = this.#session.buffer();
    if (this.#words?.buffer !== buffer) this.#words = new Uint32Array(buffer, this.at, STATE_SIZE / 4);
    return this.#words;
  }
}

// A run in progress. state is "running", "saving" while the function of save() has not settled, "saved" (stopped, only free() is left), "failed" (an
// exception left a step, so the module stopped in the middle of a call: nothing runs it again) or "freed".
// step is one armu_linux_step with the budget: it returns within the budget whatever the guest does (linux.h says what is charged), with the Outcome
// that armu_linux_outcome holds, as a union on kind (Outcome above).
// A fork reads the pages its parent wrote out through the page source at once (linux.h, "Swap"), so swap needs a pageSource function: fetchPages
// alone answers FETCH_FIRST there, and the fork would stop the run.
const SWAP_NEEDS_SOURCE = 'swapOut needs pageSource: a fork reads the written pages back at once, which fetchPages alone cannot answer';
class SessionImpl implements Session {
  log?: Log;
  m: Mod;
  p: Pointer;
  host: Host & DriveHooks;
  fingerprint: string | null;
  why: string | undefined;
  hostFailed: boolean;
  state: Session['state'];
  // The module remembers its own final outcome. A stop between steps belongs to the driver.
  ended: 'module' | Snapshot['driverStop'];
  inbound: Set<Inbound>;
  ptyMaster: Master | null = null;
  wakers: Set<() => void>;
  stepping: boolean;
  pumping: boolean;
  again: boolean;
  driving: boolean;
  turned: number | undefined;
  waitNs: number | null;
  stepNo: number;
  pokedSinceStep: boolean;
  scratchAt: number;
  parked: HostcallStateImpl | null;
  parkedAt: number;
  kept: ArrayBuffer | null;
  viewed: ArrayBufferLike | null;
  heap: Uint8Array | null;
  words: DataView | null;
  program: { name: string; bytes: Uint8Array; buildId: string } | null;
  constructor(m: Mod, p: Pointer, print: string | null, why: string | undefined, host: Host & DriveHooks) {
    this.m = m;
    this.p = p;
    this.host = host;
    this.fingerprint = print;
    this.why = why;
    this.hostFailed = false;
    this.program = null;
    this.state = 'running';
    this.inbound = new Set();   // the connections from outside that are open or being made
    this.wakers = new Set();    // what ends a wait of drive when a connection has something for the guest
    this.stepping = false;
    this.pumping = false;   // pump is running: enqueue calls pull, which pokes, and a second pump would see the slots the first one is freeing
    this.again = false;
    this.turned = undefined;
    this.driving = false;   // drive is stepping the session: a second drive would step it as well, and the two would take each other's outcomes
    this.waitNs = null;   // after a step that returned a wait: its timeoutNs
    this.stepNo = 0;   // the steps that returned anything but a fetch: the system call or page fault that is being fetched for, which DriveHooks.supplyFile is told
    this.pokedSinceStep = false;   // something new has come that the next step must see: a connection used during the last step (what it holds moves after that step), a notify or a signal
    this.scratchAt = 0;     // a block inside the module for what the host-call entries copy; a snapshot gives it back first, so that it holds none
    this.parked = null;     // the CpuState handed out last, kept while it is still the same registers
    this.parkedAt = 0;
    this.kept = null;       // the buffer of the memory, while it is not detached (buffer)
    this.viewed = null;     // the buffer that heap and words view
    this.heap = null;
    this.words = null;
    m.holdsConnection = () => this.holdsConnection();
    m.ioctlCall = (raw) => this.ioctlCall(raw);
    // What attaching workers needs (shared.ts): a pointer of the module over a shared memory is a Number, since that module is wasm32. A worker that
    // damaged the memory of the run fails the session as a host failure does: nothing enters the module again, free() included.
    if (m.shared) {
      const fail = (): void => {
        this.state = 'failed';
        this.hostFailed = true;
        this.dropInbound('the session failed');
      };
      keepSharedRun(this, { module: m.module, memory: m.memory, handle: p as number, exports: m.instance.exports as unknown as SharedExports, state: () => this.state, fail });
    }
  }
  // A master or connection can wake the guest during a deadline wait. Leave the sleep to waitForHost.
  holdsConnection(): boolean {
    if (this.ptyMaster?.live) return true;
    for (const c of this.inbound) if (c.conn >= 0 && !c.readOver) return true;
    return false;
  }
  // The embedder has not taken what the guest wrote to an open connection (the stream holds a chunk nobody has read): the guest may be waiting for room in
  // its socket, so the virtual clock of the host must not pass before the embedder has read (waitForHost). A connection that is read as it fills does not hold it.
  holdsReader(): boolean {
    if (this.ptyMaster?.hasOutput()) return true;
    for (const c of this.inbound) if (c.conn >= 0 && !c.readOver && c.controller.desiredSize! <= 0) return true;
    return false;
  }
  // The memory of the module: a step may have replaced the buffer by growing it, and the two views of it are made again then. Asking the memory for
  // its buffer costs more than a host call's other work, so the buffer is kept while it is whole: a memory that grows detaches its ArrayBuffer, which
  // then has no bytes. A shared buffer is not detached by growing and is asked for each time.
  buffer(): ArrayBufferLike {
    const kept = this.kept;
    if (kept !== null && kept.byteLength !== 0) return kept;
    const buffer = this.m.memory ? this.m.memory.buffer : this.m.HEAPU8.buffer;
    this.kept = buffer instanceof ArrayBuffer ? buffer : null;
    return buffer;
  }
  views(): void {
    const buffer = this.buffer();
    if (this.viewed !== buffer) [this.viewed, this.heap, this.words] = [buffer, new Uint8Array(buffer), new DataView(buffer)];
  }
  scratch(): number {
    this.scratchAt ||= allocate(this.m, CHUNK);
    return this.scratchAt;
  }
  dropScratch(): void {
    if (this.scratchAt) this.m._free(this.scratchAt);
    this.scratchAt = 0;
  }
  stateAt(at: number): HostcallStateImpl | null {
    if (at === 0) return null;
    if (this.parkedAt !== at) [this.parked, this.parkedAt] = [new HostcallStateImpl(this, at), at];
    return this.parked;
  }
  // After a hostcall outcome: the process, the thread and the address of the event (armu_linux_hostcall), and the registers of that thread, or null when
  // no step has returned one. An address of the guest is a Number: it is below 2^53. Between two steps.
  hostcall(): HostcallEvent | null {
    this.idle('hostcall');
    if (this.state !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}: it has no host call`);
    const m = this.m, out = this.scratch(), big = typeof this.p === 'bigint' ? BigInt : Number;
    const at = address(m._armu_wasm_linux_hostcall(this.p, big(out)));
    this.views();
    const v = this.words!, tid = Number(v.getBigInt64(out + 8, true));
    if (tid === 0) return null;
    const state = this.stateAt(at);
    this.log?.remember(tid, state);
    return { pid: Number(v.getBigInt64(out, true)), tid, addr: v.getUint32(out + 20, true) * 4294967296 + v.getUint32(out + 16, true), state };
  }
  // armu_linux_hostcall_state_ptr: the registers of the thread tid, which is parked in a host call, or null for any other thread.
  hostcallState(tid: number): HostcallState | null {
    this.idle('hostcallState');
    if (this.state !== 'running') return null;
    const state = this.stateAt(address(this.m._armu_wasm_linux_hostcall_state_ptr(this.p, tid)));
    this.log?.remember(tid, state);
    return state;
  }
  // armu_linux_hostcall_hold and armu_linux_hostcall_resume: false for a thread that is not parked in a host call (it went away with its process).
  hostcallHold(tid: number): boolean {
    this.idle('hostcallHold');
    const ok = this.state === 'running' && this.m._armu_wasm_linux_hostcall_hold(this.p, tid) === 0;
    this.log?.action({ kind: 'hostcallHold', tid }, ok);
    return ok;
  }
  hostcallResume(tid: number): boolean {
    this.idle('hostcallResume');
    this.log?.registers(tid);
    const ok = this.state === 'running' && this.m._armu_wasm_linux_hostcall_resume(this.p, tid) === 0;
    this.log?.action({ kind: 'hostcallResume', tid }, ok);
    return ok;
  }
  // armu_linux_mem_read and armu_linux_mem_write: copies guest memory of the process pid into bytes, or bytes into it, and returns the bytes copied;
  // fewer than bytes.length where the memory of the process ends (linux.h says what counts). A pid that names no live process throws, and so does a page
  // that a fetching page source does not give at once (ARMU_ERR_UNIMPL: a write then writes nothing of that chunk). Between two steps.
  memRead(pid: number, addr: number | bigint, bytes: Uint8Array): number {
    const mark = this.log?.entries.length;
    const count = this.memCopy(pid, addr, bytes, false);
    if (this.log?.live) this.log.read(pid, BigInt(addr), bytes, count, mark!);
    return count;
  }
  memWrite(pid: number, addr: number | bigint, bytes: Uint8Array): number {
    const mark = this.log?.entries.length;
    const count = this.memCopy(pid, addr, bytes, true);
    this.log?.action({ kind: 'memWrite', args: [pid, addr, bytes] }, count, undefined, mark);
    return count;
  }
  memCopy(pid: number, addr: number | bigint, bytes: Uint8Array, write: boolean): number {
    this.idle(write ? 'memWrite' : 'memRead');
    if (this.state === 'freed' || this.state === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    const m = this.m, at = this.scratch(), big = typeof this.p === 'bigint' ? BigInt : Number, start = BigInt(addr);
    let done = 0;
    do {
      const n = Math.min(CHUNK, bytes.length - done);
      if (write) {
        this.views();
        // A word or two is most of what an embedder moves: a loop copies them without a view of their own.
        if (n <= 16) for (let i = 0; i < n; i++) this.heap![at + i] = bytes[done + i];
        else this.heap!.set(done === 0 && n === bytes.length ? bytes : bytes.subarray(done, done + n), at);
      }
      const r = (write ? m._armu_wasm_linux_mem_write : m._armu_wasm_linux_mem_read)(this.p, pid, done === 0 ? start : start + BigInt(done), big(at), big(n));
      if (r === ARMU_ERR_UNIMPL) throw new ArmuserError('ERR_ARMUSER_UNIMPL', `the page source did not give a page at 0x${(start + BigInt(done)).toString(16)} at once: a copy fetches nothing (linux.h, "Host calls")`);
      if (r < 0) throw new RangeError(`process ${pid} is no live process of the run`);
      if (!write) {
        this.views();
        if (r <= 16) for (let i = 0; i < r; i++) bytes[done + i] = this.heap![at + i];
        else bytes.set(this.heap!.subarray(at, at + r), done);
      }
      done += r;
      if (r < n) break;
    } while (done < bytes.length);
    return done;
  }
  // The IoctlCall of the 48 bytes of armu_host_ioctl_call (host.h). Its read and write are armu_linux_ioctl_read and armu_linux_ioctl_write: they copy through the
  // scratch block, which step has allocated, since the module is not entered for an allocation from inside a step.
  ioctlCall(raw: Uint8Array): IoctlCall {
    const v = new DataView(raw.buffer, raw.byteOffset, 48);
    return {
      pid: Number(v.getBigInt64(0, true)),
      tid: Number(v.getBigInt64(8, true)),
      request: Number(v.getBigUint64(16, true)),
      arg: v.getBigUint64(24, true),
      bits: v.getUint32(32, true) === 32 ? 32 : 64,
      status: v.getUint32(36, true),
      read: (addr, bytes) => this.ioctlCopy(addr, bytes, false),
      write: (addr, bytes) => this.ioctlCopy(addr, bytes, true),
    };
  }
  ioctlCopy(addr: bigint, bytes: Uint8Array, write: boolean): number {
    const m = this.m, at = this.scratchAt, big = typeof this.p === 'bigint' ? BigInt : Number;
    if (at === 0 || !this.stepping || this.state !== 'running' || this.hostFailed) return -EIO;
    for (let done = 0; done < bytes.length;) {
      const n = Math.min(CHUNK, bytes.length - done);
      if (write) {
        this.views();
        this.heap!.set(bytes.subarray(done, done + n), at);
      }
      const r = (write ? m._armu_wasm_linux_ioctl_write : m._armu_wasm_linux_ioctl_read)(this.p, addr + BigInt(done), big(at), big(n));
      if (r !== 0) return r;
      if (!write) {
        this.views();
        bytes.set(this.heap!.subarray(at, at + n), done);
      }
      done += n;
    }
    return 0;
  }
  // armu_linux_core_write: the sink is the import armu_core_sink, which calls the function put on the module for the call. A sink that throws ends the
  // file with ARMU_ERR_HOST, and the call throws what it threw. The session counts as stepping meanwhile: the sink is called from inside the module.
  writeCore(pid: number, sink: (offset: bigint, bytes: Uint8Array) => void): bigint {
    this.idle('writeCore');
    if (this.state === 'freed' || this.state === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    if (typeof sink !== 'function') throw new TypeError('the sink of a core file is a function');
    this.memCopy(pid, 0, new Uint8Array(0), false);   // a pid the run does not have is a RangeError here; a later ARMU_ERR_ARG is the file's own
    const m = this.m, at = this.scratch(), big = typeof this.p === 'bigint' ? BigInt : Number;
    let thrown: { error: unknown } | null = null;
    let started = false;
    m.coreSink = (offset, bytes) => {
      started = true;
      try {
        sink(offset, bytes.slice());
        return 0;
      } catch (error) {
        thrown = { error };
        return ARMU_ERR_HOST;
      }
    };
    this.stepping = true;
    let r: number;
    try {
      r = m._armu_wasm_linux_core_write(this.p, pid, big(at));
    } finally {
      this.stepping = false;
      m.coreSink = null;
    }
    if (thrown !== null) throw (thrown as { error: unknown }).error;
    if (r === ARMU_ERR_UNIMPL) {
      // The layer refuses an unsupported architecture before the ELF header. Only the segments need the page source.
      throw new ArmuserError('ERR_ARMUSER_UNIMPL', started
        ? 'the page source did not give a page at once: a core file fetches nothing (diagnostics.h, "Core file")'
        : messageOf(this));
    }
    if (r !== 0) throw refused('armu_linux_core_write', r);
    this.views();
    return this.words!.getBigUint64(at, true);
  }
  profile({ raw = false, clear = false }: ProfileOptions = {}): Uint8Array | null {
    this.idle('profile');
    if (this.state === 'freed' || this.state === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    const m = this.m, at = this.scratch(), big = typeof this.p === 'bigint' ? BigInt : Number;
    const pieces: Uint8Array[] = [];
    m.coreSink = (_offset, bytes) => {
      pieces.push(bytes.slice());
      return 0;
    };
    this.stepping = true;
    let r: number;
    try {
      r = m._armu_wasm_linux_profile_write(this.p, big(at));
    } finally {
      this.stepping = false;
      m.coreSink = null;
    }
    if (r === ARMU_ERR_STATE) return null;
    if (r !== 0) throw refused('armu_linux_profile_write', r);
    const out = new Uint8Array(pieces.reduce((n, b) => n + b.length, 0));
    let offset = 0;
    for (const b of pieces) {
      out.set(b, offset);
      offset += b.length;
    }
    const named = raw ? out : nameProfile(out, (path, buildId, take) => this.mappedFile(path, buildId, take));
    if (clear) {
      const c = m._armu_wasm_linux_profile_clear(this.p);
      if (c !== 0) throw refused('armu_linux_profile_clear', c);
    }
    return named;
  }
  mappedFile(path: string, buildId: string, take: (size: number) => boolean): Uint8Array | null {
    if (this.program !== null && path === this.program.name && buildId === this.program.buildId) return take(this.program.bytes.byteLength) ? this.program.bytes : null;
    const host = this.host, name = new TextEncoder().encode(path), st = new Uint8Array(96);
    if (host.stat(name, 0, st) < 0) return null;
    const view = new DataView(st.buffer);
    const size = Number(view.getBigUint64(8, true)), mode = view.getUint32(40, true);
    if ((mode & 0o170000) !== 0o100000 || size > MAPPED_FILE_MAX || !take(size)) return null;
    const fd = host.open(name, 0, 0);
    if (fd < 0) return null;
    try {
      const bytes = new Uint8Array(size);
      for (let at = 0; at < size;) {
        const n = host.read(fd, bytes.subarray(at));
        if (n <= 0) return n === 0 ? bytes.subarray(0, at) : null;
        at += n;
      }
      return bytes;
    } finally {
      host.close(fd);
    }
  }
  // What enters the module, or reads its memory, is refused while a step runs: a host function runs inside the step, and the run it would free, copy
  // or step again is in the middle of a call (linux.h: between two calls of armu_linux_step). notify() and connect() are what a host function may call.
  idle(what: string): void {
    if (this.stepping) throw new ArmuserError('ERR_ARMUSER_BUSY', `a step of the session is running: ${what} is for between two steps`);
  }
  get driverStop(): Extract<Outcome, { kind: 'stop' }> | undefined {
    return this.ended && this.ended !== 'module' ? stopOutcome('host', this.ended.message, this.ended.pid) : undefined;
  }
  attachLog(log: Log): void {
    log.session = this;
    log.stream = a => this.replayStream(a);
    if (!log.live) {
      this.m.holdsConnection = () => log.held;
      const limit = this.m._armu_wasm_linux_replay_limit?.(this.p);
      log.limit = instructions => {
        if (!limit) unsupported('seeking inside a step with this module');
        this.views();
        this.words!.setBigUint64(address(limit), instructions, true);
      };
    }
  }

  boundary(): void {
    this.log?.boundary(this.m._armu_wasm_linux_instructions(this.p), this.m._armu_wasm_linux_pc(this.p));
  }

  step(budget = 0): Outcome {
    // The module takes a u32: a larger number would wrap, and 2^32 would become 0, which is no limit.
    if (!Number.isInteger(budget) || budget < 0 || budget > 0xffffffff) throw new RangeError('a budget is a whole number from 0 to 4294967295');
    this.idle('step');
    if (this.state !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}: it does not run`);
    if (this.log && !this.log.live) return this.log.advance(this, budget);
    return this.stepModule(budget);
  }

  stepModule(budget: number): Outcome {
    const stopped = this.driverStop;
    if (stopped) return stopped;
    this.pump();
    this.log?.startStep(budget, this.holdsConnection());
    if (this.host.ioctl) this.scratch();
    const m = this.m, big = typeof this.p === 'bigint' ? BigInt : Number, ptr = allocate(m, OUTCOME_BYTES);
    this.pokedSinceStep = false;
    this.stepping = true;
    try {
      let r: number;
      try {
        m.inStep = this.p;
        r = m._armu_wasm_linux_step(this.p, budget, big(ptr));
        const failure = m.hostError ?? m.compiled?.recordError;
        if (failure) throw failure.error;
      } catch (e) {
        this.state = 'failed';
        this.hostFailed = true;
        this.dropInbound('the session failed');
        throw e;
      } finally {
        m.inStep = undefined;
        this.stepping = false;
      }
      // 1: no program was loaded, 2: a call from a host function, 3: a bad argument (crates/wasm/src/lib.rs).
      if (r === 3) throw new TypeError('the module took no outcome to write');
      if (r !== 0) throw new ArmuserError(r === 1 ? 'ERR_ARMUSER_STATE' : 'ERR_ARMUSER_BUSY', 'the module did not step the run');
      if (m.shared) checkStacks(this);
      const outcome = this.outcomeAt(ptr);
      if (this.log?.live) this.log.endStep(outcome, this.charged());
      this.boundary();
      if (outcome.kind === 'exit' || outcome.kind === 'signal' || outcome.kind === 'stop') this.ended = 'module';
      this.pump();
      return outcome;
    } finally {
      if (this.state !== 'failed') m._free(ptr);
    }
  }
  // The Outcome that the module wrote at ptr (linux.h, armu_linux_outcome).
  outcomeAt(ptr: number): Outcome {
    const m = this.m, v = new DataView(m.HEAPU8.buffer, ptr, OUTCOME_BYTES), kind = KINDS[v.getUint32(0, true)];
    this.waitNs = null;
    // What a round of fetching brought is for the step that asked.
    if (kind !== 'fetch') {
      m.fetched = null;
      this.stepNo++;
    }
    switch (kind) {
      case 'exit': return { kind, code: v.getInt32(8, true) };
      case 'signal': return { kind, signal: signalName(v.getInt32(12, true)), signo: v.getInt32(12, true), coreDumped: (v.getUint32(36, true) & ARMU_LINUX_CORE_DUMPED) !== 0, pid: Number(v.getBigInt64(24, true)), message: messageOf(this) };
      case 'stop': return { kind, reason: REASONS[v.getUint32(4, true)] ?? 'internal', message: messageOf(this), pid: Number(v.getBigInt64(24, true)) };
      case 'yield': case 'fetch': return { kind };
      case 'wait': {
        const ns = Number(v.getBigInt64(16, true));
        this.waitNs = ns < 0 ? null : ns;
        return { kind, timeoutNs: this.waitNs };
      }
      case 'hostcall': {
        // The thread and the address are not in the outcome: they are read from the event, which stays until the next step.
        // hostcall() may allocate, which can grow the memory and detach the buffer v views: the pid is read first.
        const pid = Number(v.getBigInt64(24, true)), event = this.hostcall();
        return { kind, pid, tid: event?.tid ?? 0, addr: event?.addr ?? 0 };
      }
      default: return stopOutcome('internal', `the Linux layer returned the outcome kind ${v.getUint32(0, true)}`);
    }
  }
  // After a step that returned a wait: waits as the host of the session waits (host.ts, wait), until the time of the outcome has passed or the host or a
  // connection from outside has something new. Rejects with the reason of the signal when it aborts.
  async wait(signal?: AbortSignal): Promise<void> {
    if (this.log && signal) unsupported('event-loop deadlines');
    this.idle('wait');
    if (this.ended) return;
    if (typeof this.host?.wait !== 'function') throw new ArmuserError('ERR_ARMUSER_HOST', 'the host has no wait()');
    if (signal?.aborted) throw signal.reason;
    // What came since the step began may have no wake of its own left (a host function gave a connection bytes, which moved after the step): step again.
    if (!this.pokedSinceStep) await waitForHost(this, this.waitNs, signal);
    if (signal?.aborted) throw signal.reason;
  }
  // After a step that returned a fetch: brings what the step asked, all requests together: the pages through fetchPages of restore and the files through
  // DriveHooks.supplyFile. The step that asked is then made again from its start. Rejects when nobody can bring a request, with the reason of the signal when it
  // aborts, and with the first failure of a function that fetches.
  async supply(signal?: AbortSignal): Promise<void> {
    if (this.log && signal) unsupported('event-loop deadlines');
    this.idle('supply');
    const why = await fetchRound(this, this.fetchRequests(), signal);
    if (why !== null) throw new ArmuserError('ERR_ARMUSER_HOST', why);
  }
  // Connects to the socket the guest listens at, as a client on the guest's own machine (linux.h, armu_linux_conn_open). The promise resolves once
  // the connection is in the queue of the listener, and waits while that queue is full; it rejects with ECONNREFUSED when nobody listens at the
  // port. The bytes move between two steps: step() does it, and a stream that has something new ends the wait of drive().
  connect(port: number): Promise<Connection> {
    // A connection that cannot be made is a rejection, as the type says; a port the module would read modulo 2^16 is no port.
    if (!Number.isInteger(port) || port < 1 || port > 65535) return Promise.reject(new RangeError('a port is a whole number from 1 to 65535'));
    if (!this.m._armu_wasm_linux_conn_open) return Promise.reject(new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no connections from outside'));
    if (this.state !== 'running') return Promise.reject(new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}: it takes no connection`));
    return new Promise<Connection>((resolve, reject) => {
      this.inbound.add(new Inbound(this, port, resolve, reject));
      this.poke();
    });
  }
  // A connection has something for the layer, or wants something of it: it is moved now unless a step is running (a stream used from a host
  // function), and whoever waits for the guest steps again.
  poke(): void {
    if (this.stepping) this.pokedSinceStep = true;
    this.pump();
    for (const wake of [...this.wakers]) wake();
  }
  // Moves what the connections from outside have: the connects that are not made, the bytes the embedder wrote, the ends of its writing and
  // its resets, and the bytes of the guest that the reader of a stream asks for. Nothing waits: what the layer answers "not now" stays for the
  // next call. The buffer inside the module lives for the call, so that a snapshot holds none.
  pump(): void {
    if (this.pumping) { this.again = true; return; }
    if (this.stepping || (!this.ptyMaster && this.inbound.size === 0) || this.state !== 'running') return;
    this.pumping = true;
    try {
      do {
        this.again = false;
        this.ptyMaster?.pump();
        if (this.inbound.size) this.pumpOnce();
      } while (this.again && !this.stepping && this.state === 'running');
    } finally {
      this.pumping = false;
    }
  }
  // Replay the transfers at the module boundary, where stream backpressure has already selected the bytes.
  replayStream(a: StreamAction): { result: number; output?: Uint8Array } {
    const { m, p } = this, big = m.wide ? BigInt : Number;
    switch (a.kind) {
      case 'connect': return { result: m._armu_wasm_linux_conn_open(p, a.port) };
      case 'shutdown': return { result: m._armu_wasm_linux_conn_shutdown(p, a.handle, a.how) };
      case 'connClose': return { result: m._armu_wasm_linux_conn_close(p, a.handle) };
    }
    const n = a.kind === 'connWrite' ? a.bytes.length : a.length;
    const at = allocate(m, n);
    try {
      if (a.kind === 'connWrite') {
        m.HEAPU8.set(a.bytes, at);
        return { result: m._armu_wasm_linux_conn_write(p, a.handle, big(at), big(n)) };
      }
      const read = a.kind === 'connRead' ? m._armu_wasm_linux_conn_read : m._armu_wasm_linux_pty_master_read;
      const result = read(p, a.handle, big(at), big(n));
      return { result, output: result > 0 ? m.HEAPU8.slice(at, at + result) : undefined };
    } finally { m._free(at); }
  }
  pumpOnce(): void {
    const m = this.m, p = this.p, big = typeof p === 'bigint' ? BigInt : Number;
    let buf = 0;
    try {
      for (const c of [...this.inbound]) {
        if (c.conn < 0) {
          const r = m._armu_wasm_linux_conn_open(p, c.port);
          this.log?.action({ kind: 'connect', port: c.port }, r);
          if (r === -EAGAIN) continue;   // the queue of the listener is full: again after the next step
          if (r < 0) {
            this.inbound.delete(c);
            c.reject(failure(r, `connect to port ${c.port} of the guest`));
            continue;
          }
          c.conn = r;
          c.resolve({ readable: c.readable, writable: c.writable });
        }
        if (c.aborted) {
          const result = m._armu_wasm_linux_conn_shutdown(p, c.conn, SHUT_RESET);
          this.log?.action({ kind: 'shutdown', handle: c.conn, how: SHUT_RESET }, result);
          c.fail(c.aborted);
        }
        if (c.cancelled && !c.readOver) {
          const result = m._armu_wasm_linux_conn_shutdown(p, c.conn, SHUT_RD);
          this.log?.action({ kind: 'shutdown', handle: c.conn, how: SHUT_RD }, result);
          c.readOver = true;
        }
        while (c.out.length !== 0) {
          const w = c.out[0], n = Math.min(CHUNK, w.bytes.length - w.at);
          buf ||= allocate(m, CHUNK);
          m.HEAPU8.set(w.bytes.subarray(w.at, w.at + n), buf);
          const r = n === 0 ? 0 : m._armu_wasm_linux_conn_write(p, c.conn, big(buf), big(n));
          if (n) this.log?.action({ kind: 'connWrite', handle: c.conn, bytes: w.bytes.subarray(w.at, w.at + n) }, r);
          if (r === -EAGAIN) break;
          if (r < 0) {
            // The guest reads no more: the writes fail, and what it wrote before is still there to read.
            c.failWrites(failure(r, 'write to a connection of the guest'));
            break;
          }
          w.at += r;
          if (w.at < w.bytes.length) break;
          c.out.shift();
          w.done();
        }
        if (c.closing && c.out.length === 0) {
          const result = m._armu_wasm_linux_conn_shutdown(p, c.conn, SHUT_WR);
          this.log?.action({ kind: 'shutdown', handle: c.conn, how: SHUT_WR }, result);
          c.closing.done();
          c.closing = null;
          c.writeOver = true;
          c.unwritable = new ArmuserError('EPIPE', 'the writing of the connection was closed');
        }
        while (!c.readOver && c.controller.desiredSize! > 0) {
          buf ||= allocate(m, CHUNK);
          const r = m._armu_wasm_linux_conn_read(p, c.conn, big(buf), big(CHUNK));
          this.log?.action({ kind: 'connRead', handle: c.conn, length: CHUNK }, r, r > 0 ? m.HEAPU8.slice(buf, buf + r) : undefined);
          if (r === -EAGAIN) break;
          if (r < 0) {
            c.fail(failure(r, 'read of a connection of the guest'));
          } else if (r === 0) {
            c.controller.close();
            c.readOver = true;
          } else {
            c.controller.enqueue(m.HEAPU8.slice(buf, buf + r));
          }
        }
        if (c.readOver && c.writeOver) {
          const result = m._armu_wasm_linux_conn_close(p, c.conn);
          this.log?.action({ kind: 'connClose', handle: c.conn }, result);
          this.inbound.delete(c);
        }
      }
    } finally {
      if (buf) m._free(buf);
    }
  }
  // The session runs no more: its connections end with an error that says so.
  dropInbound(why: string): void {
    this.ptyMaster?.fail(new ArmuserError('ERR_ARMUSER_STATE', why));
    for (const wake of [...this.wakers]) wake();
    for (const c of this.inbound) {
      const error = new ArmuserError('ECONNRESET', why);
      c.fail(error);
      if (c.conn < 0) c.reject(error);
    }
    this.inbound.clear();
  }
  // armu_linux_charged: what the last step was charged.
  charged(): number {
    return this.state === 'running' ? Number(this.m._armu_wasm_linux_charged(this.p)) : 0;
  }
  // armu_linux_notify: the host has something new for a thread that waits for it. Between two steps the next step asks again by itself, and only whoever
  // waits for that step has to be woken.
  notify(): void {
    if (this.state !== 'running') return;
    if (this.log && this.stepping) unsupported('notify inside a host call');
    this.log?.action({ kind: 'notify' });
    this.m._armu_wasm_linux_notify(this.p);
    if (!this.stepping) this.wake();
  }
  // Something new between two steps: a wait in progress ends, and one that has not started is not entered.
  wake(): void {
    this.pokedSinceStep = true;
    this.poke();
  }
  installFd(fd: number, hostFd: number): void {
    this.idle('installFd');
    if (this.state !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    if (!this.m._armu_wasm_linux_install_fd) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'module lacks install_fd');
    for (const n of [fd, hostFd]) {
      if (!Number.isInteger(n) || n < 0 || n > 0x7fffffff) throw failure(-EBADF, 'installFd');
    }
    const r = this.m._armu_wasm_linux_install_fd(this.p, fd, hostFd);
    if (r < 0) throw failure(r, 'installFd');
    this.log?.action({ kind: 'installFd', args: [fd, hostFd] });
  }

  sendSignal(signal: number | SignalName, target?: { pid?: number; tid?: number; pgid?: number }): boolean {
    if (target?.pgid !== undefined && (target.pid !== undefined || target.tid !== undefined)) throw new TypeError('pgid cannot be combined with pid or tid');
    const sig = signalNumberFrom(signal), tid = idNumber(target?.tid, 'tid');
    const pid = target?.pgid === undefined ? idNumber(target?.pid, 'pid') : -groupNumber(target.pgid);
    this.idle('sendSignal');
    if (this.state !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}: it takes no signal`);
    if (this.ended) return false;
    if (!this.m._armu_wasm_linux_send_signal) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module cannot send a signal from outside');
    const r = this.m._armu_wasm_linux_send_signal(this.p, pid, tid, sig);
    if (r === 0 || r === ARMU_ERR_ARG || r === ARMU_ERR_STATE) this.log?.action({ kind: 'sendSignal', args: target ? [signal, target] : [signal] }, r === 0);
    if (r === 0) {
      this.wake();
      return true;
    }
    if (r === ARMU_ERR_ARG || r === ARMU_ERR_STATE) return false;
    if (r === ARMU_ERR_UNIMPL) throw new ArmuserError('ERR_ARMUSER_UNIMPL', `${signalName(sig)} would stop the process, which the layer does not do`);
    throw new ArmuserError('ERR_ARMUSER_INTERNAL', `armu_wasm_linux_send_signal failed (${r})`);
  }
  // The memory report of the run (linux.h, "Memory report"): the totals of the run, and for each live process its totals and its mappings in address order,
  // with the fields of smaps. Sizes are in bytes (the name says so); privateDirtyBytes is null where the layer does not know it. Between two steps.
  memoryReport(): MemoryReport {
    const m = this.m, p = this.p, big = typeof p === 'bigint' ? BigInt : Number;
    this.idle('memoryReport');
    if (!m._armu_wasm_linux_memory_run) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no memory report');
    if (this.state === 'freed' || this.state === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    const scratch = <T>(bytes: number, f: (ptr: number, view: () => DataView) => T): T => {
      const ptr = allocate(m, bytes);
      try { return f(ptr, () => new DataView(m.HEAPU8.buffer, ptr, bytes)); } finally { m._free(ptr); }
    };
    const n = (v: DataView, at: number): number => Number(v.getBigUint64(at, true));
    const check = (r: number, what: string): void => { if (r < 0) throw new ArmuserError('ERR_ARMUSER_INTERNAL', `${what} failed (${r})`); };
    const run = scratch(96, (ptr, view) => {
      check(m._armu_wasm_linux_memory_run(p, big(ptr)), 'the memory report of the run');
      const v = view();
      return { processes: n(v, 0), mappings: n(v, 8), memoryBytes: n(v, 16), heldBytes: n(v, 24), peakBytes: n(v, 32), freeBytes: n(v, 40), codeCacheBytes: n(v, 48), wasmMemoryBytes: n(v, 56) };
    });
    const processes: ProcessMemory[] = [];
    for (let i = 0; i < run.processes; i++) {
      const proc = scratch(104, (ptr, view) => {
        check(m._armu_wasm_linux_memory_process(p, i, big(ptr)), 'the memory report of a process');
        const v = view();
        return { pid: Number(v.getBigInt64(0, true)), mappingCount: n(v, 8), mappedBytes: n(v, 16), rssBytes: n(v, 24), memoryBytes: n(v, 32), heldBytes: n(v, 40), peakBytes: n(v, 48), freeBytes: n(v, 56), codeCacheBytes: n(v, 64) };
      });
      const count = proc.mappingCount;
      const mappings = scratch(Math.max(count, 1) * 64 + 8, (ptr, view) => {
        // The count is stored as 64 bits after the mappings, so that a 32-bit and a memory64 module read the same layout.
        const totalAt = ptr + Math.max(count, 1) * 64;
        check(m._armu_wasm_linux_memory_mappings(p, i, 0, big(ptr), count, big(totalAt)), 'the mappings of a process');
        const v = view(), out: (Mapping & { nameBytes: number })[] = [];
        for (let k = 0; k < Math.min(count, n(v, Math.max(count, 1) * 64)); k++) {
          const at = k * 64, dirty = v.getBigUint64(at + 40, true), bits = v.getUint32(at + 48, true);
          out.push({ start: n(v, at), end: n(v, at + 8), offset: n(v, at + 16), sizeBytes: n(v, at + 24), rssBytes: n(v, at + 32), privateDirtyBytes: dirty === 0xffffffffffffffffn ? null : Number(dirty),
            prot: { read: (bits & 1) !== 0, write: (bits & 2) !== 0, execute: (bits & 4) !== 0 }, shared: (v.getUint32(at + 52, true) & 1) !== 0, nameBytes: v.getUint32(at + 56, true), name: '' });
        }
        return out;
      });
      for (const map of mappings) {
        if (map.nameBytes === 0) continue;
        map.name = scratch(map.nameBytes, (ptr) => {
          check(m._armu_wasm_linux_memory_mapping_name(p, i, BigInt(map.start), big(ptr), map.nameBytes), 'the name of a mapping');
          return decodeText(m.HEAPU8, ptr, ptr + map.nameBytes);
        });
      }
      for (const map of mappings) delete (map as Partial<typeof map>).nameBytes;
      const { mappingCount, ...rest } = proc;
      processes.push({ ...rest, mappings });
    }
    return { run, processes };
  }
  // The record of first touches (linux.h, "First touch"): null for a run that was not started with firstTouchFrames. Chains in the order they first appeared;
  // each has its kind ('instruction', 'call', 'mmap', 'brk' or 'mremap'), its events and bytes, and its addresses, the program counter first.
  firstTouch(): FirstTouch | null {
    const m = this.m, p = this.p, big = typeof p === 'bigint' ? BigInt : Number;
    this.idle('firstTouch');
    if (!m._armu_wasm_linux_first_touch_totals) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no record of first touches');
    if (this.state === 'freed' || this.state === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    const KINDS: TouchChain['kind'][] = ['instruction', 'call', 'mmap', 'brk', 'mremap'];
    const ptr = allocate(m, 80 + 24 + 8 * 256);
    try {
      const view = () => new DataView(m.HEAPU8.buffer, ptr, 80 + 24 + 8 * 256);
      if (m._armu_wasm_linux_first_touch_totals(p, big(ptr)) < 0) throw new ArmuserError('ERR_ARMUSER_INTERNAL', 'the record of first touches failed');
      let v = view();
      const t: FirstTouch = { frames: v.getUint32(0, true), chainsMax: Number(v.getBigUint64(16, true)), droppedEvents: Number(v.getBigUint64(24, true)), droppedBytes: Number(v.getBigUint64(32, true)), pages: Number(v.getBigUint64(40, true)), chains: [] };
      const count = Number(v.getBigUint64(8, true));
      if (t.frames === 0) return null;
      for (let i = 0; i < count; i++) {
        if (m._armu_wasm_linux_first_touch_chain(p, i, big(ptr + 80), big(ptr + 104), 256) < 0) throw new ArmuserError('ERR_ARMUSER_INTERNAL', 'the record of first touches failed');
        v = view();
        const frames = v.getUint32(84, true), addresses: number[] = [];
        for (let k = 0; k < Math.min(frames, 256); k++) addresses.push(Number(v.getBigUint64(104 + 8 * k, true)));
        t.chains.push({ kind: KINDS[v.getUint32(80, true)], events: Number(v.getBigUint64(88, true)), bytes: Number(v.getBigUint64(96, true)), addresses });
      }
      return t;
    } finally {
      m._free(ptr);
    }
  }
  [Symbol.dispose](): void { this.free(); }
  free(): void {
    this.idle('free');
    if (this.state === 'freed') return;
    releaseWorkers(this);   // armu_linux_free ignores a call while workers are attached (linux.h)
    this.dropInbound('the session was freed');
    this.state = 'freed';   // a save still pending must not bring the session back to running
    try {
      this.log?.close();
    } finally {
      if (!this.hostFailed) this.m._armu_wasm_linux_free(this.p);   // after a host failure the module's frames are half-run: the instance is dropped as it is
    }
  }
  // A copy of the linear memory, the mutable globals the module exports (a module that exports none has an empty list), the handle of the run and the
  // fingerprint of the build. Only the plain module has one: the Emscripten module keeps state in JavaScript. With dropCodeCache the decoded code is dropped
  // first (linux.h, armu_linux_drop_code_cache): the snapshot has fewer non-zero bytes, and the code is decoded again where the run, or its restore, executes it.
  snapshot(options?: SnapshotOptions): Snapshot {
    const snapshot = this.snapshotView(options);
    snapshot.memory = snapshot.memory.slice();
    return snapshot;
  }

  // Borrow the memory only until the next call into the module.
  snapshotView({ dropCodeCache = false }: SnapshotOptions = {}): Snapshot {
    this.idle('snapshot');
    if (!this.m.instance) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'only the plain module has a snapshot: the Emscripten module keeps state in JavaScript');
    if (this.state !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}: take the snapshot before save() or after it failed`);
    if (this.fingerprint === null) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', this.why ?? 'the build of this module is not known: give the fingerprint option with the module');
    this.refuseWithWorkers('a snapshot');
    this.dropScratch();
    if (dropCodeCache && this.m._armu_wasm_linux_drop_code_cache(this.p) !== 0) throw new ArmuserError('ERR_ARMUSER_INTERNAL', 'the decoded code could not be dropped');
    const globals: Snapshot['globals'] = [];
    for (const [name, value] of Object.entries(this.m.instance.exports)) {
      if (!(value instanceof WebAssembly.Global)) continue;
      // oxlint-disable-next-line no-self-assign -- the write is the test
      try { value.value = value.value; } catch { continue; }   // an immutable global throws on a write
      globals.push([name, value.value]);
    }
    const snapshot: Snapshot = { format: SNAPSHOT_FORMAT, fingerprint: this.fingerprint, memory: new Uint8Array(this.m.memory.buffer), globals, handle: this.p };
    if (this.ended && this.ended !== 'module') snapshot.driverStop = { ...this.ended };
    return snapshot;
  }
  // A compact snapshot of the run (linux.h, "Compact snapshot and the page source"): the memory the module keeps, without the guest pages and the decoded
  // code, and the guest pages apart, in groups, for a restore that brings in only the pages the restored run touches. Only a session of the plain
  // module that was started with compactReserveBytes has one. The session goes on afterwards, as a restore of the snapshot does, with the returned
  // snapshot as its page source: keep the snapshot for as long as the session steps. Options: groupPages (1, 2, 4, 8 or 16; default 4), deflate and
  // inflate (CompactOptions above). Throws, by name, with the session running in the form it had: for a session of another state, a module that
  // exports a mutable global (the format has no place for one), a run without the reserve or whose kept memory outgrew it, and whatever
  // armu_linux_set_page_source refuses (a run that records first touches, a run that has a page source already, no memory).
  //
  // The stored format 'compact-1', byte for byte. Two strings of bytes, head and groups, which an embedder stores one after the other or apart: a
  // restore needs head whole and at once, and of groups only what the page source is asked for. Every number is little-endian and unsigned.
  //   head
  //     offset  bytes  what
  //     0       16     the ASCII characters "compact-1", then 7 bytes of 0
  //     16      32     the fingerprint of the build: the SHA-256 of the bytes of the module
  //     48      8      the handle of the run, an address below keptBytes
  //     56      8      keptBytes: the bytes of linear memory the restored instance begins with, a multiple of 65536
  //     64      8      headBytes: the length of head, where groups begins when the two are stored as one
  //     72      8      groupsBytes: the length of groups
  //     80      4      groupPages: the 4096-byte pages of a group: 1, 2, 4, 8 or 16
  //     84      4      B: the blocks
  //     88      4      K: the kept pages
  //     92      4      N: the groups
  //     96      4 B    for each block, from block 0 on, its pages (memory_bytes / 4096)
  //     then    4 K    the numbers of the kept pages, ascending: page n is the bytes [4096 n, 4096 n + 4096) of the linear memory, below keptBytes
  //     then    24 N   the index, one entry for each group, ascending by block and then by group:
  //                      0   4   block
  //                      4   4   group: the group holds the pages [group * groupPages, group * groupPages + groupPages) of the block, cut at its end
  //                      8   8   offset: where the bytes of the group begin in groups; that of the first entry is 0, and that of every other is the
  //                              offset of the entry before it plus its length
  //                      16  4   length: the bytes the group has in groups
  //                      20  4   coding: 0, the bytes are the pages themselves (length = 4096 times the pages of the group);
  //                              1, the bytes are one raw deflate stream (RFC 1951, no zlib or gzip wrapper) that inflates to exactly those pages
  //     then    4096 K the kept pages, in the order of their numbers; head ends with the last of them
  //   groups           the bytes of the groups, in the order of the index, with nothing between them
  // A kept page that is not listed is zero. A page of a block that lies in no listed group is zero: the writer lists a group when one of its pages
  // holds something that is not zero, and stores the other pages of a listed group as zeros. The mutable globals a snapshot of format 1 lists are
  // not stored: compactSnapshot refuses a module that exports one.
  // Why two codings and no more. The page source answers synchronously, inside a step. A runtime of the web has no synchronous inflate (a
  // DecompressionStream is asynchronous), so coding 0 is the form every runtime reads with no code at all, for an embedder that compresses what it
  // stores as a whole or keeps the groups where memory does not count. Raw deflate is the one compression that Node inflates synchronously
  // (node:zlib) and that CompressionStream writes on every runtime. The coding is per group, so a writer keeps a group that does not
  // shrink as it is. The size of a group is a field, and so are the counts: a snapshot written with other choices is still 'compact-1'. Another
  // coding or another layout is another name in the first 16 bytes, which a reader that knows only this one refuses by name.
  compactSnapshot({ groupPages = 4, deflate, inflate }: CompactOptions = {}): CompactSnapshot {
    const m = this.m, p = this.p, big = typeof p === 'bigint' ? BigInt : Number;
    if (this.log) unsupported('a change to a snapshot page source');
    this.idle('compactSnapshot');
    if (!m.instance) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'only the plain module has a compact snapshot: the Emscripten module keeps state in JavaScript');
    if (!m._armu_wasm_linux_set_page_source) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no compact snapshot');
    if (this.state !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}: take the snapshot before save() or after it failed`);
    if (this.ended) throw new ArmuserError('ERR_ARMUSER_STATE', 'an ended run has no compact snapshot');
    if (this.fingerprint === null) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', this.why ?? 'the build of this module is not known: give the fingerprint option with the module');
    if (!GROUP_PAGES.includes(groupPages)) throw new RangeError('groupPages is 1, 2, 4, 8 or 16');
    if ((deflate !== undefined && typeof deflate !== 'function') || (inflate !== undefined && typeof inflate !== 'function')) throw new TypeError('deflate and inflate are functions');
    if (deflate !== undefined && inflate === undefined) throw new TypeError('deflate needs inflate: the session that goes on reads its groups back');
    if (m.pageSource) throw new ArmuserError('ERR_ARMUSER_STATE', 'the session has a page source already: it has no second compact snapshot');
    this.refuseWithWorkers('a compact snapshot');
    this.dropScratch();
    for (const [name, value] of Object.entries(m.instance.exports)) {
      if (!(value instanceof WebAssembly.Global)) continue;
      let mutable = true;
      // oxlint-disable-next-line no-self-assign -- the write is the test
      try { value.value = value.value; } catch { mutable = false; }   // an immutable global throws on a write
      if (mutable) throw new ArmuserError('ERR_ARMUSER_UNIMPL', `the module exports the mutable global ${name}, which the compact format has no place for`);
    }
    const check = (r: number, entry: string): void => { if (r < 0) throw refused(entry, r); };
    const scratch = <T>(bytes: number, f: (ptr: number) => T): T => {
      const ptr = allocate(m, bytes);
      try { return f(ptr); } finally { m._free(ptr); }
    };
    // The blocks: process b of the memory report, with the pages of its memory (memory_bytes / 4096).
    const processes = scratch(96, (ptr) => {
      check(m._armu_wasm_linux_memory_run(p, big(ptr)), 'armu_wasm_linux_memory_run');
      return Number(new DataView(m.HEAPU8.buffer, ptr, 64).getBigUint64(0, true));
    });
    const blockPages: number[] = [];
    for (let b = 0; b < processes; b++) {
      blockPages.push(scratch(104, (ptr) => {
        check(m._armu_wasm_linux_memory_process(p, b, big(ptr)), 'armu_wasm_linux_memory_process');
        return Number(new DataView(m.HEAPU8.buffer, ptr, 72).getBigUint64(32, true)) / PAGE;
      }));
    }
    // The groups. A group is listed when one of its pages holds something that is not zero (the layer may call a page held that is all zero).
    const entries: Record<'block' | 'group' | 'offset' | 'length' | 'coding', number[]> = { block: [], group: [], offset: [], length: [], coding: [] }, pieces: Uint8Array[] = [];
    let groupsBytes = 0;
    scratch(groupPages * PAGE, (ptr) => {
      for (let b = 0; b < blockPages.length; b++) {
        for (let g = 0; g * groupPages < blockPages[b]; g++) {
          const pages = Math.min(groupPages, blockPages[b] - g * groupPages);
          const held = m._armu_wasm_linux_block_read(p, b, g * groupPages, pages, big(ptr));
          check(held, 'armu_wasm_linux_block_read');
          if (held === 0) continue;
          const bytes = new Uint8Array(m.memory.buffer, ptr, pages * PAGE);
          if (isZero(bytes, 0, bytes.length)) continue;
          let stored = bytes.slice(), coding = 0;
          if (deflate !== undefined) {
            const packed = deflate(stored.slice());
            if (!(packed instanceof Uint8Array)) throw new TypeError('deflate returned no Uint8Array');
            if (packed.length > 0 && packed.length < stored.length) { stored = packed.slice(); coding = 1; }
          }
          entries.block.push(b); entries.group.push(g); entries.offset.push(groupsBytes); entries.length.push(stored.length); entries.coding.push(coding);
          pieces.push(stored);
          groupsBytes += stored.length;
        }
      }
    });
    const groups = new Uint8Array(groupsBytes);
    for (let at = 0, i = 0; i < pieces.length; at += pieces[i].length, i++) groups.set(pieces[i], at);
    // The session goes on from the change of form with the groups as its page source, so the source is in place before the layer changes the form. A
    // refusal that leaves the run as it was takes it away again.
    m.pageSource = groupSource({ groupPages, blockPages, entries, groups, inflate });
    const r = this.guarded(() => m._armu_wasm_linux_set_page_source(p));
    if (r < 0) {
      // The wasm entry also closes the kept memory after the change, and refuses there with the same code: the totals tell whether the form changed.
      let changed = false;
      try { changed = this.pageSourceTotals() !== null; } catch { /* a stub or a failed read: the form did not change */ }
      if (!changed) m.pageSource = null;
      throw refused('armu_wasm_linux_set_page_source', r, changed ? ': the run goes on in its new form, and has no compact snapshot' : '');
    }
    // Nothing allocates from here to the copy: the kept memory is [0, keptEnd), and what is written there is part of the snapshot.
    const keptEnd = address(m._armu_wasm_kept_end());
    if (keptEnd === 0 || keptEnd % 65536 !== 0 || keptEnd > m.memory.buffer.byteLength) throw new ArmuserError('ERR_ARMUSER_INTERNAL', `armu_wasm_kept_end answered ${keptEnd}: the run goes on in its new form, and has no compact snapshot`);
    const heap = new Uint8Array(m.memory.buffer), kept = [];
    for (let at = 0; at < keptEnd; at += PAGE) if (!isZero(heap, at, PAGE)) kept.push(at / PAGE);
    const B = blockPages.length, K = kept.length, N = pieces.length, headBytes = 96 + 4 * B + 4 * K + 24 * N + PAGE * K;
    const head = new Uint8Array(headBytes), v = new DataView(head.buffer);
    head.set(new TextEncoder().encode(COMPACT_FORMAT));
    for (let i = 0; i < 32; i++) head[16 + i] = parseInt(this.fingerprint.slice(2 * i, 2 * i + 2), 16);
    v.setBigUint64(48, BigInt(p), true);
    v.setBigUint64(56, BigInt(keptEnd), true);
    v.setBigUint64(64, BigInt(headBytes), true);
    v.setBigUint64(72, BigInt(groupsBytes), true);
    v.setUint32(80, groupPages, true);
    v.setUint32(84, B, true);
    v.setUint32(88, K, true);
    v.setUint32(92, N, true);
    let at = 96;
    for (const pages of blockPages) { v.setUint32(at, pages, true); at += 4; }
    for (const page of kept) { v.setUint32(at, page, true); at += 4; }
    for (let i = 0; i < N; i++) {
      v.setUint32(at, entries.block[i], true);
      v.setUint32(at + 4, entries.group[i], true);
      v.setBigUint64(at + 8, BigInt(entries.offset[i]), true);
      v.setUint32(at + 16, entries.length[i], true);
      v.setUint32(at + 20, entries.coding[i], true);
      at += 24;
    }
    for (const page of kept) { head.set(heap.subarray(page * PAGE, page * PAGE + PAGE), at); at += PAGE; }
    return { format: COMPACT_FORMAT, head, groups };
  }
  // Workers of the run (workers.ts). Between two steps; drive may be stepping the session meanwhile.
  async attachWorkers(workers: readonly WorkerLike[], options?: AttachWorkersOptions): Promise<void> {
    if (this.log) unsupported('worker scheduling');
    this.idle('attachWorkers');
    return attachWorkers(this, workers, options);
  }
  async detachWorkers(options?: AttachWorkersOptions): Promise<void> {
    if (this.log) unsupported('worker scheduling');
    this.idle('detachWorkers');
    return detachWorkers(this, options);
  }
  // The stacks of attached workers and the board's marks of them are in the memory a snapshot copies (linux.h, "Snapshot and restore"): a snapshot needs none
  // attached, nor on their way to attach.
  refuseWithWorkers(what: string): void {
    const attached = workersPending(this);
    if (attached !== 0) throw new ArmuserError('ERR_ARMUSER_STATE', `${attached} workers are attached to the run: ${what} is taken once they have left`);
  }
  // A call into the module that may run a host function or the page source, which can throw: as in a step, the module is then in the middle of a call for good.
  guarded<T>(f: () => T): T {
    this.stepping = true;
    try {
      return f();
    } catch (e) {
      this.state = 'failed';
      this.hostFailed = true;
      this.dropInbound('the session failed');
      throw e;
    } finally {
      this.stepping = false;
    }
  }
  // The resident limit of a run that has a page source, in bytes (linux.h, armu_linux_set_resident_limit; 0: none). Between two steps.
  setResidentLimit(bytes: number): void {
    this.idle('setResidentLimit');
    const mib = wholeMiB('a resident limit', bytes, 0, 4293918720);
    if (!this.m._armu_wasm_linux_set_resident_limit) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no page source');
    if (this.state !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}: it does not run`);
    const r = this.guarded(() => this.m._armu_wasm_linux_set_resident_limit(this.p, mib));
    if (r < 0) throw refused('armu_wasm_linux_set_resident_limit', r);
  }
  // Swap (linux.h, "Swap"): the place a run that has a pageSource function writes pages to, so that the resident limit also takes the pages it stored to.
  // swapOut(block, page, count, bytes) keeps the bytes and returns true; the page source must give them back for (block, page) afterwards. Between
  // two steps.
  setSwapOut(swapOut: SwapOut): void {
    this.idle('setSwapOut');
    if (typeof swapOut !== 'function') throw new TypeError('swapOut is a function (block, page, count, bytes) => boolean');
    if (!this.m._armu_wasm_linux_set_swap_out) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no swap');
    if (this.state !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}: it does not run`);
    if (!this.m.pageSource) throw new ArmuserError('ERR_ARMUSER_STATE', SWAP_NEEDS_SOURCE);
    const before = this.m.swapOut;
    this.m.swapOut = swapOut;
    const r = this.guarded(() => this.m._armu_wasm_linux_set_swap_out(this.p));
    if (r < 0) {
      this.m.swapOut = before;
      throw refused('armu_wasm_linux_set_swap_out', r);
    }
  }
  // After a step that returned a fetch: what the step wants (linux.h, armu_linux_fetch_requests), as { kind: 'pages', block, page, count, pid } and
  // { kind: 'file', fd, path, offset, length, pid }; an empty list after any other outcome. Between two steps. Throws by name where the module
  // does not fetch (ARMU_ERR_UNIMPL).
  fetchRequests(): FetchRequest[] {
    const m = this.m, p = this.p, big = typeof p === 'bigint' ? BigInt : Number;
    this.idle('fetchRequests');
    if (!m._armu_wasm_linux_fetch_requests) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no list of contents to fetch');
    if (this.state === 'freed' || this.state === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    const PATH_MAX = 4096, ptr = allocate(m, FETCH_REQUESTS_MAX * FETCH_REQUEST_BYTES + 8 + PATH_MAX);
    try {
      const total = ptr + FETCH_REQUESTS_MAX * FETCH_REQUEST_BYTES, name = total + 8;
      const r = m._armu_wasm_linux_fetch_requests(p, 0, big(ptr), FETCH_REQUESTS_MAX, big(total));
      if (r < 0) throw refused('armu_wasm_linux_fetch_requests', r);
      const count = Number(new DataView(m.HEAPU8.buffer, total, 8).getBigUint64(0, true)), list: FetchRequest[] = [];
      for (let i = 0; i < count; i++) {
        const v = new DataView(m.HEAPU8.buffer, ptr + i * FETCH_REQUEST_BYTES, FETCH_REQUEST_BYTES), pid = Number(v.getBigInt64(40, true));
        if (v.getUint32(0, true) === FETCH_PAGES) {
          list.push({ kind: 'pages', block: v.getUint32(4, true), page: v.getUint32(8, true), count: v.getUint32(12, true), pid });
          continue;
        }
        const n = m._armu_wasm_linux_fetch_path(p, i, big(name), PATH_MAX);
        if (n < 0 || n > PATH_MAX) throw refused('armu_wasm_linux_fetch_path', n);
        list.push({ kind: 'file', fd: v.getInt32(16, true), path: decodeText(m.HEAPU8, name, name + n), offset: Number(v.getBigUint64(24, true)), length: Number(v.getBigUint64(32, true)), pid });
      }
      return list;
    } finally {
      m._free(ptr);
    }
  }
  // armu_linux_device_mappings, all of the list: 64 bytes each (linux.h), read a page of them at a time.
  deviceMappings(): DeviceMapping[] {
    const m = this.m, p = this.p, big = typeof p === 'bigint' ? BigInt : Number;
    this.idle('deviceMappings');
    if (!m._armu_wasm_linux_device_mappings) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no devices of the host');
    if (this.state === 'freed' || this.state === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    const ptr = allocate(m, DEVICE_MAPPINGS_PAGE * DEVICE_MAPPING_BYTES + 8), total = ptr + DEVICE_MAPPINGS_PAGE * DEVICE_MAPPING_BYTES, list: DeviceMapping[] = [];
    try {
      for (let count = DEVICE_MAPPINGS_PAGE; list.length < count; ) {
        const r = m._armu_wasm_linux_device_mappings(p, list.length, big(ptr), DEVICE_MAPPINGS_PAGE, big(total));
        if (r < 0) throw refused('armu_wasm_linux_device_mappings', r);
        count = Number(new DataView(m.HEAPU8.buffer, total, 8).getBigUint64(0, true));
        const got = Math.min(DEVICE_MAPPINGS_PAGE, count - list.length);
        if (got <= 0) break;
        for (let i = 0; i < got; i++) {
          const v = new DataView(m.HEAPU8.buffer, ptr + i * DEVICE_MAPPING_BYTES, DEVICE_MAPPING_BYTES);
          list.push({ pid: Number(v.getBigInt64(0, true)), addr: v.getBigUint64(8, true), length: v.getBigUint64(16, true), offset: v.getBigUint64(24, true), rdev: v.getBigUint64(32, true), ino: v.getBigUint64(40, true), prot: v.getUint32(48, true) });
        }
      }
      return list;
    } finally {
      m._free(ptr);
    }
  }
  // What the page source of the run has done (linux.h, armu_page_source_totals), or null for a run without one. Between two steps.
  // armu_linux_jit_stats (compiled.ts).
  jitStats(): JitStats {
    this.idle('jitStats');
    if (!this.m.compiled) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no compiled code (jit.h)');
    if (this.state === 'freed' || this.state === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    return this.m.compiled.stats(this.p);
  }
  pageSourceTotals(): PageSourceTotals | null {
    const m = this.m, p = this.p, big = typeof p === 'bigint' ? BigInt : Number;
    this.idle('pageSourceTotals');
    if (!m._armu_wasm_linux_page_source_totals) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no page source');
    if (this.state === 'freed' || this.state === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${this.state}`);
    const ptr = allocate(m, 128);
    try {
      const r = m._armu_wasm_linux_page_source_totals(p, big(ptr));
      if (r < 0) throw refused('armu_wasm_linux_page_source_totals', r);
      const v = new DataView(m.HEAPU8.buffer, ptr, 96), n = (at: number): number => Number(v.getBigUint64(at, true));
      if (n(0) === 0) return null;
      return { blocks: n(0), residentBytes: n(8), residentPeakBytes: n(16), residentLimitBytes: n(24), sourceBytes: n(32), pagesBroughtIn: n(40), pagesEvicted: n(48), sourceCalls: n(56),
        evictionsAboveLimit: n(64), swapBytes: n(72), pagesSwappedOut: n(80), swapOutFailures: n(88) };
    } finally {
      m._free(ptr);
    }
  }
  // Takes a snapshot and hands it to store. The session is stopped from the call until store has resolved: step() throws meanwhile and for good once it
  // resolved, so nothing runs that the stored snapshot does not hold. If store throws or rejects, the session is running as before and the call rejects with
  // what store raised.
  async save(store: (snapshot: Snapshot) => void | Promise<void>, options?: SnapshotOptions): Promise<void> {
    const snapshot = this.snapshot(options);
    this.state = 'saving';
    try {
      await store(snapshot);
    } catch (e) {
      if (this.state === 'saving') {
        this.state = 'running';
        this.pump();
      }
      throw e;
    }
    if (this.state === 'saving') {
      this.state = 'saved';
      this.dropInbound('the session was saved');
    }
  }
}

/**
 * The loader of the Linux layer. A reference such as (linux.h, "Memory") names the section of the C header that says more:
 * https://github.com/ryo-rm/armuser/blob/main/include/armuser/linux.h (the run, the stops and the snapshot) and https://github.com/ryo-rm/armuser/blob/main/include/armuser/host.h (the host table).
 * An object a call returns gains members in a later release, and an options object gains optional members.
 *
 * Starts a run from a plain module or from the URL of armuser's Emscripten ES module (`glue`). Snapshots require a plain module.
 * Rejects with an ArmuserError whose `code` says why a program could not be loaded (ERR_ARMUSER_FORMAT, _UNIMPL, _NOMEM, _HOST); the session is freed then. Before any other call, a module that does not export `armu_version`, or is of another major version than this loader or older than it, is refused with an ArmuserError whose code is ERR_ARMUSER_MODULE.
 * A module that cannot be fetched or read is refused with the same code.
 */
export function start(options: Starting<StartOptions> | Starting<CoreStartOptions>): Promise<Session>;
export async function start(options: Starting<StartOptions> | Starting<CoreStartOptions>): Promise<Session> {
  const { module, glue, fingerprint: given, host, memoryBytes = 64 * 1048576, reportedMemoryBytes = 0, codeChunkInsns = 0, firstTouchFrames = 0, profilePeriod = 0, profileLimitBytes = 0, exactBudget = false, compactReserveBytes = 0, hostcallRegionSize = 0, processors = 1, jit, aot, aotRecord, compile } = options;
  const { monotonicPassthrough = false } = options;
  if (typeof monotonicPassthrough !== 'boolean') throw new TypeError('monotonicPassthrough is a boolean');
  if (options.directMmap !== undefined && typeof options.directMmap !== 'boolean') throw new TypeError('directMmap is a boolean');
  if (options.waitForSignal !== undefined && typeof options.waitForSignal !== 'boolean') throw new TypeError('waitForSignal is a boolean');
  const log = logs.get(host);
  if (log) {
    if (glue) unsupported('Emscripten glue without a module fingerprint');
    if ('timeoutMs' in options || 'workers' in options || ('signal' in options && options.signal)) unsupported('workers or event-loop deadlines');
  }
  const core = 'core' in options ? options.core : undefined;
  if ('core' in options && 'fds' in options && options.fds !== undefined) throw new TypeError('fds cannot be used with core');
  const size = 'stdioPty' in options ? options.stdioPty : undefined;
  const rows = size?.rows, columns = size?.columns;
  if (size !== undefined) {
    if ('core' in options) throw new TypeError('stdioPty cannot be used with core');
    checkWindow(rows, columns);
    checkStreams(host);
  }
  const { elf = new Uint8Array(0), path, argv = [], env = [], cwd } = 'core' in options ? {} : options;
  if (core === undefined && ((options as StartOptions).elf === undefined) === (path === undefined)) throw new TypeError('a start takes elf or path, one of them');
  const { uid = 0, gid = 0, groups = [] } = options;
  const id = (value: unknown): boolean => Number.isInteger(value) && (value as number) >= 0 && (value as number) < 0xffffffff;
  if (!id(uid) || !id(gid)) throw new RangeError('uid and gid are whole numbers from 0 to 2^32 - 2');
  if (!Array.isArray(groups) || groups.length > GROUPS_MAX || !groups.every(id)) throw new RangeError(`groups is at most ${GROUPS_MAX} whole numbers from 0 to 2^32 - 2`);
  if (cwd !== undefined && !(typeof cwd === 'string' && cwd.startsWith('/') && !cwd.includes('\0') && new TextEncoder().encode(cwd).length < 4096)) throw new RangeError('cwd is an absolute path of at most 4095 bytes');
  if (core !== undefined && (typeof core?.read !== 'function' || !(typeof core.size === 'bigint' ? core.size >= 0n : Number.isSafeInteger(core.size) && core.size >= 0))) throw new TypeError('core is { size, read } with a size of whole bytes');
  // The layer takes the strings one after the other, each ended by a NUL: one that holds a NUL would be two, and the last string would be dropped.
  for (const x of [...argv, ...env, path ?? '']) if (String(x).includes('\0')) throw new TypeError('an argument, an environment string or the path holds a NUL');
  // A number the layer would refuse as a bad argument is one here, before the module is touched (an ARMU_ERR_ARG is a RangeError).
  if (![0, 32, 64, 128, 256, 512, 1024].includes(codeChunkInsns)) throw new RangeError('codeChunkInsns is 0, 32, 64, 128, 256, 512 or 1024');
  if (!Number.isInteger(firstTouchFrames) || firstTouchFrames < 0 || firstTouchFrames > 128) throw new RangeError('firstTouchFrames is a whole number from 0 to 128');
  if (!Number.isSafeInteger(profilePeriod) || profilePeriod < 0) throw new RangeError('profilePeriod is a whole number from 0 to 2^53 - 1');
  if (!Number.isSafeInteger(profileLimitBytes) || profileLimitBytes < 0) throw new RangeError('profileLimitBytes is a whole number from 0 to 2^53 - 1');
  const compactReserveMiB = wholeMiB('compactReserveBytes', compactReserveBytes, 0, 4293918720);
  if (profilePeriod !== 0 && profileLimitBytes > 0 && profileLimitBytes < 864) throw new RangeError('profileLimitBytes must be 0 or at least 864 for the sample types');
  // The module takes the size as a u32 of MiB, which the call would wrap: ARMU_LINUX_MEMORY_BYTES_MIN and ARMU_LINUX_MEMORY_BYTES_MAX of linux.h bound it here.
  const memoryMiB = wholeMiB('memoryBytes', memoryBytes, 1048576, 1099511627776);
  if (!Number.isSafeInteger(reportedMemoryBytes) || reportedMemoryBytes < 0) throw new RangeError('reportedMemoryBytes must be a nonnegative safe integer');
  if (!Number.isInteger(hostcallRegionSize) || hostcallRegionSize < 0 || hostcallRegionSize > HOSTCALL_REGION_LO) throw new RangeError('hostcallRegionSize is a whole number of bytes from 0 to 2^47');
  if (!Number.isInteger(processors) || processors < 1 || processors > PROCESSORS_MAX) throw new RangeError(`processors is a whole number from 1 to ${PROCESSORS_MAX}`);
  const code = { jit, aot, aotRecord, compile };
  checkCompiledOptions(code);
  const { m, fingerprint: print, why } = await load({ module, glue, fingerprint: given }, host, compactReserveMiB);
  if (log) {
    if (!print) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', 'a tape needs the module fingerprint');
    const program = core ? { core: BigInt(core.size) } : path !== undefined ? { path } : { elf: await fingerprint(elf) };
    if (!m.instance || !m._armu_wasm_linux_instructions || !m._armu_wasm_linux_pc) unsupported('a module without instruction positions');
    const version = (m.instance.exports as unknown as Exports).armu_version() >>> 0;
    log.begin({ version, fingerprint: print, width: m.wide ? 64 : 32, program, config: {
      argv, env, cwd: cwd ?? '/', uid, gid, groups, memoryBytes, reportedMemoryBytes, monotonicPassthrough, codeChunkInsns,
      firstTouchFrames, profilePeriod, profileLimitBytes, exactBudget, compactReserveBytes, hostcallRegionSize, processors,
      directMmap: options.directMmap ?? false, waitForSignal: options.waitForSignal ?? false, stdioPty: size && { rows: size.rows, columns: size.columns },
      fds: 'fds' in options ? options.fds : undefined,
    } });
    log.coreFile = core;
    if (log.snapshot) {
      const snapshot = log.snapshot;
      log.snapshot = undefined;
      await writeSnapshot(m, print, snapshot, 'base' in snapshot ? snapshot.base : undefined);
      const session = restoredSession(m, snapshot, print, why, host, log);
      if (!core && !path) session.program = { name: String(argv[0] ?? ''), bytes: elf, buildId: buildId(elf) };
      return finishRestore(session, undefined, undefined, undefined, code);
    }
  }
  if (size !== undefined) checkPtyExports(m);
  if (monotonicPassthrough && !m._armu_wasm_linux_new_with_options) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this module cannot set monotonicPassthrough');
  if (reportedMemoryBytes && !m._armu_wasm_linux_new_with_reported_memory) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this module cannot set reportedMemoryBytes');
  if (!m.wide && profileLimitBytes > 0xffffffff) throw new RangeError('profileLimitBytes exceeds 4 GiB - 1 on wasm32');
  if (processors !== 1 && !m.shared) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'only the plain module over a shared memory (armuser_linux_threads.wasm) tells the guest of more than one processor');
  // The entry points of the Linux layer take and return pointers and sizes as BigInt in a memory64 module and as Number in a wasm32 module. Emscripten's own
  // malloc, free and UTF8ToString take Numbers in both. The process handle is opaque: it only goes back to the module. At the boundary, wide says which module
  // this is, big converts what goes in, and Number converts a pointer that comes out.
  const big = m.wide ? BigInt : Number;
  // The bytes in the memory of the module for the call that reads them; 0 where there are none or the module has no memory.
  const copied = (bytes: Uint8Array): number => {
    const at = bytes.length === 0 ? 0 : m._malloc(bytes.length);
    if (at) m.HEAPU8.set(bytes, at);
    return at;
  };
  const cwdBytes = new TextEncoder().encode(cwd === undefined ? '' : `${cwd}\0`), groupBytes = new Uint8Array(Uint32Array.from(groups).buffer);
  const cwdPtr = copied(cwdBytes), groupsPtr = copied(groupBytes);
  if ((!cwdPtr && cwdBytes.length !== 0) || (!groupsPtr && groupBytes.length !== 0)) throw new ArmuserError('ERR_ARMUSER_NOMEM', 'the module has no memory for the directory and the groups');
  const args: Parameters<Exports['armu_wasm_linux_new']> = [memoryMiB, codeChunkInsns, firstTouchFrames, exactBudget ? 1 : 0, BigInt(hostcallRegionSize), BigInt(profilePeriod), BigInt(profileLimitBytes), host.ioctl ? 1 : 0, uid, gid, big(cwdPtr), big(groupsPtr), groups.length, processors];
  const p = monotonicPassthrough ? m._armu_wasm_linux_new_with_options!(...args, BigInt(reportedMemoryBytes), 1)
    : reportedMemoryBytes ? m._armu_wasm_linux_new_with_reported_memory!(...args, BigInt(reportedMemoryBytes)) : m._armu_wasm_linux_new(...args);
  if (cwdPtr) m._free(cwdPtr);
  if (groupsPtr) m._free(groupsPtr);
  const s = new SessionImpl(m, p, print, why, host);
  if (log && p) s.attachLog(log);
  if (core === undefined && path === undefined) s.program = { name: String(argv[0] ?? ''), bytes: elf, buildId: buildId(elf) };
  // A program that cannot be loaded is no run: the session is freed and start rejects, with the code of the refusal.
  const refuse = (code: ArmuserErrorCode | (string & {}), message: string): ArmuserError => {
    if (s.state === 'running') s.free();
    return new ArmuserError(code, message);
  };
  if (!p) throw new ArmuserError('ERR_ARMUSER_NOMEM', messageOf(s) || 'the module could not make a run');
  if (options.directMmap) {
    const status = m._armu_wasm_linux_set_direct_mmap?.(p, 1) ?? ARMU_ERR_UNIMPL;
    if (status < 0) {
      s.free();
      throw refused('armu_wasm_linux_set_direct_mmap', status);
    }
  }
  if (options.waitForSignal) {
    const status = m._armu_wasm_linux_set_wait_for_signal?.(p, 1) ?? ARMU_ERR_UNIMPL;
    if (status < 0) {
      s.free();
      throw refused('armu_wasm_linux_set_wait_for_signal', status);
    }
  }
  if (core !== undefined) {
    applyCompiled(s, code);
    s.log = log;
    return startCore(s, core, refuse);
  }
  applyCompiled(s, code, true);
  const strings = new TextEncoder().encode([...argv, ...env].map((x) => x + '\0').join(''));
  const stringsPtr = m._malloc(strings.length);
  // malloc answers 0 when the module has no memory: address 0 is the module's own data, so nothing is written there.
  if (!stringsPtr && strings.length !== 0) throw refuse('ERR_ARMUSER_NOMEM', 'the module has no memory for the arguments of the program');
  m.HEAPU8.set(strings, stringsPtr);
  m.programSource = (offset, dst) => {
    const at = Number(offset);
    dst.set(elf.subarray(at, at + dst.length));
    return 0;
  };
  const pathBytes = new TextEncoder().encode(path === undefined ? '' : `${path}\0`), pathPtr = copied(pathBytes);
  if (!pathPtr && pathBytes.length !== 0) throw refuse('ERR_ARMUSER_NOMEM', 'the module has no memory for the path of the program');
  let loaded;
  try {
    if (path === undefined) loaded = m._armu_wasm_linux_exec_source(p, BigInt(elf.length), big(stringsPtr), argv.length, env.length);
    // A start by path asks for the contents of files that are not at hand, as a step does.
    else while ((loaded = m._armu_wasm_linux_exec_path(p, big(pathPtr), big(stringsPtr), argv.length, env.length)) === -1) {
      let why;
      try {
        why = await fetchRound(s, s.fetchRequests(), undefined);
      } catch (e) {
        s.free();
        throw e;
      }
      if (why !== null) throw refuse('ERR_ARMUSER_HOST', why);
    }
  } catch (e) {
    if (s.state !== 'running') throw e;
    // A host function threw while the program was loaded (the layer reads the interpreter of a dynamically linked program through the host): the module
    // stopped in the middle of a call, as in a step, so nothing enters it again, its buffers included.
    s.state = 'failed';
    s.hostFailed = true;
    throw e;
  }
  m.programSource = null;
  m._free(stringsPtr);
  if (pathPtr) m._free(pathPtr);
  // Id 6 is a bad argument, which the checks above rule out: a TypeError names it should one get through.
  if (loaded === 6) throw new TypeError(messageOf(s));
  if (loaded !== 0) throw refuse(EXEC_CODES[loaded] ?? 'ERR_ARMUSER_HOST', messageOf(s));
  applyCompiled(s, code);
  if ('fds' in options && options.fds !== undefined) {
    try {
      for (const [fd, hostFd] of options.fds) s.installFd(fd, hostFd);
    } catch (error) {
      s.free();
      throw error;
    }
  }
  if (size !== undefined) {
    const handle = s.guarded(() => m._armu_wasm_linux_pty_master_open_stdio(p, rows!, columns!));
    if (handle < 0) {
      const error = failure(handle, 'stdioPty ' + (messageOf(s) || 'open failed'));
      s.free();
      throw error;
    }
    s.ptyMaster = new Master(s, handle);
  }
  s.log = log;
  s.boundary();
  return s;
}

// The start from a core file: the read function goes on the module for the life of the session, since the run reads pages through it when the guest
// touches them. A read that throws or answers another length is a failure of the host, which the layer reports by name.
function coreSource(core: CoreFile): (offset: bigint, dst: Uint8Array) => number {
  return (offset, dst) => {
    try {
      const bytes = core.read(offset, dst.length);
      if (!(bytes instanceof Uint8Array) || bytes.length !== dst.length) return ARMU_ERR_HOST;
      dst.set(bytes);
      return 0;
    } catch {
      return ARMU_ERR_HOST;
    }
  };
}

function startCore(s: SessionImpl, core: CoreFile, refuse: (code: ArmuserErrorCode | (string & {}), message: string) => ArmuserError): SessionImpl {
  const m = s.m, read = coreSource(core);
  m.coreSource = s.log ? s.log.core(read) : read;
  const r = m._armu_wasm_linux_exec_core(s.p, BigInt(core.size));
  if (r === 6) throw new TypeError(messageOf(s));
  if (r !== 0) throw refuse(EXEC_CODES[r] ?? 'ERR_ARMUSER_HOST', messageOf(s));
  s.boundary();
  return s;
}

/**
 * A new instance of the plain module, with the memory of `snapshot` (whole, or without its zero pages: those are written page by page) written back and `host` as its host. Throws an ArmuserError (ERR_ARMUSER_FINGERPRINT or ERR_ARMUSER_FORMAT) if the snapshot is not of the
 * build of `module`. The result is a running session: pass it to `drive`.
 * Before any other call, a module that does not export `armu_version`, or is of another major version than this loader or older than it, is refused with an ArmuserError whose code is ERR_ARMUSER_MODULE.
 * A module that cannot be fetched or read is refused with the same code.
 */
// A new instance of the plain module with the memory of a snapshot (whole or without its zero pages) written back: the layer carries on, with host as its host, from where the snapshot was
// taken. The snapshot must be of the same build: a restore into another one is refused by name (an ArmuserError, ERR_ARMUSER_FINGERPRINT or ERR_ARMUSER_FORMAT), whatever the two have in common. The
// memory of the new instance grows to the size of the snapshot first, then is overwritten whole.
// A compact snapshot ({ format: 'compact-1', head }) comes with pageSource, the function that gives the guest pages back: pageSource(block, page, count)
// returns the count * 4096 bytes of the pages [page, page + count) of the block, synchronously, in a Uint8Array that is read before the next call
// (compactPageSource makes one over the groups of the snapshot). The instance begins with the kept memory alone, and a page gets memory when the run
// first touches it. residentLimitBytes sets the resident limit of the restored run (Session.setResidentLimit; default: that of the snapshot, none).
// A snapshot of format 1 that was taken of a session with a page source takes pageSource too.
// fetchPages is the page source of an embedder whose pages are not in memory (FetchPages above): drive awaits it when a step returned
// a fetch outcome, and the pages it brought are what the layer's next asks for them find. swapOut is Session.setSwapOut of the restored run: a run that
// had swap when the snapshot was taken has it again, and writes through this one, which must find the blocks written before the snapshot as they were then.
export async function restore(options: {
  module: ModuleSource; fingerprint?: string; host: Host & DriveHooks;
  /** A snapshot of format 1 in any of its three forms, or the head of a compact snapshot.
   * With a recording host, pass checkpoint.snapshot directly to continue the tape from that position. */
  snapshot: Snapshot | SparseSnapshot | ArrivingSnapshot | Pick<CompactSnapshot, 'format' | 'head'>;
  /**
   * With a compact snapshot: what gives the guest pages back (`compactPageSource` makes one over the groups). The memory of the new instance is then
   * the kept memory alone, and grows as the run touches pages. A `Snapshot` of format 1 taken of a session that has a page source needs it too.
   */
  pageSource?: PageSource;
  /**
   * With a compact snapshot whose pages are not in memory: `drive` awaits it when a step returned a fetch. Given alone, every page is
   * fetched; given with `pageSource`, the pages for which that one returns FETCH_FIRST are. A compact snapshot takes one of the two at least.
   * It belongs to the session, as `pageSource` does.
   */
  fetchPages?: FetchPages;
  /** `Session.setResidentLimit` of the restored run, in bytes, as there. Default: the limit of the snapshot. */
  residentLimitBytes?: number;
  /** `Session.setSwapOut` of the restored run, set before the limit. A run that had swap at its snapshot needs it to write pages out again. Needs `pageSource`. */
  swapOut?: SwapOut;
  /** `StartOptions.waitForSignal` of the restored run. Default: the setting of the snapshot. */
  waitForSignal?: boolean;
} & CompiledCodeOptions): Promise<Session> {
  const log = logs.get(options.host);
  const { module, fingerprint: given, host, snapshot, pageSource, fetchPages, residentLimitBytes, swapOut, waitForSignal, jit, aot, aotRecord, compile } = options;
  if (waitForSignal !== undefined && typeof waitForSignal !== 'boolean') throw new TypeError('waitForSignal is a boolean');
  // A snapshot holds no settings of compiled code: the restored run has those given here (linux.h, "Compiled code").
  const code = { jit, aot, aotRecord, compile };
  checkCompiledOptions(code);
  if (fetchPages !== undefined && typeof fetchPages !== 'function') throw new TypeError('fetchPages is a function (block, page, count) => Promise<Uint8Array>');
  if (residentLimitBytes !== undefined) wholeMiB('residentLimitBytes', residentLimitBytes, 0, 4293918720);
  if (pageSource !== undefined && typeof pageSource !== 'function') throw new TypeError('pageSource is a function (block, page, count) => Uint8Array');
  if (swapOut !== undefined && typeof swapOut !== 'function') throw new TypeError('swapOut is a function (block, page, count, bytes) => boolean');
  if (swapOut !== undefined && pageSource === undefined) throw new TypeError(SWAP_NEEDS_SOURCE);
  const compact = snapshot?.format === COMPACT_FORMAT;
  if (log) {
    if (compact || pageSource || fetchPages || swapOut) unsupported('a snapshot with a separate page source');
    if (waitForSignal !== undefined || residentLimitBytes !== undefined) unsupported('changes to checkpoint session settings');
    log.branch(snapshot as Snapshot);
  }
  // The head is read before the module is: a snapshot that was cut or made wrongly is refused by name, with nothing allocated.
  const parsed = compact ? parseHead((snapshot as Pick<CompactSnapshot, 'format' | 'head'>).head) : null;
  if (compact && pageSource === undefined && fetchPages === undefined) throw new TypeError('a compact snapshot is restored with the pageSource option (compactPageSource(snapshot) makes one) or with fetchPages');
  const { m, fingerprint: print, why } = await load({ module, fingerprint: given }, host);
  m.fetchPages = fetchPages ?? null;
  if (print === null) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', why ?? 'the build of this module is not known: give the fingerprint option with the module');
  if (compact) return restoreCompact({ m, print, why, host, parsed, head: (snapshot as Pick<CompactSnapshot, 'format' | 'head'>).head, pageSource, residentLimitBytes, swapOut, waitForSignal, code });
  await writeSnapshot(m, print, snapshot);
  m.pageSource = pageSource ?? null;
  const session = restoredSession(m, snapshot, print, why, host, log);
  return finishRestore(session, residentLimitBytes, swapOut, waitForSignal, code);
}

function restoredSession(m: PlainMod, snapshot: Pick<Snapshot, 'handle' | 'driverStop'>, print: string, why: string | undefined, host: Host & DriveHooks, log?: Log): SessionImpl {
  if (log) {
    // A tape continues with the same host state. Ordinary restore rebases clocks and invalidates descriptors.
    if (!m._armu_wasm_linux_replay_restore) unsupported('replay checkpoints with this module');
    if (m._armu_wasm_linux_replay_restore(snapshot.handle) !== 0) throw new ArmuserError('ERR_ARMUSER_FORMAT', 'invalid replay checkpoint');
  } else afterRestore(m, snapshot.handle);
  m.compiled?.giveSlots();
  const session = new SessionImpl(m, snapshot.handle, print, why, host);
  if (snapshot.driverStop) session.ended = { ...snapshot.driverStop };
  if (log) {
    session.attachLog(log);
    if (log.coreFile) m.coreSource = log.core(coreSource(log.coreFile));
    session.log = log;
    session.boundary();
  }
  return session;
}

async function writeSnapshot(m: PlainMod, print: string, snapshot: Snapshot | SparseSnapshot | ArrivingSnapshot, base?: Uint8Array): Promise<void> {
  if (snapshot?.format !== SNAPSHOT_FORMAT || typeof snapshot.fingerprint !== 'string') throw new ArmuserError('ERR_ARMUSER_FORMAT', 'the snapshot has no build fingerprint of this format');
  if (snapshot.fingerprint !== print) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', `the snapshot is of another build of the module (snapshot ${snapshot.fingerprint}, module ${print})`);
  const sparse = (snapshot as SparseSnapshot | ArrivingSnapshot).pages !== undefined, arriving = sparse && typeof (snapshot as ArrivingSnapshot).pages?.[Symbol.asyncIterator] === 'function';
  // The shape is checked before anything of the snapshot is used, so that one that was cut or built wrongly is refused by name and not by whatever
  // exception its first use raises. The checks say nothing of its contents: those are trusted as the module is (Snapshot above).
  const malformed = (what: string): ArmuserError => new ArmuserError('ERR_ARMUSER_FORMAT', `the snapshot is malformed: ${what}`);
  const stop = snapshot.driverStop;
  if (stop !== undefined && (typeof stop?.message !== 'string' || !Number.isSafeInteger(stop.pid) || stop.pid < 0)) throw malformed('invalid driver stop');
  if (sparse ? !arriving && !Array.isArray((snapshot as SparseSnapshot).pages) : !((snapshot as Snapshot).memory instanceof Uint8Array)) throw malformed(sparse ? 'its pages are no list' : 'its memory is no Uint8Array');
  const have = m.memory.buffer.byteLength, want = sparse ? (snapshot as SparseSnapshot).size : (snapshot as Snapshot).memory.length;
  if (!Number.isSafeInteger(want) || want % 65536 !== 0) throw malformed('its size is no whole number of 65536-byte pages');
  const checkPage = (page: [number, Uint8Array]): Uint8Array => {
    if (!Array.isArray(page) || !Number.isInteger(page[0]) || page[0] < 0 || page[0] >= want / 4096) throw malformed('a page has a number outside its size');
    if (!(page[1] instanceof Uint8Array) || page[1].length !== 4096) throw malformed('a page is not 4096 bytes');
    return page[1];
  };
  // A snapshot that says how many bytes its pages hold is held to it: a stream that was cut short would restore the pages it lacks as zeros, on a heap
  // that is cut, without an error.
  const said = sparse ? (snapshot as SparseSnapshot | ArrivingSnapshot).bytes : undefined;
  if (said !== undefined && !(Number.isSafeInteger(said) && said >= 0 && said % 4096 === 0)) throw malformed('its bytes are no whole number of pages');
  const wrongCount = () => malformed(`its pages hold ${said} bytes, and ${said! / 4096} pages were expected`);
  if (sparse && !arriving) {
    for (const page of (snapshot as SparseSnapshot).pages) checkPage(page);
    if (said !== undefined && (snapshot as SparseSnapshot).pages.length * 4096 !== said) throw wrongCount();
  }
  if (!Array.isArray(snapshot.globals)) throw malformed('its globals are no list');
  for (const entry of snapshot.globals) {
    if (!Array.isArray(entry) || !Object.hasOwn(m.instance.exports, entry[0]) || !(m.instance.exports[entry[0]] instanceof WebAssembly.Global)) throw malformed('it names a global the module does not export');
  }
  if (typeof snapshot.handle !== (m.wide ? 'bigint' : 'number') || !(snapshot.handle > 0 && snapshot.handle < want)) throw malformed('its handle is no address of its memory');
  if (want < have) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', 'the snapshot is smaller than the memory of the module');
  const grow = (want - have) / 65536;
  try {
    m.memory.grow((typeof snapshot.handle === 'bigint' ? BigInt(grow) : grow) as number);
  } catch {
    throw malformed('its size is more than the module can hold');
  }
  const heap = new Uint8Array(m.memory.buffer);
  // A snapshot without its zero pages is written page by page: the pages it leaves out are zero, so what the instance held at instantiation (its data
  // segments, in the first `have` bytes; the grown part is zero) is zeroed first (linux.h, "Snapshot and restore"). No whole copy is made.
  // Pages that arrive (an async iterable, as a stream of a stored snapshot delivers them) are checked and written as they come, and none is kept.
  if (arriving) {
    heap.fill(0, 0, have);
    let count = 0;
    for await (const page of (snapshot as ArrivingSnapshot).pages) { heap.set(checkPage(page), page[0] * 4096); count++; }
    if (said !== undefined && count * 4096 !== said) throw wrongCount();
  } else if (sparse) {
    heap.fill(0, 0, have);
    writePages(heap, (snapshot as SparseSnapshot).pages, base);
  } else heap.set((snapshot as Snapshot).memory);
  try {
    for (const [name, value] of snapshot.globals) (m.instance.exports[name] as WebAssembly.Global).value = value;
  } catch {
    throw malformed('a global does not take its value');
  }
}

// The options of compiled code given to a run before it runs (compiled.ts). A module without compiled code takes none: the Emscripten module has none.
// A refusal frees the session and is the start's or the restore's.
function applyCompiled(session: SessionImpl, code: CompiledCodeOptions, prepareOnly = false): void {
  if (code.jit === undefined && code.aot === undefined && code.aotRecord === undefined && code.compile === undefined) return;
  try {
    if (!session.m.compiled) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this build of the module has no compiled code (jit.h)');
    if (prepareOnly) session.m.compiled.prepare(code);
    else session.m.compiled.apply(session.p, code);
  } catch (e) {
    if (session.state === 'running') session.free();
    throw e;
  }
}

// The place to write pages to and the limit the embedder asked for, set on the restored run in that order, so that the first eviction can write;
// a refusal frees the run and is the restore's.
function finishRestore(session: SessionImpl, residentLimitBytes: number | undefined, swapOut: SwapOut | undefined, waitForSignal: boolean | undefined, code: CompiledCodeOptions): SessionImpl {
  try {
    if (waitForSignal !== undefined) {
      const status = session.m._armu_wasm_linux_set_wait_for_signal?.(session.p, waitForSignal ? 1 : 0) ?? ARMU_ERR_UNIMPL;
      if (status < 0) throw refused('armu_wasm_linux_set_wait_for_signal', status);
    }
    const master = session.m._armu_wasm_linux_pty_master_poll?.(session.p, 0, 0) ?? -EBADF;
    if (master !== -EBADF) {
      if (master < 0) throw failure(master, 'stdioPty restore');
      checkPtyExports(session.m);
      checkStreams(session.host);
      session.ptyMaster = new Master(session, 0);
      if (!session.ended && (master & POLL_HUP)) {
        // Signal zero distinguishes a temporary slave close from a final outcome. Older snapshots
        // could also record an ended master while the module still accepted signals.
        const ended = session.m._armu_wasm_linux_pty_master_ended?.(session.p, 0, 0);
        if (ended !== undefined && ended < 0) throw failure(ended, 'stdioPty restore');
        if (ended === undefined) {
          if (!session.sendSignal(0)) session.ended = 'module';
        } else if (ended) {
          session.ended = session.m._armu_wasm_linux_send_signal?.(session.p, 0, 0, 0) === 0
            ? { message: 'the driver stopped the run', pid: 0 } : 'module';
        }
      }
      if (session.ended) session.pump();
    }
    applyCompiled(session, code);
    if (swapOut !== undefined) session.setSwapOut(swapOut);
    if (residentLimitBytes !== undefined) session.setResidentLimit(residentLimitBytes);
  } catch (e) {
    if (session.state === 'running') session.free();
    throw e;
  }
  return session;
}

function afterRestore(m: PlainMod, handle: Pointer): void {
  const result = m._armu_wasm_linux_after_restore(handle);
  if (result === 1) throw new ArmuserError('ERR_ARMUSER_FORMAT', 'the snapshot has invalid task ids, parent links or task names');
  if (result !== 0) throw new ArmuserError('ERR_ARMUSER_INTERNAL', 'armu_wasm_linux_after_restore failed');
}

// The restore of a compact snapshot: the instance begins with the kept memory alone, grown to keptBytes, and the guest pages come from pageSource.
function restoreCompact({ m, print, why, host, parsed, head, pageSource, residentLimitBytes, swapOut, waitForSignal, code }: { m: PlainMod; print: string; why: string | undefined; host: Host & DriveHooks; parsed: Head | null; head: Uint8Array; pageSource: PageSource | undefined; residentLimitBytes: number | undefined; swapOut: SwapOut | undefined; waitForSignal: boolean | undefined; code: CompiledCodeOptions }): SessionImpl {
  if (parsed!.fingerprint !== print) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', `the snapshot is of another build of the module (snapshot ${parsed!.fingerprint}, module ${print})`);
  const have = m.memory.buffer.byteLength, want = parsed!.keptBytes;
  if (want < have) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', 'the snapshot is smaller than the memory of the module');
  const grow = (want - have) / 65536;
  try {
    m.memory.grow((m.wide ? BigInt(grow) : grow) as number);
  } catch {
    throw new ArmuserError('ERR_ARMUSER_FORMAT', 'the snapshot is malformed: its size is more than the module can hold');
  }
  // What the instance held at instantiation (its data segments) is zeroed, and the kept pages that are not zero are written back.
  const heap = new Uint8Array(m.memory.buffer);
  heap.fill(0, 0, have);
  for (let i = 0; i < parsed!.kept.length; i++) heap.set(head.subarray(parsed!.keptAt + i * PAGE, parsed!.keptAt + (i + 1) * PAGE), parsed!.kept[i] * PAGE);
  m.pageSource = pageSource ?? null;
  const handle = m.wide ? BigInt(parsed!.handle) : parsed!.handle;
  afterRestore(m, handle);
  m.compiled?.giveSlots();
  return finishRestore(new SessionImpl(m, handle, print, why, host), residentLimitBytes, swapOut, waitForSignal, code);
}


/** Starts, drives to the end, and frees. A host failure with no errno is a stop, not an exception; a program that cannot be loaded rejects as `start` does. */
// Starts, drives to the end and frees. Resolves to the outcome that ends the run (RunOutcome above): an exit, a signal, a stop by name
// (a system call, a flag or an instruction that is not implemented, a deadlock, a host failure with no errno), or a yield when the budget ends it. An abort
// rejects with the reason of the signal, and a program that cannot be loaded with an ArmuserError (start).
export async function run(options: Starting<RunOptions> | Starting<CoreStartOptions & DriveOptions & Pick<RunOptions, 'ended'>>): Promise<RunOutcome> {
  if ('stdioPty' in options && options.stdioPty !== undefined) throw new TypeError('stdioPty requires start and cannot be used with run');
  const { budget, signal, hostcall, ended, ...rest } = options;
  if (logs.has(options.host) && (signal || ended)) unsupported('event-loop deadlines or ended callbacks');
  const session = (await start(rest)) as SessionImpl;
  try {
    const result = session.log?.run(session, budget) ?? await drive(session, { budget, signal, hostcall });
    // The run is over and the session is still there: the initial process stays in it with the memory it had, which is what a report of the run reads.
    if (ended) await ended(session, result);
    return result;
  } catch (e) {
    if (!isHostError(e)) throw e;
    session.hostFailed = true;
    return stopOutcome('host', e.message);
  } finally {
    if (session.p) session.free();
  }
}

// Waits as the host of the session waits (host.ts, wait): until ns nanoseconds have passed (null: no deadline) or the host has something new, until
// a connection from outside has, or until the signal aborts. Whatever ends the wait, the host is told to let go of its timer and its listeners.
// The real time the clock waits for an embedder that has not read what the guest wrote (waitForHost): a reader that is slower than this without a single read
// is taken to be gone, and the guest's deadline passes.
const READ_GRACE_MS = 1000;

async function waitForHost(session: SessionImpl, ns: number | null, signal: AbortSignal | undefined): Promise<void> {
  const done = new AbortController(), host = session.host;
  let wake!: () => void;
  const woken = new Promise<void>((resolve) => { wake = resolve; session.wakers.add(wake); });
  try {
    // A deadline is virtual time that passes when nothing outside can end the wait first. An embedder that has not read what the guest wrote can (a full
    // socket waits for it): the clock waits for a read, which ends the wait, for at most READ_GRACE_MS of real time without one, and then moves as before.
    if (ns !== null && (session.pump(), session.holdsReader())) {
      if (session.log) unsupported('the reader grace timer');
      let timer: ReturnType<typeof setTimeout> | undefined;
      try {
        const grace = new Promise<boolean>((resolve) => { timer = setTimeout(resolve, READ_GRACE_MS, false); });
        const woke = await Promise.race([grace, woken.then(() => true), ...(signal ? [new Promise<boolean>((resolve) => signal.addEventListener('abort', () => resolve(true), { once: true, signal: done.signal }))] : [])]);
        if (woke) return;
      } finally {
        clearTimeout(timer);
      }
    }
    const waits: Promise<unknown>[] = [host.wait!(ns, done.signal), woken];
    if (signal) waits.push(new Promise((resolve) => signal.addEventListener('abort', resolve, { once: true, signal: done.signal })));
    await Promise.race(waits);
  } finally {
    session.wakers.delete(wake);
    done.abort();
  }
}

// A turn of the event loop that waits for no timer. A timer is clamped: Node waits a millisecond for setTimeout(0), and a browser clamps nested timers
// to four, which is most of a step of some milliseconds (measured on Node: 1150 us a turn by a timer, 13 us by setImmediate). Chosen by what exists:
//   setImmediate     runs after the timers and the I/O of the loop turn, so the embedder's timers are served. A MessageChannel is faster still (4 us) but
//                    Node drains the messages a handler posts, up to 1000 of them, before it looks at a timer: an abort timer waited 64 s behind 1000 steps.
//   MessageChannel   a task of its own and not clamped: the turn in a browser.
//   setTimeout       workerd has neither: 0.2 ms a turn, which the elapsed-time rule of drive makes rare enough.
// scheduler.yield is not used: its continuation runs before the other tasks of its priority, so a timer or a connection of the embedder could wait behind it.
// The channel is made when the first turn is wanted and closed when drive returns: an open port keeps a Node process alive.
function turns(): { next(): Promise<void>; close(): void } {
  let channel: MessageChannel | undefined, pending: (() => void) | undefined;
  return {
    next() {
      if (typeof setImmediate === 'function') return new Promise((resolve) => setImmediate(resolve));
      if (typeof MessageChannel !== 'function') return new Promise((resolve) => setTimeout(resolve, 0));
      if (!channel) {
        channel = new MessageChannel();
        channel.port1.onmessage = () => { const resolve = pending; pending = undefined; resolve!(); };
      }
      return new Promise<void>((resolve) => { pending = resolve; channel!.port2.postMessage(null); });
    },
    close() {
      channel?.port1.close();
      channel?.port2.close();
    },
  };
}
const clock = (): number => (typeof performance === 'object' && typeof performance.now === 'function' ? performance.now() : Date.now());

/**
 * Steps a session to the end of the run, or until `budget` ends it (a yield: the session still runs) or the signal rejects it. On a wait it waits as the host does (`Session.wait`); a host
 * without one stops the run by name there. On a fetch it fetches what `Session.fetchRequests` lists, the pages through `fetchPages` of `restore` and
 * the files through `DriveHooks.supplyFile`, all requests of a round together, and steps again; a request nobody can fetch (no `fetchPages`, a host without
 * `supplyFile`) stops the run by name, and so does a run that asks again, after eight rounds in a row, for what they brought. A fetch that fails ends `drive` with its error, after the others of the round were told to let go. Between steps the event loop gets a turn (timers, connections and promises of the embedder, the signal) at least
 * every 4 ms of run time, by a task that no timer clamp slows; after a step that took longer, every time. A HostError of the host is thrown from here, and
 * the session is then "failed"; `run` turns it into a stop. A stop returned by `drive` is final.
 * Later calls to `drive` or `step` return it immediately, including after a snapshot and restore.
 */
// Steps a session to the end of the run, or until budget ends it (the outcome is then a yield, and the session still runs) or the signal rejects it. Every
// step returns within its budget, so the limit and the signal are looked at however the guest spends its time. The event loop gets a turn (embedder's
// timers, connections, promises, the signal) once YIELD_MS of run time have passed since the last turn, and after every step that took longer: a run of many
// short steps pays for a turn once in YIELD_MS, and a clock that does not move (a worker's, during a step) cannot tell, so every step gets a turn then.
// When every thread of the guest waits (a wait outcome), the host waits (Session.wait): for the deadline on its own clock, or for something new. When a
// step needs contents (a fetch outcome), they are brought (Session.supply). A host call of the guest goes to the hostcall function, with the event and the
// session: it answers in event.state, and the guest goes on when it has returned or its promise has resolved; a run without the function stops there by
// name. A host call is charged as a system call is. A second drive of a session that is being driven rejects with ERR_ARMUSER_BUSY.
export async function drive(session: Session, options: DriveOptions = {}): Promise<RunOutcome> {
  const { budget, signal, hostcall } = options;
  const run = session as SessionImpl;
  if (run.log && signal) unsupported('event-loop deadlines');
  if (run.driving) throw new ArmuserError('ERR_ARMUSER_BUSY', 'the session is being driven: a second drive would take outcomes of the first');
  const stopped = run.driverStop;
  if (stopped && run.state === 'running') return stopped;
  run.driving = true;
  const turn = turns();
  try {
    const outcome = await driveSteps(run, { budget, signal, hostcall }, turn);
    run.log?.drove(outcome);
    return outcome;
  } finally {
    run.driving = false;
    turn.close();
    run.m.fetched = null;   // what a round brought is for the step that asked: a run that ends holds none of it
  }
}

async function driveSteps(session: SessionImpl, { budget, signal, hostcall }: DriveOptions, turn: { next(): Promise<void> }): Promise<RunOutcome> {
  const stop = (message: string, pid = 0): RunOutcome => {
    if (session.ptyMaster?.live) {
      const r = session.m._armu_wasm_linux_pty_master_ended?.(session.p, session.ptyMaster.handle, 1);
      if (r !== undefined && r < 0) throw failure(r, 'ptyMaster end');
    }
    session.ended = { message, pid };
    session.pump();
    return stopOutcome('host', message, pid);
  };
  let executed = 0, asked: string | null = null, repeats = 0;
  session.turned ??= clock();
  for (;;) {
    if (signal?.aborted) throw signal.reason;
    if (budget !== undefined && executed >= budget) return { kind: 'yield' };
    const slice = budget === undefined ? SLICE : Math.min(SLICE, budget - executed);
    const outcome = session.step(slice);
    if (outcome.kind !== 'fetch') asked = null;
    if (outcome.kind === 'exit' || outcome.kind === 'signal' || outcome.kind === 'stop') return outcome;
    if (outcome.kind === 'wait') {
      // The step ended before its budget, after it may have run the guest for most of it: it is charged what the layer charged it, and at least one
      // turn of a waiting thread, so that a guest that waits in a loop meets the limit too.
      executed += Math.max(session.charged(), Math.min(slice, CALL_COST));
      if (typeof session.host?.wait !== 'function') {
        return stop(`the guest waits ${outcome.timeoutNs === null ? 'for the host' : `${outcome.timeoutNs} ns`} and the host has no wait()`);
      }
      await session.wait(signal);
      await turnIfDue(session, turn);
      continue;
    }
    // A page source or a host answered FETCH_FIRST and the layer took it (linux.h, "Fetch"): what it lists is fetched, all together, and the step is made
    // again. No time of the guest passes meanwhile. The layer returns at the point of need, after the step ran part of its slice and not telling how
    // much, so the step is charged what it was given: the budget then bounds the fetches a guest makes the embedder perform.
    if (outcome.kind === 'fetch') {
      executed += slice;
      const requests = session.fetchRequests(), key = JSON.stringify(requests);
      if (session.m.fetchedUsed) asked = null;
      repeats = key === asked ? repeats + 1 : 0;
      asked = key;
      if (repeats >= FETCH_REPEATS_MAX) return stop(`the run asks again for what ${repeats} rounds in a row brought it: ${describe(requests[0])}`);
      const why = await fetchRound(session, requests, signal);
      if (why !== null) return stop(why);
      session.turned = clock();
      continue;
    }
    if (outcome.kind === 'hostcall') {
      const event = session.hostcall();
      if (typeof hostcall !== 'function') return stop(`the guest called the host at 0x${outcome.addr.toString(16)} and the run has no hostcall function`, outcome.pid);
      // The guest ran up to the call, which may be most of the slice: the step is charged what the layer charged it, the call's cost included.
      executed += session.charged();
      await hostcall(event!, session);
      session.turned = clock();
      continue;
    }
    if (outcome.kind !== 'yield') return outcome;
    // Not the slice: a failed write to swap ends a step early (Session.setSwapOut).
    executed += Math.max(session.charged(), Math.min(slice, CALL_COST));
    await turnIfDue(session, turn);
  }
}

async function turnIfDue(session: SessionImpl, turn: { next(): Promise<void> }): Promise<void> {
  const now = clock();
  if (now > session.turned! && now - session.turned! < YIELD_MS) return;
  await turn.next();
  session.turned = clock();
}

const describe = (q: FetchRequest | undefined): string => (q === undefined ? 'nothing' : q.kind === 'pages' ? `${q.count} pages from page ${q.page} of block ${q.block}` : `${q.length} bytes at ${q.offset} of ${q.path}`);

// The pages of one range of fetched ones, as the layer asks for them: a part of what one request brought, or null.
function broughtPages(fetched: Mod['fetched'], block: number, page: number, count: number): Uint8Array | null {
  for (const f of fetched ?? []) {
    if (f.block === block && page >= f.page && page + count <= f.page + f.count) return f.bytes.subarray((page - f.page) * PAGE, (page - f.page + count) * PAGE);
  }
  return null;
}

// Takes [page, page + count) of a block out of what the last round brought. Bytes written out were resident, so the run made progress with them:
// asking for them again is no repeat of the request.
function forgetBrought(m: Mod, block: number, page: number, count: number): void {
  if (!m.fetched?.some((f) => f.block === block && page < f.page + f.count && f.page < page + count)) return;
  m.fetchedUsed = true;
  m.fetched = m.fetched.flatMap((f) => {
    if (f.block !== block || page >= f.page + f.count || f.page >= page + count) return [f];
    const part = (from: number, to: number) => (from < to ? [{ block, page: from, count: to - from, bytes: f.bytes.subarray((from - f.page) * PAGE, (to - f.page) * PAGE) }] : []);
    return [...part(f.page, page), ...part(page + count, f.page + f.count)];
  });
}

// One round: every request of the list at once, the pages by fetchPages of the session and the files by supplyFile of the host. Resolves to null when
// all arrived, to the message of a stop when the run cannot go on without asking the embedder for more than it can give, and rejects with the reason of
// the signal when it aborted and with the first failure, after the others were told to let go (their signal) and have ended: a rejection ends drive, which
// never makes up a page.
async function fetchRound(session: SessionImpl, requests: FetchRequest[], signal: AbortSignal | undefined): Promise<string | null> {
  const m = session.m, host = session.host;
  if (requests.length === 0) return 'the run asks for contents and lists none';
  const page = requests.find((q) => q.kind === 'pages'), file = requests.find((q) => q.kind === 'file');
  if (page && !m.fetchPages) return `the run needs ${describe(page)} and the session was restored without fetchPages`;
  if (file && typeof host?.supplyFile !== 'function') return `the run needs ${describe(file)} and the host has no supplyFile`;
  const round = new AbortController(), onAbort = () => round.abort(signal!.reason);
  if (signal?.aborted) throw signal.reason;
  signal?.addEventListener('abort', onAbort, { once: true });
  let failure = null as { error: unknown } | null;
  const guard = (promise: Promise<unknown>) => promise.catch((e: unknown) => {
    if (failure === null) { failure = { error: e }; round.abort(e); }
  });
  const brought: NonNullable<Mod['fetched']> = [], seen = new Set<string>(), tasks: Promise<unknown>[] = [];
  for (const q of requests) {
    const id = q.kind === 'pages' ? `p ${q.block} ${q.page} ${q.count}` : `f ${q.fd} ${q.offset} ${q.length}`;
    if (seen.has(id)) continue;   // two processes want the same range: one fetch
    seen.add(id);
    if (q.kind === 'pages') {
      tasks.push(guard(Promise.resolve().then(() => m.fetchPages!(q.block, q.page, q.count, round.signal)).then((bytes) => {
        if (!(bytes instanceof Uint8Array) || bytes.length !== q.count * PAGE) throw new TypeError(`fetchPages returned ${bytes?.length} bytes for the ${q.count} pages (${q.count * PAGE} bytes) from page ${q.page} of block ${q.block}`);
        brought.push({ block: q.block, page: q.page, count: q.count, bytes });
      })));
    } else {
      tasks.push(guard(Promise.resolve().then(() => host.supplyFile!({ fd: q.fd, path: q.path, offset: q.offset, length: q.length, step: session.stepNo }, round.signal))));
    }
  }
  try {
    await Promise.all(tasks);
  } finally {
    signal?.removeEventListener('abort', onAbort);
  }
  if (failure !== null && !signal?.aborted) throw failure.error;
  if (signal?.aborted) throw signal.reason;
  m.fetched = brought;
  m.fetchedUsed = false;
  return null;
}

