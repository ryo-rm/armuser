// Workers of a session of the plain module over a shared memory (armuser_linux_threads.wasm): Session.attachWorkers hands them the run, each runs guest threads
// on a thread of its own (@armuser/linux/worker), and detachWorkers, or free, takes them back. The workers here are Node's worker_threads.
import { MessageChannel, Worker } from 'node:worker_threads';
import { describe, expect, vi } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { ArmuserError, drive, restore, start, type Session } from '@armuser/linux';
import { hostFactory } from '../../../tests/support/hosts.ts';
import { sharedRun, type SharedExports } from '../dist/shared.js';
import { ATTACH, CANARY, ENTERED, FAILED, LEFT, POSTED, PROTOCOL } from '../dist/workers.js';
import { finish, sinks, text, tinyRun } from './snapshot_run.ts';
import { FIRST_LOAD_BY_TWO } from './step_guests.ts';

// A worker whose whole script is the entry of the package, and one that takes messages and answers none.
const WORKER = `import(${JSON.stringify(import.meta.resolve('@armuser/linux/worker'))});`;
const SILENT = `require('node:worker_threads').parentPort.on('message', () => {});`;
// A worker of another release of the package, which refuses the message without touching the run, and tells the block it was given to its parent.
const REFUSING = `const { parentPort } = require('node:worker_threads');
parentPort.on('message', (m) => { if (m && m.reply) { parentPort.postMessage(m.block); m.reply.postMessage({ kind: 'failed', message: 'another release' }); } });`;
// A worker that tells its parent the block it was given and answers no attach message.
const RECORDING = `const { parentPort } = require('node:worker_threads');
parentPort.on('message', (m) => { if (m && m.reply) parentPort.postMessage(m.block); });`;
// A worker whose script is the entry of the package, and that answers the attach messages of a port it is given only when its parent says so, as a
// worker that was busy takes its messages late.
const LATE = `const { parentPort, workerData } = require('node:worker_threads');
import(${JSON.stringify(import.meta.resolve('@armuser/linux/worker'))}).then(({ answerAttach }) => {
  parentPort.once('message', () => { answerAttach(workerData.port); workerData.port.once('message', () => parentPort.postMessage('handled')); });
  parentPort.postMessage('ready');
});`;
// A worker whose script is the entry of the package, and whose event loop a message `{ hold }` keeps busy until the flag `hold` is no longer 0.
const BLOCKING = `const { parentPort } = require('node:worker_threads');
parentPort.on('message', (m) => { if (m && m.hold instanceof Int32Array) Atomics.wait(m.hold, 0, 0); });
import(${JSON.stringify(import.meta.resolve('@armuser/linux/worker'))});`;
const test = base
  .extend('workers', ({}, { onCleanup }) => {
    const made: Worker[] = [];
    onCleanup(async () => { await Promise.all(made.map(w => w.terminate())); });
    return (n: number, script = WORKER): Worker[] => Array.from({ length: n }, () => {
      const worker = new Worker(script, { eval: true });
      made.push(worker);
      return worker;
    });
  })
  .extend('warmed', ({ workers, sharedLinux: shared }) => async (): Promise<Counted> => {
    const w = counting(workers(1)[0]);
    using warm = await start(tinyRun(shared));
    await warm.attachWorkers([w]);
    return w;
  })
  .extend('compute', ({ sharedLinux: shared, threads, workers }) => async function (n: number): Promise<{ out: string; seconds: number }> {
    const { out, io } = sinks();
    using session = await start({ module: shared.module, fingerprint: shared.fingerprint, elf: threads, argv: ['threads', 'compute'], host: hostFactory('memory')(io), processors: 4 });
    await session.attachWorkers(workers(n));
    expect(attached(session)).toBe(n);
    const begun = performance.now();
    expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
    const seconds = (performance.now() - begun) / 1000;
    await session.detachWorkers();
    expect(attached(session)).toBe(0);
    return { out: text(out).replace(/ cpu \d+/, ''), seconds };
  });

const attached = (session: Session): number => {
  const run = sharedRun(session)!;
  return run.exports.armu_wasm_linux_workers_attached(run.handle);
};
const code = (e: unknown): unknown => (e as ArmuserError).code;
const waitEntered = (state: Int32Array): void => {
  const sleeper = new Int32Array(new SharedArrayBuffer(4));
  while (Atomics.load(state, 0) === POSTED) Atomics.wait(sleeper, 0, 0, 1);
  expect(Atomics.load(state, 0)).toBe(ENTERED);
};

