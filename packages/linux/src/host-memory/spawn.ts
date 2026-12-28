import { drive, start, type ModuleSource, type RunOutcome, type Session, type SignalName } from '../armuser.js';
import { interpreterPath } from '../elf_symbols.js';
import { ArmuserError, HostError } from '../error.js';
import { IGNORED_BY_DEFAULT, STOPPING_BY_DEFAULT, signalName, signalNumberFrom } from '../signals.js';
import { MemoryFs, pipedHost, type MemoryHostOptions } from './host.js';

/** What `spawn` takes: the module of the Linux layer, the root the program lives in, the command, and what it is given. */
export interface SpawnOptions extends Pick<MemoryHostOptions, 'fs' | 'fetchFile'> {
  /** The module, as `start` takes it (`LoadOptions`). */
  module: ModuleSource;
  /**
   * The fingerprint of the module's build, which names it in a snapshot; `spawn` takes none. Given with module bytes, it is checked against their SHA-256 (a mismatch is an
   * ArmuserError, ERR_ARMUSER_FINGERPRINT); with a `WebAssembly.Module` nothing is checked against it. Default: none, and nothing is skipped that a command needs.
   */
  fingerprint?: string;
  /** The argument strings, argv[0] included. */
  argv: string[];
  /**
   * The program: its absolute path in the root `fs`, a regular file whose contents are bytes or are fetched by `fetchFile`, or a symbolic link to one.
   * For a dynamically linked program, spawn also fetches the interpreter named by PT_INTERP before loading the program.
   * Default: argv[0], which then must be an absolute path. A path that names no such file rejects `outcome` with an ArmuserError with the code
   * "ENOENT", and a file that is no AArch64 Linux ELF file with the one `start` gives (ERR_ARMUSER_FORMAT).
   */
  path?: string;
  /** `StartOptions.cwd`, `uid`, `gid`, `groups` and `memoryBytes`. */
  cwd?: string;
  uid?: number;
  gid?: number;
  groups?: number[];
  memoryBytes?: number;
  /** The environment strings, each `NAME=value`. Default: none. */
  env?: string[];
  /**
   * What the command reads from its standard input: bytes, or a stream that the command reads as it runs (`MemoryHostOptions.stdin`). Default: empty.
   * The command takes the stream's reader when it starts and cancels the stream when it ends or is freed, whatever the reason, with the reason of a failure.
   * That is the close of the read end of a pipe: the command that writes to the stream (when it is the `stdout` of another command) gets EPIPE and SIGPIPE at its next write, and
   * is not otherwise ended. So `stdout` of one command is the `stdin` of the next, with no shell: when the first ends the second reads the end of file, and when the second
   * ends the first dies of SIGPIPE at its next write, as `yes | head` does. A stream that is locked is a TypeError.
   */
  stdin?: Uint8Array | ReadableStream<Uint8Array>;
  /**
   * What becomes of the command's standard error.
   * 'inherit': what it writes goes to the console of the host (`console.error`), as the standard error of a parent does for a child process, and never makes the command
   * wait; `stderr` of the result is an empty stream.
   * 'pipe': `stderr` of the result carries it, through a pipe like that of `stdout`: a command whose unread standard error has 65536 bytes waits until it is read, so read
   * `stderr`, or the command stalls there until `stderr` is cancelled or the command is killed. A stalled command keeps no timer.
   * 'ignore': what it writes there is dropped, and `stderr` is an empty stream.
   * Default 'inherit'.
   */
  stderr?: 'inherit' | 'pipe' | 'ignore';
  /**
   * A positive whole number of units of `DriveOptions.budget`, else a RangeError. Default: no limit.
   * The run yields when it spends its last slice (up to 262144 units each). A final event such as a system call can add
   * up to 1024 charges per slice. Separately, the core can execute up to 1024 extra instructions per entry (linux.h, armu_linux_step).
   */
  budget?: number;
  /** Aborting it sends SIGTERM to the command, as `Child.kill()` does: `outcome` resolves when the command ends. A command that is not ended by SIGTERM goes on. `signal.reason` is not used. */
  signal?: AbortSignal;
}

