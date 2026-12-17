// The workers of a session of the plain module over a shared memory (armuser_linux_threads.wasm): what Session.attachWorkers posts to each, how the session
// knows when they have attached and left, and the blocks of memory they run on. Not an entry of the package; worker.ts is the other end.
//
// Each worker gets one block of the stepping instance's calloc (crates/wasm/src/lib.rs, the worker recipe): its TLS block, then a canary of 16 bytes,
// then its stack, which the worker's __stack_pointer starts at the top of and which grows down towards the canary. Its state and what
// armu_wasm_linux_worker_run returned are two words of a SharedArrayBuffer of its own, not of the run: a worker whose message comes late touches
// only those, so the session may give a block back as soon as the worker cannot enter. The session writes POSTED before it posts. The worker moves
// it to ENTERED just before it touches the block, and to LEFT once armu_wasm_linux_worker_run has returned, or to FAILED; the session moves a POSTED
// one to CANCELLED, after which the worker does not enter. Only a state moved by compareExchange changes hands. A worker that cannot take the
// message (another release, a module it cannot instantiate) answers on its reply port and leaves the state at POSTED.

import { ArmuserError, type ArmuserErrorCode } from './error.js';
import type { WorkerLike, AttachWorkersOptions } from './armuser.js';
import { sharedRun, type SharedRun } from './shared.js';

/** The type of the attach message, which a worker tells from the messages of its embedder. */
export const ATTACH = 'armuser-linux-attach';
/** The version of the attach message, which a worker of another release of the package does not take. */
export const PROTOCOL = 1;
/** The states of a worker, in the first word of its state, that the worker reads or writes. */
export const POSTED = 1, ENTERED = 2, LEFT = 3, FAILED = 5;
// The state only the session writes, which the worker sees as not POSTED.
const CANCELLED = 4;
/** The word that fills the canary under each worker's stack, four times. */
export const CANARY = 0x57434b21;

/** What a session posts to a worker, with `reply` transferred: the worker answers on it only when it fails. */
export interface AttachMessage {
  type: typeof ATTACH;
  protocol: number;
  module: WebAssembly.Module;
  memory: WebAssembly.Memory;
  handle: number;
  block: number;
  /** Over a SharedArrayBuffer of its own: the state, then what armu_wasm_linux_worker_run returned. */
  state: Int32Array;
  stackTop: number;
  reply: MessagePort;
}
/** What a worker answers on the reply port. */
export interface AttachReply {
  kind: 'failed';
  message: string;
}

// The stack of each worker. Four workers used at most 1568 bytes of it, running the guest threads of every program of tests/e2e/linux, the threads
// guest in each of its parts (faults, exclusive loads and stores) and the jit_frames guest (vector loads and stores) in the interpreter (0xA5
// written over the stack before the attach, the bytes changed counted at the detach): the module keeps on this stack only the locals whose address
// is taken, and the WebAssembly engine's own stack, which traps when it runs out, holds the rest. 64 KiB leaves 40 times that.
const STACK_BYTES = 64 << 10;
// The canary between the TLS block and the stack, checked at the end of each step and whenever a worker is seen to have left. It catches a stack
// that overflowed and wrote over it, only once the overflow has happened, and not a frame that reached past it and wrote only below it: there is no
// guard page in a WebAssembly memory.
const CANARY_BYTES = 16;
// armu_linux_worker_run answers ARMU_ERR_BUSY when this many workers are attached (linux.h).
const MOST_WORKERS = 64;
const DEFAULT_TIMEOUT_MS = 10000;
// What armu_linux_worker_run returns other than ARMU_OK (include/armuser/linux.h), as the codes of the package. ARMU_ERR_ARG, for NULL, is not
// expected, and is ERR_ARMUSER_INTERNAL with any other code.
const RUN_CODES: Record<number, ArmuserErrorCode> = { [-4100]: 'ERR_ARMUSER_BUSY', [-4101]: 'ERR_ARMUSER_UNIMPL', [-4105]: 'ERR_ARMUSER_STATE' };

interface Entry {
  worker: WorkerLike;
  block: number;
  canary: number;
  state: Int32Array;
  port: MessagePort;
  failure: string | null;
}
interface Workers {
  entries: Entry[];
  busy: boolean;
}
const boards = new WeakMap<object, Workers>();
const sleeper = typeof SharedArrayBuffer === 'function' ? new Int32Array(new SharedArrayBuffer(4)) : null;