const next = (w: Worker): Promise<unknown> => new Promise((resolve) => w.once('message', resolve));
// What the code that attaches workers calls of the module from now on: the blocks it allocates and frees, and, once `closed` is set, the name of every
// call. The session's record of the exports (shared.ts, SharedRun) is replaced by a copy whose functions note each call; that code reads it at each call.
interface Calls { callocs: number[]; frees: number[]; after: string[]; closed: boolean }
function watch(session: Session): Calls {
  const run = sharedRun(session)! as { exports: SharedExports };
  const calls: Calls = { callocs: [], frees: [], after: [], closed: false };
  const noted = (key: string, f: (...a: number[]) => number) => (...args: number[]): number => {
    if (calls.closed) calls.after.push(key);
    const r = f(...args);
    if (key === 'calloc') calls.callocs.push(r);
    if (key === 'free') calls.frees.push(args[0]);
    return r;
  };
  run.exports = Object.fromEntries(Object.entries(run.exports).map(([k, v]) => [k, typeof v === 'function' ? noted(k, v as (...a: number[]) => number) : v])) as unknown as SharedExports;
  return calls;
}
// A worker that counts the attach messages it is given and hands them to `w`, and the state of the last one.
interface Counted { postMessage(message: unknown, transfer: never[]): void; posts: number; state: Int32Array | null }
const counting = (w: Worker): Counted => {
  const c: Counted = {
    posts: 0,
    state: null,
    postMessage(message, transfer) {
      c.posts++;
      c.state = (message as { state: Int32Array }).state;
      w.postMessage(message, transfer as never);
    },
  };
  return c;
};

async function expireAttach(session: Session, good: Counted, silent: Worker, previous: number, returning?: Counted) {
  const now = vi.spyOn(performance, 'now').mockReturnValue(0);
  try {
    const pending = session.attachWorkers([good, silent], { timeoutMs: 100 });
    const rejected = expect(pending).rejects.toMatchObject({ code: 'ERR_ARMUSER_TIMEOUT' });
    while (attached(session) !== previous + 1) await new Promise<void>(resolve => setImmediate(resolve));
    now.mockReturnValue(101);
    if (returning) {
      while (returning.posts < 2 || attached(session) !== 1) await new Promise<void>(resolve => setImmediate(resolve));
      now.mockReturnValue(202);
    }
    await rejected;
  } finally {
    now.mockRestore();
  }
}

// Where the canary under each worker's stack is in the memory of the run, found by its bytes.
function canaries(session: Session): number[] {
  const words = new Uint32Array(sharedRun(session)!.memory.buffer), at: number[] = [];
  for (let i = 0; i + 3 < words.length; i++) if (words[i] === CANARY && words[i + 1] === CANARY && words[i + 2] === CANARY && words[i + 3] === CANARY) at.push(i * 4);
  return at;
}

describe('guest threads on workers', () => {
  test('compute the same result alone and on four workers', async ({ compute, annotate }) => {
    const alone = await compute(0), four = await compute(4);
    expect(alone.out).toBe('compute 30065456937504674 30063214671258683 30066306754395360 30066957148619156\n');
    expect(four.out).toBe(alone.out);
    await annotate(`0 workers ${alone.seconds} s, 4 workers ${four.seconds} s`);
  });

  test('two threads on workers that fault on one page nothing has touched both load it', async ({ workers, sharedLinux: shared }) => {
    const { out, io } = sinks();
    using session = await start({ module: shared.module, fingerprint: shared.fingerprint, elf: FIRST_LOAD_BY_TWO, argv: ['load'], host: hostFactory('memory')(io), processors: 2 });
    // Without workers and in steps of one instruction, up to where each thread is at its load.
    while (text(out) !== 'cp') expect(session.step(1)).toEqual({ kind: 'yield' });
    await session.attachWorkers(workers(2));
    // The budget is one slice of a thread and a part: each gets a slice, and the step waits for both ends before it handles one.
    expect(session.step((1 << 20) + 1000)).toEqual({ kind: 'yield' });
    expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
  });

  test('attach, leave and attach again, to the same session and to another one', async ({ workers, sharedLinux: shared }) => {
    const ws = workers(2);
    using first = await start(tinyRun(shared));
    await first.attachWorkers(ws);
    expect(attached(first)).toBe(2);
    await first.detachWorkers();
    expect(attached(first)).toBe(0);
    await first.attachWorkers(ws);
    expect(attached(first)).toBe(2);
    await first.detachWorkers();
    expect(await finish(first)).toEqual({ kind: 'exit', code: 3 });
    using second = await start(tinyRun(shared));
    await second.attachWorkers(ws);
    expect(attached(second)).toBe(2);
    await second.detachWorkers();
    expect(await finish(second)).toEqual({ kind: 'exit', code: 3 });
  });

  test('a worker ignores messages that are not those of a session', async ({ workers, sharedLinux: shared }) => {
    const [w] = workers(1);
    for (const message of [null, 1, 'attach', { type: 'other' }, { type: 'armuser-linux-attach' }]) w.postMessage(message);
    using session = await start(tinyRun(shared));
    await session.attachWorkers([w]);
    expect(attached(session)).toBe(1);
    await session.detachWorkers();
  });

  test('detach with no worker attached does nothing', async ({ sharedLinux: shared }) => {
    using session = await start(tinyRun(shared));
    await session.detachWorkers();
    await session.attachWorkers([]);
    expect(attached(session)).toBe(0);
  });
});