/** A command that was started. `await using` ends it at the end of its scope (`Symbol.asyncDispose`). */
export interface Child {
  /**
   * What the command writes to its standard output, through a pipe of 65536 bytes: while that many bytes of what it wrote are not yet read from this
   * stream, its next write waits, and then the whole of that write is taken, as a blocking write to a pipe is completed. So the stream holds at most 65536 bytes plus one write of
   * the command, whatever it writes and however slowly it is read, and it gives them in pieces of at most 65536 bytes. The command runs on as they are read.
   * Cancelling the stream closes the read end of the pipe and drops what this stream held: the command's next write to it fails with EPIPE and raises SIGPIPE in the writing
   * thread, whose default action ends the command (`outcome` resolves with `{ kind: 'signal', signal: 'SIGPIPE' }`); a command that ignores or handles SIGPIPE sees EPIPE and goes on, and one that
   * never writes again keeps running. The other stream keeps what it held when the command had ended already.
   * The stream can be the `stdin` of another command.
   */
  stdout: ReadableStream<Uint8Array>;
  /**
   * What the command writes to its standard error with `stderr: 'pipe'`, through a pipe of its own of the same size and bound as `stdout`: read it, or the command stalls when it is full.
   * Cancelling it closes its read end as cancelling `stdout` does.
   * It closes when the command has ended, and is empty with 'inherit' (the default) and 'ignore'.
   */
  stderr: ReadableStream<Uint8Array>;
  /**
   * How the run ended, as `run` resolves it: an exit with its status, a signal (SIGTERM after an abort, SIGKILL after a disposal, SIGPIPE for a command whose reader went away and
   * that did not ignore it), a stop by name, or a yield when `budget` ended it. A command that handles SIGTERM may exit instead.
   * A kill or an abort before the program is loaded resolves it with the signal, `pid` 0 and a `message`, and nothing is started.
   * It rejects with the ArmuserError of `start` for a program that cannot be loaded, or with the error from `fetchFile` for the program or its interpreter. The streams then error with the same reason, after which nothing more is read from them.
   * A cancelled stream does not end the command by itself (see `stdout`).
   * A rejection that nobody awaits is not reported as unhandled.
   */
  outcome: Promise<RunOutcome>;
  /**
   * Sends `signal` (a whole number from 0 to 64, or a name such as 'SIGTERM'; default 'SIGTERM') to the command, as `Session.sendSignal` does to its initial process. Returns true when it was
   * sent, and false once the command has ended or its guest is gone. Signal 0 only tells whether the command can still be signalled. Before the program is loaded, the command is a process
   * before exec with the default actions: a signal that ends a process ends it there, one that is ignored by default is ignored, and a stop signal throws.
   * A command that is not ended by the signal goes on. A RangeError or a TypeError for a signal that is none of these; an ArmuserError with the code ERR_ARMUSER_UNIMPL for SIGSTOP,
   * and for SIGTSTP, SIGTTIN and SIGTTOU while they have their default action.
   */
  kill(signal?: number | SignalName): boolean;
  /**
   * Sends SIGKILL to the command if it is still running, frees the guest, and resolves when that is done; what the command wrote before stays readable and the streams then close.
   * It is safe to call again, and after the command ended on its own, which it leaves as it was. A `fetchFile` the guest waits for is let go of.
   */
  [Symbol.asyncDispose](): Promise<void>;
}

const STREAM_BYTES = 64 * 1024;
const SLICE_BUDGET = 1 << 18;
const MAX_LINE = 1024;