const attachedNow = (run: SharedRun): number => run.exports.armu_wasm_linux_workers_attached(run.handle);
const stateOf = (e: Entry): number => Atomics.load(e.state, 0);
const done = (e: Entry): boolean => { const s = stateOf(e); return s === LEFT || s === FAILED || s === CANCELLED; };
const enteredOf = (board: Workers): number => board.entries.filter((e) => stateOf(e) === ENTERED).length;
const timeoutOf = (options: AttachWorkersOptions | undefined): number => {
  const ms = options?.timeoutMs ?? DEFAULT_TIMEOUT_MS;
  if (typeof ms !== 'number' || !(ms > 0) || !Number.isFinite(ms)) throw new RangeError('timeoutMs is a positive number of milliseconds');
  return ms;
};

// Whether this thread may block on a shared memory, which a step with workers does: Atomics.wait throws a TypeError where it may not (a browser's main
// thread), before it compares anything.
function canBlock(): boolean {
  try {
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 1, 0);
    return true;
  } catch (e) {
    if (e instanceof TypeError) return false;
    throw e;
  }
}

// The TLS block of a worker, rounded up to 16 bytes, so that the canary and the top of the stack are aligned as calloc aligns the block.
function tlsBytes(run: SharedRun): number {
  const align = run.exports.__tls_align.value as number;
  if (align > 16) throw new ArmuserError('ERR_ARMUSER_INTERNAL', `the module aligns its TLS block to ${align} bytes, more than calloc does`);
  return ((run.exports.__tls_size.value as number) + 15) & ~15;
}

function canaryHolds(run: SharedRun, e: Entry): boolean {
  const w = new Int32Array(run.memory.buffer, e.canary, CANARY_BYTES / 4);
  return w.every((v) => v === CANARY);
}

// Lets go of entries whose workers will not touch their blocks again (LEFT, FAILED or CANCELLED): closes their ports and gives their blocks back.
// A worker that left with its canary changed overflowed its stack into memory of the run: the session fails, and nothing is given back.
// The block of a FAILED worker stays: the worker may have trapped inside the allocator, holding its lock (crates/wasm/src/lock.rs), which never
// waits and is not reentrant, so free would spin on this thread for ever.
function release(run: SharedRun, board: Workers, gone: readonly Entry[]): void {
  const damaged = gone.some((e) => stateOf(e) !== CANCELLED && !canaryHolds(run, e));
  board.entries = board.entries.filter((e) => !gone.includes(e));
  for (const e of gone) e.port.close();
  if (damaged) {
    run.fail();
    throw overflowed();
  }
  if (run.state() === 'failed') return;
  for (const e of gone) if (stateOf(e) !== FAILED) run.exports.free(e.block);
}

/**
 * At the end of a step: fails the session and throws an ArmuserError (ERR_ARMUSER_INTERNAL) when the canary under the stack of a worker on the board
 * changed. The workers stay attached to the failed run, and the embedder terminates them.
 */
export function checkStacks(session: object): void {
  const board = boards.get(session);
  if (!board || board.entries.length === 0) return;
  const run = sharedRun(session)!;
  if (board.entries.some((e) => stateOf(e) !== CANCELLED && !canaryHolds(run, e))) {
    run.fail();
    throw overflowed();
  }
}

// Lets go of the entries whose workers are done with their blocks: what a take-back or a free that ran out of time left on the board. The board then
// holds only workers that are attached, or entered and on their way in or out.
function tidy(run: SharedRun, board: Workers): void {
  const gone = board.entries.filter(done);
  if (gone.length !== 0) release(run, board, gone);
}

const overflowed = (): ArmuserError => new ArmuserError('ERR_ARMUSER_INTERNAL', 'the stack of a worker overflowed into the memory below it, which may have damaged the run: the session failed');

/**
 * How many workers are attached to the session or on their way: a snapshot of its memory would hold their stacks and the board's marks of them. Outside an
 * attach or detach, the entries whose workers are done are let go first, which throws as a detach does for a worker that overflowed its stack.
 */
export function workersPending(session: object): number {
  const run = sharedRun(session), board = boards.get(session);
  if (!run) return 0;
  if (!board) return attachedNow(run);
  if (board.busy) return Math.max(attachedNow(run), board.entries.length);
  tidy(run, board);
  return Math.max(attachedNow(run), enteredOf(board));
}

// One look of a detach: the workers not yet entered are cancelled, the attached ones asked to leave (again, for one that attached after the last ask),
// and true once none is attached and every one that entered has left, when the blocks go back.
function settle(run: SharedRun, board: Workers): boolean {
  let entered = false;
  for (const e of board.entries) if (Atomics.compareExchange(e.state, 0, POSTED, CANCELLED) === ENTERED) entered = true;
  const count = attachedNow(run);
  if (count !== 0) run.exports.armu_wasm_linux_workers_stop(run.handle);
  if (entered || count !== 0) return false;
  release(run, board, board.entries);
  return true;
}