describe('snapshots', () => {
  test('are refused while workers are attached and taken once they have left', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    await session.attachWorkers(workers(2));
    for (const take of [() => session.snapshot(), () => session.compactSnapshot()]) expect(take).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_STATE' }));
    await expect(session.save(() => {})).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
    expect(session.state).toBe('running');
    await session.detachWorkers();
    const snapshot = session.snapshot();
    session.free();
    expect(await finish(await restore({ ...shared, host: hostFactory('memory')(), snapshot }))).toEqual({ kind: 'exit', code: 3 });
  });
});

describe('free', () => {
  test('with workers attached takes them back first, and they attach to another session', async ({ workers, sharedLinux: shared }) => {
    const ws = workers(2);
    using session = await start(tinyRun(shared));
    await session.attachWorkers(ws);
    const run = sharedRun(session)!;
    session.free();
    expect(session.state).toBe('freed');
    expect(run.exports.armu_wasm_linux_workers_attached(run.handle)).toBe(0);
    await session.detachWorkers();
    using next = await start(tinyRun(shared));
    await next.attachWorkers(ws);
    expect(attached(next)).toBe(2);
    expect(await drive(next)).toEqual({ kind: 'exit', code: 3 });
  });
});

// A module that imports a shared memory of one page and exports the stack pointer and the worker entry, but not __wasm_init_tls: a module of another build.
function withoutTlsInit(): WebAssembly.Module {
  const name = (t: string): number[] => [t.length, ...new TextEncoder().encode(t)];
  const section = (id: number, body: number[]): number[] => [id, body.length, ...body];
  return new WebAssembly.Module(new Uint8Array([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    ...section(1, [1, 0x60, 1, 0x7f, 1, 0x7f]),
    ...section(2, [1, ...name('env'), ...name('memory'), 0x02, 0x03, 1, 1]),
    ...section(3, [1, 0]),
    ...section(6, [1, 0x7f, 1, 0x41, 0, 0x0b]),
    ...section(7, [2, ...name('__stack_pointer'), 0x03, 0, ...name('armu_wasm_linux_worker_run'), 0x00, 0]),
    ...section(10, [1, 4, 0, 0x41, 0, 0x0b]),
  ]));
}

describe('the worker script', () => {
  test('a module without an export it calls fails the attach by name, and the worker answers the next one', async ({ workers, sharedLinux: shared }) => {
    const [w] = workers(1);
    const state = new Int32Array(new SharedArrayBuffer(8));
    state[0] = POSTED;
    const { port1, port2 } = new MessageChannel();
    const replied = new Promise<unknown>((resolve) => port1.once('message', resolve));
    const memory = new WebAssembly.Memory({ initial: 1, maximum: 1, shared: true });
    w.postMessage({ type: ATTACH, protocol: PROTOCOL, module: withoutTlsInit(), memory, handle: 0, block: 0, stackTop: 1024, state, reply: port2 }, [port2]);
    expect(await replied).toMatchObject({ kind: 'failed', message: expect.stringMatching(/__wasm_init_tls|not a function/) });
    port1.close();
    expect(Atomics.load(state, 0)).toBe(FAILED);
    using session = await start(tinyRun(shared));
    await session.attachWorkers([w]);
    expect(attached(session)).toBe(1);
    await session.detachWorkers();
  });
});