function inherited(): { write: (chunk: Uint8Array) => void; end: () => void } {
  const decoder = new TextDecoder();
  let pending = '';
  const emit = (): void => {
    for (let at = pending.indexOf('\n'); at >= 0; at = pending.indexOf('\n')) {
      const line = pending.slice(0, at);
      pending = pending.slice(at + 1);
      for (let rest = line; ; rest = rest.slice(cut(rest))) {
        if (rest.length <= MAX_LINE) { console.error(rest); break; }
        console.error(rest.slice(0, cut(rest)));
      }
    }
    while (pending.length > MAX_LINE) { const n = cut(pending); console.error(pending.slice(0, n)); pending = pending.slice(n); }
  };
  const cut = (text: string): number => (text.length <= MAX_LINE ? text.length : (text.charCodeAt(MAX_LINE - 1) & 0xfc00) === 0xd800 ? MAX_LINE - 1 : MAX_LINE);
  return {
    write(chunk) { pending += decoder.decode(chunk, { stream: true }); emit(); },
    end() { pending += decoder.decode(); emit(); if (pending.length > 0) console.error(pending); pending = ''; },
  };
}

const joined = (chunks: Uint8Array[], size: number): Uint8Array => {
  const bytes = new Uint8Array(size);
  let at = 0;
  for (const chunk of chunks) { bytes.set(chunk, at); at += chunk.length; }
  return bytes;
};

function raced<T>(work: Promise<T>, signal: AbortSignal): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    const giveUp = (): void => reject(signal.reason);
    if (signal.aborted) { work.catch(() => {}); giveUp(); return; }
    signal.addEventListener('abort', giveUp, { once: true });
    work.then(
      (value) => { signal.removeEventListener('abort', giveUp); resolve(value); },
      (error: unknown) => { signal.removeEventListener('abort', giveUp); reject(error); },
    );
  });
}

async function* iterated(source: AsyncIterable<Uint8Array>, gone: AbortSignal): AsyncGenerator<Uint8Array> {
  const iterator = source[Symbol.asyncIterator]();
  try {
    for (;;) {
      const next = await raced(iterator.next(), gone);
      if (next.done) return;
      yield next.value;
    }
  } finally {
    void Promise.resolve(iterator.return?.()).catch(() => {});
  }
}

// The caller's fetchFile may ignore its signal; disposal must not wait for it.
function letGo(fetchFile: SpawnOptions['fetchFile'], gone: AbortSignal): SpawnOptions['fetchFile'] {
  if (fetchFile === undefined) return undefined;
  return async (path, signal) => {
    const got = await raced(Promise.resolve(fetchFile(path, AbortSignal.any([signal, gone]))), gone);
    return got instanceof Uint8Array ? got : iterated(got, gone);
  };
}

async function programBytes(fs: MemoryFs, fetchFile: SpawnOptions['fetchFile'], path: string, signal: AbortSignal): Promise<Uint8Array> {
  let node;
  try { node = fs.walk(path.split('/'), true).node; } catch { node = undefined; }
  if (node?.kind !== 'file') throw new ArmuserError('ENOENT', `${path} is not a file of the root`);
  if (!node.later) return node.data.subarray(0, node.size);
  if (!fetchFile) throw new ArmuserError('ENOENT', `${path} has no contents in the root yet, and no fetchFile brings them`);
  const got = await fetchFile(node.source as string, signal);
  let bytes: Uint8Array;
  if (got instanceof Uint8Array) {
    bytes = got;
  } else {
    const chunks: Uint8Array[] = [];
    let size = 0;
    for await (const chunk of got) { chunks.push(chunk); size += chunk.length; }
    bytes = joined(chunks, size);
  }
  fs.fill(path, bytes);
  return bytes;
}