// Detaches every worker of the board by `deadline` (of performance.now()): false when the time ran out. Each look first reads the state of the session:
// free() may have run in a wait, and then it took the workers back and freed the run, which nothing here calls again; a session that failed meanwhile
// cannot be asked.
async function leave(run: SharedRun, board: Workers, deadline: number): Promise<boolean> {
  for (;;) {
    if (run.state() === 'freed') return true;
    if (run.state() !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session became ${run.state()} while its workers left`);
    if (settle(run, board)) return true;
    if (performance.now() > deadline) return false;
    await new Promise((resolve) => setTimeout(resolve, 1));
  }
}

const timeout = (what: string, ms: number): ArmuserError => new ArmuserError('ERR_ARMUSER_TIMEOUT', `${what} within ${ms} ms: a worker that does not run @armuser/linux/worker, or whose thread is gone (linux.h, armu_linux_worker_run)`);

// Gives a block to the worker and posts it the attach message. The entry is on the board before the message goes, so that a free() the worker's
// postMessage calls takes it back too. When postMessage throws, the message was not delivered: the entry leaves the board and its block goes back,
// unless that free() took them already. Nothing is posted once the session is not running.
function post(run: SharedRun, board: Workers, worker: WorkerLike, tls: number): Entry {
  if (run.state() !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session became ${run.state()} while its workers attached`);
  const block = run.exports.calloc(1, tls + CANARY_BYTES + STACK_BYTES);
  if (block === 0) throw new ArmuserError('ERR_ARMUSER_NOMEM', 'the module has no memory for the stack of a worker');
  const canary = block + tls;
  new Int32Array(run.memory.buffer, canary, CANARY_BYTES / 4).fill(CANARY);
  const { port1, port2 } = new MessageChannel();
  const entry: Entry = { worker, block, canary, state: new Int32Array(new SharedArrayBuffer(8)), port: port1, failure: null };
  // The reply port must not keep a Node process alive: the workers do, for as long as the embedder keeps them.
  (port1 as MessagePort & { unref?(): void }).unref?.();
  port1.addEventListener('message', (event: MessageEvent<AttachReply>) => {
    if (event.data?.kind === 'failed') entry.failure = String(event.data.message);
  });
  port1.start();
  Atomics.store(entry.state, 0, POSTED);
  board.entries = [...board.entries, entry];
  const message: AttachMessage = { type: ATTACH, protocol: PROTOCOL, module: run.module, memory: run.memory, handle: run.handle, block, state: entry.state, stackTop: canary + CANARY_BYTES + STACK_BYTES, reply: port2 };
  try {
    worker.postMessage(message, [port2] as never[]);
  } catch (e) {
    // Cancelled here, or by a free() that then ran out of time and left the session running.
    Atomics.compareExchange(entry.state, 0, POSTED, CANCELLED);
    if (stateOf(entry) === CANCELLED && board.entries.includes(entry) && run.state() === 'running') release(run, board, [entry]);
    if ((e as Error)?.name === 'DataCloneError') throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'the shared memory cannot be posted to this worker: it is not in the agent cluster of this thread', { cause: e });
    throw e;
  }
  return entry;
}

// Takes back the workers of an attach that failed, and only those. The ones that have not entered are cancelled, and the ones that left or failed
// let go. A run cannot let one attached worker go alone (armu_linux_workers_stop asks every one): when one of `mine` entered, every worker leaves
// and the others are posted again. All of it shares one deadline, `ms` from its start: the attach that failed may have used all of its own. When
// the time runs out, the workers posted again that have not entered are cancelled and those that entered stay; the board then lets go of every
// entry whose worker is done. One still leaving, or still entering, is let go by the next attach, detach or snapshot once it is done. Nothing is
// posted once the session is not running (a free() in a wait).
async function takeBack(run: SharedRun, board: Workers, mine: readonly Entry[], ms: number): Promise<void> {
  for (const e of mine) Atomics.compareExchange(e.state, 0, POSTED, CANCELLED);
  if (mine.some((e) => stateOf(e) === ENTERED)) {
    const deadline = performance.now() + ms;
    const others = board.entries.filter((e) => !mine.includes(e)).map((e) => e.worker);
    if ((await leave(run, board, deadline)) && others.length !== 0 && run.state() === 'running') {
      const tls = tlsBytes(run);
      try {
        await counted(run, board, others.map((w) => post(run, board, w, tls)), deadline, ms);
      } catch {
        // What failed is settled below: the attach rejects with its own error.
      }
    }
  }
  if (run.state() !== 'running') return;
  for (const e of board.entries) Atomics.compareExchange(e.state, 0, POSTED, CANCELLED);
  tidy(run, board);
}