describe('the canary under each stack', () => {
  test('damaged, fails the session by name when the workers leave', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    await session.attachWorkers(workers(2));
    const at = canaries(session);
    expect(at).toHaveLength(2);
    new Uint8Array(sharedRun(session)!.memory.buffer)[at[1] + 15] ^= 1;
    await expect(session.detachWorkers()).rejects.toMatchObject({ code: 'ERR_ARMUSER_INTERNAL', message: expect.stringMatching(/stack of a worker/) });
    expect(session.state).toBe('failed');
    expect(attached(session)).toBe(0);
    session.free();
    expect(session.state).toBe('freed');
  });

  test('damaged while the workers are attached, fails the session by name at the end of the next step', async ({ workers, sharedLinux: shared }) => {
    const ws = workers(1);
    using session = await start(tinyRun(shared));
    await session.attachWorkers(ws);
    const [at] = canaries(session);
    new Uint8Array(sharedRun(session)!.memory.buffer)[at + 4] ^= 1;
    expect(() => session.step(1000)).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_INTERNAL', message: expect.stringMatching(/stack of a worker/) }));
    expect(session.state).toBe('failed');
    // The worker is still inside the failed run: only terminating it ends it.
    await ws[0].terminate();
  });

  test('damaged, fails the session by name at free, which a second call ends', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    await session.attachWorkers(workers(1));
    const [at] = canaries(session);
    new Uint8Array(sharedRun(session)!.memory.buffer)[at] ^= 1;
    expect(() => session.free()).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_INTERNAL' }));
    expect(session.state).toBe('failed');
    session.free();
    expect(session.state).toBe('freed');
  });
});