/**
 * Starts a command in a new guest and returns at once: its standard output and standard error as `ReadableStream`s of bytes, and how it ended as a
 * promise. It is what `child_process.spawn` is to a program of this machine, for a program of an arm64 Linux root that lives in a memory file system, and it
 * runs in a worker or a browser as in Node.
 *
 * The guest runs in short slices of its budget (`start` and `drive`), so that a signal sent with `kill`, by aborting `signal` or by disposing the child acts within a few milliseconds even when it computes on, and the
 * event loop runs meanwhile, a turn every 4 ms of run time. A command that waits for nothing but a signal waits for one: it is not named a deadlock. Each standard stream is a pipe of 65536 bytes (the standard output of the memory host as a `WritableStream`): when that
 * much is unread the command's next write waits, and then the whole write is taken, so the memory the output takes is bounded by 65536 bytes plus one write for each stream, whatever the
 * command does. A command that waits (for a standard input with nothing in it, or for room in a full pipe) is not run until the stream moves: nothing polls. A command that nobody reads from
 * runs until a stream is full, which for a small output is to its end. Aborting `signal` sends SIGTERM and disposing the child sends SIGKILL; cancelling a stream closes the read end of its pipe (see `Child.stdout`). Whenever the command ends, its guest is freed.
 *
 * The standard output of one command can be the `stdin` of another (`SpawnOptions.stdin`), with a `TransformStream` between them if wanted. Whatever else `start` and `drive` offer (a snapshot,
 * a connection, the other options of the host) is not here: use them with `memoryHost`.
 */
