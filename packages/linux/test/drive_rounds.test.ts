// The rounds of drive that fetch what a step asked for (linux.h, "Fetch"). No module is needed: drive is given a stand-in session whose steps return
// the outcomes of a script. The stand-in has the members of a session that drive reads (the page function and the fetched pages of its module, its
// host, its step count), so it follows packages/linux/src/armuser.ts: a change of those members there is a change of `standIn` here.
import { describe, expect, test } from 'vitest';
import { FETCH_FIRST, drive, type FetchPages, type FetchRequest, type Outcome, type Session } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';

const PAGE = 4096;
const FETCH: Outcome = { kind: 'fetch' }, YIELD: Outcome = { kind: 'yield' }, EXIT: Outcome = { kind: 'exit', code: 0 };
const pages = (block: number, page: number, count: number, pid = 1): FetchRequest => ({ kind: 'pages', block, page, count, pid });
const file = (path: string, length: number, offset = 0): FetchRequest => ({ kind: 'file', fd: 4, path, offset, length, pid: 1 });
const zeroed: FetchPages = async (_block, _page, count) => new Uint8Array(count * PAGE);
// A fetch that is answered only by its signal: it rejects with the reason when it is told to let go.
const untilAborted = (signal: AbortSignal) => new Promise<never>((_, reject) => { signal.addEventListener('abort', () => reject(signal.reason), { once: true }); });
const deferred = <T>() => {
  let resolve!: (value: T) => void, reject!: (why: unknown) => void;
  const promise = new Promise<T>((res, rej) => { resolve = res; reject = rej; });
  return { promise, resolve, reject };
};

interface Fetched { block: number; page: number; count: number }
interface StandIn {
  session: Session;
  /** The steps made. */
  steps: () => number;
  /** For each step, the page ranges that were at hand when it ran, or null. */
  seen: (string[] | null)[];
  /** What the session holds of a round now. */
  held: () => Fetched[] | null;
}
// A session as drive sees one. `script` is the list of the outcomes of its steps (the last one again after its end); `requests` is what
// fetchRequests lists, by the number of steps made. What a round brought is for the step that asked, and a step that goes on drops it and is counted.
function standIn({ script, requests, host = {}, fetchPages }: { script: Outcome[]; requests: FetchRequest[] | ((steps: number) => FetchRequest[]); host?: object; fetchPages?: FetchPages }): StandIn {
  let steps = 0;
  const seen: (string[] | null)[] = [];
  const s = {
    m: { fetchPages: fetchPages ?? null, fetched: null as Fetched[] | null },
    host,
    stepNo: 0,
    step(): Outcome {
      seen.push(s.m.fetched?.map((f) => `${f.block}:${f.page}:${f.count}`) ?? null);
      const outcome = script[Math.min(steps++, script.length - 1)];
      if (outcome.kind !== 'fetch') { s.m.fetched = null; s.stepNo++; }
      return outcome;
    },
    charged: () => 1,
    pump: () => {}, // No terminal or connections to service on a driver stop.
    fetchRequests: () => (typeof requests === 'function' ? requests(steps) : requests),
  };
  return { session: s as unknown as Session, steps: () => steps, seen, held: () => s.m.fetched };
}
// What nobody can fetch is the host's stop, of no process.
const hostStop = (message: RegExp) => ({ kind: 'stop', reason: 'host', pid: 0, message: expect.stringMatching(message) });

describe('drive, on a fetch outcome that lists pages', () => {
  test('starts the fetch of every range of the list before any is answered', async () => {
    const started: number[][] = [], answers = [deferred<Uint8Array>(), deferred<Uint8Array>()];
    const { session } = standIn({
      script: [FETCH, { kind: 'exit', code: 3 }], requests: [pages(0, 4, 2), pages(1, 0, 16, 2)],
      fetchPages: (block, page, count) => { started.push([block, page, count]); return answers[started.length - 1].promise; },
    });
    const driving = drive(session);
    await Promise.resolve();
    expect(started).toEqual([[0, 4, 2], [1, 0, 16]]);
    answers[0].resolve(new Uint8Array(2 * PAGE));
    answers[1].resolve(new Uint8Array(16 * PAGE));
    await expect(driving).resolves.toEqual({ kind: 'exit', code: 3 });
  });

  test('holds what the round brought for the step that asked, and drops it when the run goes on', async () => {
    const { session, seen, held } = standIn({ script: [FETCH, YIELD, EXIT], requests: [pages(0, 4, 2), pages(1, 0, 16, 2)], fetchPages: zeroed });
    await drive(session);
    expect([seen, held()]).toEqual([[null, ['0:4:2', '1:0:16'], null], null]);
  });

  test('makes one fetch of two requests for the same range', async () => {
    let calls = 0;
    const { session } = standIn({ script: [FETCH, EXIT], requests: [pages(0, 0, 1, 1), pages(0, 0, 1, 2)], fetchPages: (...range) => { calls++; return zeroed(...range); } });
    await drive(session);
    expect(calls).toBe(1);
  });

  test('rejects with the error of a fetch that fails, tells the other fetches of the round to let go and holds nothing', async () => {
    let other!: AbortSignal;
    const { session, held } = standIn({
      script: [FETCH], requests: [pages(0, 0, 1), pages(0, 8, 1)],
      fetchPages: (_block, page, _count, signal) => {
        if (page === 0) return Promise.reject(new Error('the assets said 503'));
        other = signal;
        return untilAborted(signal);
      },
    });
    await expect(drive(session)).rejects.toThrow(/the assets said 503/);
    expect([other.aborted, held()]).toEqual([true, null]);
  });

  test.each([
    ['fewer bytes than the pages', new Uint8Array(PAGE)],
    ['a string', 'text'],
    ['null', null],
  ])('rejects with a TypeError that names the range when a fetch resolves to %s', async (_, bad) => {
    const { session } = standIn({ script: [FETCH], requests: [pages(2, 3, 2)], fetchPages: async () => bad as Uint8Array });
    await expect(drive(session)).rejects.toThrow(expect.objectContaining({ name: 'TypeError', message: expect.stringMatching(/the 2 pages \(8192 bytes\) from page 3 of block 2/) }));
  });

  test('rejects as aborted when its signal aborts while a fetch is in flight, and the fetch is told', async () => {
    const stop = new AbortController(), started = deferred<AbortSignal>();
    const { session } = standIn({ script: [FETCH], requests: [pages(0, 0, 1)], fetchPages: (_block, _page, _count, signal) => { started.resolve(signal); return untilAborted(signal); } });
    const driving = drive(session, { signal: stop.signal });
    const told = await started.promise;
    stop.abort();
    await expect(driving).rejects.toMatchObject({ name: 'AbortError' });
    expect(told.aborted).toBe(true);
  });
});