describe('refusals', () => {
  test('a worker that never answers is a timeout by name, and the session goes on', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    const error = await session.attachWorkers(workers(1, SILENT), { timeoutMs: 200 }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(ArmuserError);
    expect(code(error)).toBe('ERR_ARMUSER_TIMEOUT');
    expect(attached(session)).toBe(0);
    expect(await finish(session)).toEqual({ kind: 'exit', code: 3 });
  });

  test('a worker that never answers is taken back alone: the workers attached before stay, and the next drive completes with them', async ({ workers, sharedLinux: shared, threads }) => {
    const four = workers(4).map(counting), [fifth] = workers(1, SILENT), good = counting(workers(1)[0]);
    using session = await start({ module: shared.module, fingerprint: shared.fingerprint, elf: threads, argv: ['threads', 'compute'], host: hostFactory('memory')(sinks().io), processors: 4 });
    await session.attachWorkers(four);
    await expect(session.attachWorkers([fifth], { timeoutMs: 200 })).rejects.toMatchObject({ code: 'ERR_ARMUSER_TIMEOUT' });
    expect(attached(session)).toBe(4);
    await expireAttach(session, good, workers(1, SILENT)[0], 4);
    expect(attached(session)).toBe(4);
    expect(four.map(w => Atomics.load(w.state!, 0))).toEqual([ENTERED, ENTERED, ENTERED, ENTERED]);
    expect(Atomics.load(good.state!, 0)).not.toBe(ENTERED);
    expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
    await session.detachWorkers();
    expect(four.map(w => Atomics.load(w.state!, 0))).toEqual([LEFT, LEFT, LEFT, LEFT]);
  });

  test('the block of a worker that never answers goes back at once, and its message, taken late, enters nothing', async ({ onTestFinished, sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    const calls = watch(session);
    const [w] = workers(1, RECORDING);
    const first = next(w);
    await expect(session.attachWorkers([w], { timeoutMs: 100 })).rejects.toMatchObject({ code: 'ERR_ARMUSER_TIMEOUT' });
    expect(await first).toBe(calls.callocs[0]);
    expect(calls.frees).toEqual(calls.callocs);
    const { port1, port2 } = new MessageChannel();
    const late = new Worker(LATE, { eval: true, workerData: { port: port2 }, transferList: [port2] });
    onTestFinished(() => late.terminate().then(() => {}));
    expect(await next(late)).toBe('ready');
    await expect(session.attachWorkers([port1], { timeoutMs: 100 })).rejects.toMatchObject({ code: 'ERR_ARMUSER_TIMEOUT' });
    // Given back before the late worker took its message.
    expect(calls.callocs).toHaveLength(2);
    expect(calls.frees).toEqual(calls.callocs);
    const handled = next(late);
    late.postMessage('go');
    expect(await handled).toBe('handled');
    expect(attached(session)).toBe(0);
    expect(() => session.snapshot()).not.toThrow();
    expect(await finish(session)).toEqual({ kind: 'exit', code: 3 });
  });

  test('a worker of another release refuses the message by name, and its block goes back', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    const calls = watch(session);
    const [w] = workers(1, REFUSING);
    const first = next(w);
    await expect(session.attachWorkers([w])).rejects.toMatchObject({ code: 'ERR_ARMUSER_INTERNAL', message: expect.stringMatching(/another release/) });
    expect(await first).toBe(calls.callocs[0]);
    expect(calls.frees).toEqual(calls.callocs);
    expect(() => session.snapshot()).not.toThrow();
    expect(await finish(session)).toEqual({ kind: 'exit', code: 3 });
  });

  test('a worker whose postMessage throws alone: its error, its block given back, and nothing left on the board', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    const calls = watch(session);
    const broken = { postMessage: () => { throw new Error('closed'); } };
    await expect(session.attachWorkers([broken])).rejects.toThrow('closed');
    expect(calls.callocs).toHaveLength(1);
    expect(calls.frees).toEqual(calls.callocs);
    expect(() => session.snapshot()).not.toThrow();
    await session.attachWorkers(workers(1));
    expect(attached(session)).toBe(1);
    await session.detachWorkers();
    expect(await finish(session)).toEqual({ kind: 'exit', code: 3 });
  });

  test('a worker whose postMessage throws after a good one of the call entered: both taken back, the workers attached before attached again', async ({ sharedLinux: shared, workers, warmed }) => {
    using session = await start(tinyRun(shared));
    const before = workers(2).map(counting);
    await session.attachWorkers(before);
    const good = await warmed();
    const calls = watch(session);
    const broken = { postMessage: () => {
      waitEntered(good.state!);
      throw new Error('closed');
    } };
    await expect(session.attachWorkers([good, broken])).rejects.toThrow('closed');
    expect(attached(session)).toBe(2);
    expect(before.map((w) => w.posts)).toEqual([2, 2]);
    // The blocks of the call, then those of the two posted again.
    expect(calls.callocs).toHaveLength(4);
    expect(calls.frees).toEqual(expect.arrayContaining(calls.callocs.slice(0, 2)));
    await session.detachWorkers();
    expect(() => session.snapshot()).not.toThrow();
    await session.attachWorkers(before);
    expect(attached(session)).toBe(2);
    await session.detachWorkers();
    expect(await finish(session)).toEqual({ kind: 'exit', code: 3 });
  });

  test('a worker attached before whose event loop is busy past the deadline of the take-back is let go, and the board keeps only the attached workers', async ({ sharedLinux: shared, workers, warmed }) => {
    using session = await start(tinyRun(shared));
    const a = counting(workers(1)[0]), [b] = workers(1, BLOCKING);
    await session.attachWorkers([a, b]);
    // b takes this once it has left in the take-back, and the message posted to it again waits until the flag is set.
    const flag = new Int32Array(new SharedArrayBuffer(4));
    b.postMessage({ hold: flag });
    const good = await warmed();
    await expireAttach(session, good, workers(1, SILENT)[0], 2, a);
    Atomics.store(flag, 0, 1);
    Atomics.notify(flag, 0);
    expect(attached(session)).toBe(1);
    expect(() => session.snapshot()).toThrow(/^1 workers/);
    await session.attachWorkers([b]);
    expect(attached(session)).toBe(2);
    await session.detachWorkers();
    expect(() => session.snapshot()).not.toThrow();
    expect(await finish(session)).toEqual({ kind: 'exit', code: 3 });
  });

  test('a worker whose postMessage calls a free that times out and then throws: nothing of it is left on the board', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    const calls = watch(session);
    let state: Int32Array | null = null;
    // Stands for a worker that entered and has not yet left when free waits for it.
    const entered = { postMessage: (m: { state: Int32Array }) => {
      state = m.state;
      Atomics.store(m.state, 0, ENTERED);
    } };
    const broken = { postMessage: () => {
      // The clock runs a minute ahead at each read, so that free gives up at its first look.
      let t = performance.now();
      const now = vi.spyOn(performance, 'now').mockImplementation(() => t += 60000);
      try {
        expect(() => session.free()).toThrow(expect.objectContaining({ code: 'ERR_ARMUSER_TIMEOUT' }));
      } finally {
        now.mockRestore();
      }
      Atomics.store(state!, 0, LEFT);
      throw new Error('closed');
    } };
    await expect(session.attachWorkers([entered, broken])).rejects.toThrow('closed');
    expect(calls.callocs).toHaveLength(2);
    expect([...calls.frees].sort()).toEqual([...calls.callocs].sort());
    expect(() => session.snapshot()).not.toThrow();
    await session.attachWorkers(workers(1));
    expect(attached(session)).toBe(1);
    await session.detachWorkers();
    expect(await finish(session)).toEqual({ kind: 'exit', code: 3 });
  });

  test('free in the wait of a take-back: the take-back calls nothing of the freed run and posts nothing more', async ({ sharedLinux: shared, workers, warmed }) => {
    using session = await start(tinyRun(shared));
    const before = workers(2).map(counting);
    await session.attachWorkers(before);
    const calls = watch(session);
    // The worker of the call enters, and then the second postMessage throws: the take-back makes every worker leave, and waits. The worker attached
    // once before, so that it has started: its first message is taken only once its thread has imported the script.
    const good = await warmed();
    const broken = { postMessage: () => {
      waitEntered(good.state!);
      throw new Error('closed');
    } };
    const attaching = session.attachWorkers([good, broken]);
    session.free();
    expect(session.state).toBe('freed');
    calls.closed = true;
    await expect(attaching).rejects.toThrow('closed');
    expect(calls.after).toEqual([]);
    expect(before.map((w) => w.posts)).toEqual([1, 1]);
    // Every worker is back in its event loop.
    using other = await start(tinyRun(shared));
    await other.attachWorkers([...before, good]);
    expect(attached(other)).toBe(3);
    await other.detachWorkers();
  });

  test('free in the wait of a detach: the detach calls nothing of the freed run and resolves', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    const ws = workers(2);
    await session.attachWorkers(ws);
    const calls = watch(session);
    const detaching = session.detachWorkers();
    session.free();
    calls.closed = true;
    await expect(detaching).resolves.toBeUndefined();
    expect(calls.after).toEqual([]);
    using other = await start(tinyRun(shared));
    await other.attachWorkers(ws);
    expect(attached(other)).toBe(2);
    await other.detachWorkers();
  });

  test('a module without a shared memory has no workers', async ({ loaded, workers }) => {
    using session = await start(tinyRun(loaded));
    await expect(session.attachWorkers(workers(1))).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
  });

  test('a thread that cannot block, as a browser main thread, cannot step a run with workers', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    const wait = vi.spyOn(Atomics, 'wait').mockImplementation(() => { throw new TypeError('Atomics.wait cannot be called in this context'); });
    try {
      await expect(session.attachWorkers(workers(1))).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL', message: expect.stringMatching(/in a worker/) });
    } finally {
      wait.mockRestore();
    }
  });

  test('a page that is not cross-origin isolated cannot post the memory', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    vi.stubGlobal('crossOriginIsolated', false);
    try {
      await expect(session.attachWorkers(workers(1))).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL', message: expect.stringMatching(/cross-origin isolated/) });
    } finally {
      vi.unstubAllGlobals();
    }
  });

  test('an isolated worker without SharedArrayBuffer cannot post the memory', async ({ sharedLinux: shared }) => {
    using session = await start(tinyRun(shared));
    const postMessage = vi.fn();
    const constructor = Object.getOwnPropertyDescriptor(globalThis, 'SharedArrayBuffer')!;
    vi.stubGlobal('crossOriginIsolated', true);
    Reflect.deleteProperty(globalThis, 'SharedArrayBuffer');
    try {
      await expect(session.attachWorkers([{ postMessage }])).rejects.toMatchObject({
        code: 'ERR_ARMUSER_UNIMPL', message: expect.stringMatching(/not cross-origin isolated/),
      });
      expect(postMessage).not.toHaveBeenCalled();
    } finally {
      Object.defineProperty(globalThis, 'SharedArrayBuffer', constructor);
      vi.unstubAllGlobals();
    }
  });

  test('more workers than the run takes are refused before any is posted', async ({ sharedLinux: shared }) => {
    using session = await start(tinyRun(shared));
    const posted = vi.fn();
    await expect(session.attachWorkers(Array.from({ length: 65 }, () => ({ postMessage: posted })))).rejects.toMatchObject({ code: 'ERR_ARMUSER_BUSY' });
    expect(posted).not.toHaveBeenCalled();
  });

  test('something that is not a worker is a TypeError', async ({ sharedLinux: shared }) => {
    using session = await start(tinyRun(shared));
    await expect(session.attachWorkers([{} as Worker])).rejects.toThrow(TypeError);
  });

  test('a freed session takes no workers', async ({ sharedLinux: shared, workers }) => {
    using session = await start(tinyRun(shared));
    session.free();
    await expect(session.attachWorkers(workers(1))).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE' });
  });
});