export function spawn(options: SpawnOptions): Child {
  const { module, fingerprint, fetchFile, argv, env, cwd, uid, gid, groups, memoryBytes, budget, signal } = options;
  const fs = options.fs ?? new MemoryFs(), standardError = options.stderr ?? 'inherit', path = options.path ?? argv?.[0];
  if (!Array.isArray(argv) || argv.length === 0) throw new TypeError('argv is an array of strings with the name of the command first');
  if (typeof path !== 'string' || !path.startsWith('/')) throw new TypeError('the program is named by an absolute path in the root: argv[0], or `path` when argv[0] is another name');
  if (budget !== undefined && !(Number.isSafeInteger(budget) && budget > 0)) throw new RangeError('budget is a positive whole number of units');
  if (standardError !== 'inherit' && standardError !== 'pipe' && standardError !== 'ignore') throw new TypeError("stderr is 'inherit', 'pipe' or 'ignore'");
  const upstream = options.stdin === undefined || options.stdin instanceof Uint8Array ? undefined : options.stdin.getReader();
  const stdin = upstream === undefined ? options.stdin : new ReadableStream<Uint8Array>({
    async pull(controller) {
      const { done, value } = await upstream.read();
      if (done) controller.close(); else controller.enqueue(value);
    },
  }, { highWaterMark: 0 });
  const inheriting = standardError === 'inherit' ? inherited() : undefined;
  let state: 'starting' | 'running' | 'gone' | 'ended' = 'starting', failure: { reason: unknown } | undefined;
  let live: Session | undefined, remembered: number | undefined;
  const gone = new AbortController();
  const waiting = new Set<() => void>();
  const wake = (): void => { for (const waiter of [...waiting]) waiter(); waiting.clear(); };
  const kill = (signal: number | SignalName = 'SIGTERM'): boolean => {
    const signo = signalNumberFrom(signal);
    if (state === 'gone' || state === 'ended') return false;
    if (live !== undefined) {
      return live.sendSignal(signo);
    }
    if (signo === 0 || IGNORED_BY_DEFAULT.has(signo)) return true;
    if (STOPPING_BY_DEFAULT.has(signo)) throw new ArmuserError('ERR_ARMUSER_UNIMPL', `${signalName(signo)} would stop the process, which the layer does not do`);
    remembered ??= signo;
    gone.abort();   // lets go of a fetch the start waits for
    return true;
  };

  const lane = () => {
    const pieces: { bytes: Uint8Array; done: () => void }[] = [];
    let accepted = 0, delivered = 0, cancelled = false;
    let closeReadEnd: (reason: unknown) => void = () => {};
    const sink = new WritableStream<Uint8Array>({
      start(controller) { closeReadEnd = (reason) => controller.error(reason); },
      write: (bytes) => new Promise<void>((done) => {
        if (cancelled) { done(); return; }
        pieces.push({ bytes, done });
        wake();
      }),
    }, { highWaterMark: STREAM_BYTES, size: (bytes) => { accepted += bytes.length; return bytes.length; } });
    const drop = (): void => { for (const piece of pieces.splice(0)) piece.done(); delivered = accepted; };
    const readable = new ReadableStream<Uint8Array>({
      async pull(controller) {
        for (;;) {
          const piece = pieces[0];
          if (piece) {
            const part = piece.bytes.subarray(0, STREAM_BYTES);
            delivered += part.length;
            if (piece.bytes.length > STREAM_BYTES) piece.bytes = piece.bytes.subarray(STREAM_BYTES);
            else { pieces.shift(); piece.done(); }
            controller.enqueue(part);
            return;
          }
          if (cancelled) return;
          if (state === 'ended') {
            if (failure) controller.error(failure.reason);
            else if (delivered === accepted) controller.close();
            else { await new Promise<void>((resolve) => waiting.add(resolve)); continue; }
            return;
          }
          await new Promise<void>((resolve) => waiting.add(resolve));
        }
      },
      cancel(reason) {
        cancelled = true;
        drop();
        closeReadEnd(reason);
        wake();
      },
    }, { highWaterMark: 0 });
    return { sink, readable, drop };
  };
  const out = lane(), err = lane();

  const unloaded = (signo: number): RunOutcome => {
    state = 'gone';
    return { kind: 'signal', signal: signalName(signo), signo, coreDumped: false, pid: 0, message: `the command received ${signalName(signo)} before its program was loaded` };
  };

  async function run(): Promise<RunOutcome> {
    const fetchProgram = letGo(fetchFile, gone.signal);
    const host = pipedHost({ fs, fetchFile: fetchProgram, stdin, stdout: out.sink, stderr: standardError === 'pipe' ? err.sink : inheriting?.write ?? (() => {}) });
    let session: Session;
    try {
      if (remembered !== undefined) return unloaded(remembered);
      const elf = await programBytes(fs, fetchProgram, path, gone.signal);
      if (remembered !== undefined) return unloaded(remembered);
      // A script is started by its path, which runs the interpreter it names; the files that start needs are brought as a step's are.
      const script = elf[0] === 0x23 && elf[1] === 0x21;
      const interpreter = fetchProgram && !script && interpreterPath(elf);
      if (interpreter) {
        await programBytes(fs, fetchProgram, interpreter, gone.signal);
        if (remembered !== undefined) return unloaded(remembered);
      }
      session = await start({ module, fingerprint, ...(script ? { path } : { elf }), argv, env, cwd, uid, gid, groups, memoryBytes, host, waitForSignal: true });
    } catch (e) {
      if (remembered !== undefined) return unloaded(remembered);
      state = 'gone';
      throw e;
    }
    live = session;
    state = 'running';
    try {
      if (remembered !== undefined) session.sendSignal(remembered);
      let left = budget;
      for (;;) {
        const slice = left === undefined ? SLICE_BUDGET : Math.min(SLICE_BUDGET, left);
        const outcome = await drive(session, { budget: slice });
        if (outcome.kind !== 'yield') return outcome;
        if (left !== undefined && (left -= slice) <= 0) return outcome;
      }
    } catch (e) {
      if (e instanceof HostError || (e as { name?: unknown } | null)?.name === 'HostError') return { kind: 'stop', reason: 'host', message: (e as Error).message, pid: 0 };
      throw e;
    } finally {
      live = undefined;
      state = 'gone';
      session.free();
    }
  }

  const onAbort = (): void => { kill('SIGTERM'); };
  if (signal?.aborted) kill('SIGTERM');
  signal?.addEventListener('abort', onAbort, { once: true });
  const finish = (): void => {
    signal?.removeEventListener('abort', onAbort);
    inheriting?.end();
    state = 'ended';
  };
  const outcome = run().then(
    (result) => { finish(); upstream?.cancel().catch(() => {}); wake(); return result; },
    (reason: unknown) => { finish(); failure = { reason }; upstream?.cancel(reason).catch(() => {}); out.drop(); err.drop(); wake(); throw reason; },
  );
  outcome.catch(() => {});
  const dispose = async (): Promise<void> => {
    kill('SIGKILL');
    gone.abort();
    await outcome.then(() => {}, () => {});
  };
  return { stdout: out.readable, stderr: err.readable, outcome, kill, [Symbol.asyncDispose]: dispose };
}