describe('drive, on a fetch outcome that lists files', () => {
  test('passes each file of the list to supplyFile of the host, with the number of the step', async () => {
    const asked: object[] = [];
    const { session } = standIn({ script: [FETCH, EXIT], requests: [file('/f', 9)], host: { supplyFile: async (q: object) => { asked.push(q); } } });
    await expect(drive(session)).resolves.toEqual(EXIT);
    expect(asked).toEqual([{ fd: 4, path: '/f', offset: 0, length: 9, step: 0 }]);
  });

  test('fetches the pages and the files of one round together', async () => {
    const order: string[] = [];
    const { session } = standIn({
      script: [FETCH, EXIT], requests: [pages(0, 0, 1), file('/f', 1)],
      host: { supplyFile: async () => { order.push('file'); } },
      fetchPages: (...range) => { order.push('pages'); return zeroed(...range); },
    });
    await drive(session);
    expect(order.sort()).toEqual(['file', 'pages']);
  });

  // The call is made again from its start after each round: it reads the program, and then the interpreter. Both are above fetchedFilesBytes together.
  test('holds the files one system call needs in two rounds until the call has them all', async () => {
    const MI = 1048576, fs = new MemoryFs(), asked: string[] = [];
    fs.add('/prog', 'file', { later: 3 * MI });
    fs.add('/interp', 'file', { later: MI });
    const host = memoryHost({ fs, fetchedFilesBytes: 2 * MI, fetchFile: async (path) => { asked.push(path); return new Uint8Array(path === '/prog' ? 3 * MI : MI); } });
    // The first file of the two that a read of its first byte has no contents for, as the request of the call.
    const missing = (): FetchRequest[] => ['/prog', '/interp'].flatMap((path) => {
      const fd = host.open(new TextEncoder().encode(path), 0, 0);
      return host.read(fd, new Uint8Array(1)) === FETCH_FIRST ? [{ kind: 'file' as const, fd, path, offset: 0, length: 1, pid: 1 }] : [];
    }).slice(0, 1);
    const { session, steps } = standIn({ script: [FETCH, FETCH, EXIT], requests: missing, host });
    await expect(drive(session)).resolves.toEqual(EXIT);
    expect([asked, steps()]).toEqual([['/prog', '/interp'], 3]);
  });
});

describe('drive stops the run by name, as a stop of the host', () => {
  test('when the list has pages and the session was restored without fetchPages', async () => {
    const { session } = standIn({ script: [FETCH], requests: [pages(1, 2, 3)] });
    await expect(drive(session)).resolves.toEqual(hostStop(/the run needs 3 pages from page 2 of block 1 and the session was restored without fetchPages/));
  });

  test('when the list has a file and the host has no supplyFile', async () => {
    const { session } = standIn({ script: [FETCH], requests: [{ kind: 'file', fd: 5, path: '/big', offset: 10, length: 20, pid: 1 }] });
    await expect(drive(session)).resolves.toEqual(hostStop(/the run needs 20 bytes at 10 of \/big and the host has no supplyFile/));
  });

  test('when the list is empty', async () => {
    const { session } = standIn({ script: [FETCH], requests: [] });
    await expect(drive(session)).resolves.toEqual(hostStop(/lists none/));
  });

  test('when the run asks again for what eight rounds in a row brought it', async () => {
    let rounds = 0;
    const { session } = standIn({ script: [FETCH], requests: [file('/f', 9)], host: { supplyFile: async () => { rounds++; } } });
    await expect(drive(session)).resolves.toEqual(hostStop(/asks again for what 8 rounds in a row brought it: 9 bytes at 0 of \/f/));
    expect(rounds).toBe(8);
  });
});

// A step that needs a fetch is charged what it was given (2^24 instructions), so the budget bounds the rounds a guest makes the embedder perform.
describe('the budget of drive', () => {
  test('ends a run that asks for other pages at each step with a yield', async () => {
    const { session } = standIn({ script: [FETCH], requests: (n) => [pages(0, n, 1)], fetchPages: zeroed });
    await expect(drive(session, { budget: 10000 })).resolves.toEqual(YIELD);
  });

  test('a budget of three slices pays for three steps that fetch', async () => {
    const { session, steps } = standIn({ script: [FETCH], requests: (n) => [pages(0, n, 1)], fetchPages: zeroed });
    await drive(session, { budget: 3 * (1 << 24) });
    expect(steps()).toBe(3);
  });
});