/** Session.attachWorkers. */
export async function attachWorkers(session: object, workers: readonly WorkerLike[], options?: AttachWorkersOptions): Promise<void> {
  if (!Array.isArray(workers) || workers.some((w) => typeof (w as Partial<WorkerLike> | null)?.postMessage !== 'function')) throw new TypeError('workers is an array of objects that post messages: Worker or MessagePort');
  const ms = timeoutOf(options);
  const run = sharedRun(session);
  if (!run) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'only a session of the plain module over a shared memory (armuser_linux_threads.wasm) takes workers');
  if (run.state() !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session is ${run.state()}: it takes no workers`);
  if ((globalThis as { crossOriginIsolated?: boolean }).crossOriginIsolated === false || typeof SharedArrayBuffer !== 'function') throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'the page is not cross-origin isolated, so its shared memory cannot be posted to a worker: serve it with Cross-Origin-Opener-Policy: same-origin and Cross-Origin-Embedder-Policy: require-corp');
  if (!canBlock()) throw new ArmuserError('ERR_ARMUSER_UNIMPL', 'this thread cannot block, which a step with workers does: run the session in a worker, not on the main thread of a page');
  let board = boards.get(session);
  if (!board) boards.set(session, board = { entries: [], busy: false });
  if (board.busy) throw new ArmuserError('ERR_ARMUSER_BUSY', 'workers of the session are being attached or detached');
  if (workers.length === 0) return;
  tidy(run, board);
  if (board.entries.length + workers.length > MOST_WORKERS) throw new ArmuserError('ERR_ARMUSER_BUSY', `a run takes at most ${MOST_WORKERS} workers`);
  const tls = tlsBytes(run);
  board.busy = true;
  const mine: Entry[] = [];
  try {
    const deadline = performance.now() + ms;
    for (const worker of workers) mine.push(post(run, board, worker, tls));
    await counted(run, board, mine, deadline, ms);
  } catch (e) {
    // A session that was freed or failed meanwhile has taken its workers back, or cannot.
    if (run.state() === 'running') await takeBack(run, board, mine, ms);
    throw e;
  } finally {
    board.busy = false;
  }
}

// Waits until every worker of `mine` has entered and the run counts every entered worker of the session. An entry whose worker is done (left, failed
// or cancelled, of an earlier call) is not one the run counts.
async function counted(run: SharedRun, board: Workers, mine: readonly Entry[], deadline: number, ms: number): Promise<void> {
  for (;;) {
    if (run.state() !== 'running') throw new ArmuserError('ERR_ARMUSER_STATE', `the session became ${run.state()} while its workers attached`);
    let all = true;
    for (const e of mine) {
      const s = stateOf(e);
      if (e.failure !== null || s === FAILED) throw new ArmuserError('ERR_ARMUSER_INTERNAL', `a worker failed to attach: ${e.failure ?? 'its instance of the module trapped'}`);
      if (s === LEFT) {
        const r = Atomics.load(e.state, 1);
        throw new ArmuserError(RUN_CODES[r] ?? 'ERR_ARMUSER_INTERNAL', `a worker was not attached: armu_linux_worker_run returned ${r}`);
      }
      if (s !== ENTERED) all = false;
    }
    if (all && attachedNow(run) === enteredOf(board)) return;
    if (performance.now() > deadline) throw timeout('the workers did not attach', ms);
    await new Promise((resolve) => setTimeout(resolve, 1));
  }
}

/** Session.detachWorkers. */
export async function detachWorkers(session: object, options?: AttachWorkersOptions): Promise<void> {
  const ms = timeoutOf(options);
  const run = sharedRun(session), board = boards.get(session);
  if (!run || !board || board.entries.length === 0) return;
  if (board.busy) throw new ArmuserError('ERR_ARMUSER_BUSY', 'workers of the session are being attached or detached');
  if (run.state() === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', 'the session failed in the middle of a step, so its workers cannot be asked to leave: terminate them');
  board.busy = true;
  try {
    if (!(await leave(run, board, performance.now() + ms))) throw timeout('the workers did not leave', ms);
  } finally {
    board.busy = false;
  }
}

/**
 * What Session.free does first: takes the workers back, blocking this thread (which a session with workers can) until none is attached. Throws an
 * ArmuserError (ERR_ARMUSER_TIMEOUT) when one does not leave: the workers have then been asked to leave and those not yet entered cancelled, the
 * session is still running, and free may be called again. A session that failed only forgets its workers.
 */
export function releaseWorkers(session: object): void {
  const run = sharedRun(session), board = boards.get(session);
  if (!run || !board || board.entries.length === 0) return;
  if (run.state() === 'failed') {
    for (const e of board.entries) e.port.close();
    board.entries = [];
    return;
  }
  const deadline = performance.now() + DEFAULT_TIMEOUT_MS;
  while (!settle(run, board)) {
    if (performance.now() > deadline) throw timeout('the workers did not leave', DEFAULT_TIMEOUT_MS);
    Atomics.wait(sleeper!, 0, 0, 1);
  }
}
