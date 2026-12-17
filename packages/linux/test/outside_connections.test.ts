// The connections and datagrams that a host hands to the embedder (include/armuser/host.h, "Streams" and "Datagrams"), seen from the host table alone: the
// tests call the functions as the layer does, with no module and no guest.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';

const encoder = new TextEncoder(), decoder = new TextDecoder();
const EAGAIN = -11;
const never = () => new AbortController().signal;
const later = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
// One turn of the event loop, for the work a stream has queued.
const turn = () => new Promise<void>((resolve) => setImmediate(resolve));
// A promise and the function that settles it, for the event a test stands on.
const happening = () => {
  let happen!: () => void;
  const promise = new Promise<void>((resolve) => { happen = resolve; });
  return { promise, happen };
};

// A guest that writes faster than the embedder takes does not make the memory host keep bytes and promises without bound: past 1 MiB that the sink of a
// connection has not taken, and past 64 awaited datagrams of one endpoint, the host says "not now" (host.h), and a socket that is full is not writable.
describe('the memory host when the embedder is slow', () => {
  test('past 1 MiB that the sink has not taken a write is not now, and the socket is not writable', () => {
    const host = memoryHost({ unixSockets: { '/run/slow': () => ({ readable: new ReadableStream(), writable: new WritableStream({ write: () => new Promise(() => {}) }) }) } });
    const fd = host.connect!(2, encoder.encode('/run/slow'));
    const chunk = new Uint8Array(65536);
    let taken = 0, answer = 0;
    for (let i = 0; i < 100 && (answer = host.write(fd, chunk)) > 0; i++) taken += answer;
    expect(answer).toBe(EAGAIN);
    expect(taken).toBeGreaterThanOrEqual(1 << 20);
    expect(taken).toBeLessThanOrEqual((1 << 20) + 2 * 65536);
    expect(host.poll!(fd, 4) & 4).toBe(0);
  });

  test('past 64 datagrams that nobody answered a send is not now, and the embedder never sees the one refused', () => {
    let asked = 0;
    const host = memoryHost({ udp: () => { asked++; return new Promise(() => {}); } });
    const endpoint = host.openDatagram!(1), to = new Uint8Array(18);
    let sent = 0;
    while (sent < 1000 && host.sendto!(endpoint, to, new Uint8Array(1)) === 1) sent++;
    expect(sent).toBe(64);
    expect(host.sendto!(endpoint, to, new Uint8Array(1))).toBe(EAGAIN);
    expect(host.poll!(endpoint, 4) & 4).toBe(0);
    expect(asked).toBe(64);
  });
});

// A Connection a function of unixSockets returned is the host's: the guest's half-close ends its writable, and its close cancels its readable.
describe('the end of the guest\'s writing and its close', () => {
  test('on the memory host reach the connection once, after a half-close and a close', async () => {
    const closed = [happening(), happening()], cancels = [happening(), happening()];
    let made = 0, ended = 0, cancelled = 0;
    const host = memoryHost({ unixSockets: { '/run/once': () => {
      const [mine, cancel] = [closed[made]!, cancels[made++]!];
      return { readable: new ReadableStream({ cancel() { cancelled++; cancel.happen(); } }), writable: new WritableStream({ close() { ended++; mine.happen(); } }) };
    } } });
    const fd = host.connect!(2, encoder.encode('/run/once'));
    expect(fd).toBeGreaterThanOrEqual(3);
    expect(host.shutdown!(fd, 1)).toBe(0);
    expect(host.close(fd)).toBe(0);
    await closed[0]!.promise;
    const again = host.connect!(2, encoder.encode('/run/once'));
    expect(host.close(again)).toBe(0);
    await Promise.all([closed[1]!.promise, cancels[1]!.promise]);
    expect(cancelled, 'the guest\'s close cancels the readable').toBe(2);
    expect(ended, 'a close without a half-close ends the writable too, and no connection ends it twice').toBe(2);
  });

  test('on the Node host end the writable of the embedder\'s connection and cancel its readable', async () => {
    const seen: string[] = [];
    const closed = happening(), cancelled = happening();
    using host = nodeHost({ unixSockets: { '/run/half': () => ({
      readable: new ReadableStream({ cancel() { seen.push('cancel'); cancelled.happen(); } }),
      writable: new WritableStream({ close() { seen.push('close'); closed.happen(); } }),
    }) } });
    const fd = host.connect!(2, encoder.encode('/run/half'));
    expect(fd).toBeGreaterThanOrEqual(3);
    expect(host.shutdown!(fd, 1)).toBe(0);
    await closed.promise;
    expect(seen).toEqual(['close']);
    expect(host.close(fd)).toBe(0);
    await cancelled.promise;
    expect(seen).toEqual(['close', 'cancel']);
  });
});

// The memory host has no timer: the virtual time moves when the embedder calls wait. What it measures: while a write of the guest is in the embedder's sink,
// a wait stands still and ends when the sink has taken the bytes, so an answer the sink makes before it settles arrives with no time passed; an answer made
// later, from a timer of the embedder's own, arrives after the guest's deadline.
describe('the virtual clock of the memory host and a connection of the embedder', () => {
  type Connection = () => { readable: ReadableStream<Uint8Array>; writable: WritableStream<Uint8Array> };
  // A connection that answers each write with the same bytes after `ms` of real time, made inside the sink (the transform of a TransformStream).
  const echoAfter = (ms: number): Connection => () => new TransformStream<Uint8Array, Uint8Array>({ async transform(chunk, controller) { await later(ms); controller.enqueue(chunk); } });
  // What a guest with a one-second deadline for an answer sees: the step returns with the read not answered, drive calls wait with the deadline, and the next
  // step reads; the guest waits again until the deadline has passed or the answer is there. Returns what it read, and the virtual nanoseconds that passed.
  async function oneWait(connection: Connection) {
    const host = memoryHost({ unixSockets: { '/run/echo': connection } });
    const fd = host.connect!(2, encoder.encode('/run/echo'));
    const start = host.clock(1);
    expect(host.write(fd, encoder.encode('ping'))).toBe(4);
    const buf = new Uint8Array(16);
    expect(host.read(fd, buf)).toBe(EAGAIN);
    let n = EAGAIN;
    for (let round = 0; round < 2 && n === EAGAIN; round++) {
      await host.wait(1e9, never());
      n = host.read(fd, buf);
    }
    return { answer: n > 0 ? decoder.decode(buf.subarray(0, n)) : n, passed: host.clock(1) - start };
  }

  test('stands still while the embedder\'s sink works on a write, and the answer comes before the guest\'s deadline', async () => {
    const first = await oneWait(echoAfter(40));
    expect(first.answer).toBe('ping');
    expect(first.passed, `no time passed for the guest: ${first.passed} ns`).toBeLessThan(1000000n);
    await expect(oneWait(echoAfter(5))).resolves.toEqual(first);
  });

  test('is not held by a sink that waits for the host to read while the host holds 1 MiB it does not read', async () => {
    const host = memoryHost({ unixSockets: { '/run/echo': () => new TransformStream() } });
    const fd = host.connect!(2, encoder.encode('/run/echo'));
    const chunk = new Uint8Array(65536);
    let answer = 0;
    for (let i = 0; i < 100 && (answer = host.write(fd, chunk)) > 0; i++) await turn();
    expect(answer).toBe(EAGAIN);
    const start = host.clock(1);
    await host.wait(1e9, never());
    await host.wait(1e9, never());
    expect(host.clock(1) - start).toBeGreaterThanOrEqual(2000000000n);
  });

  test('passes the guest\'s deadline before an answer that the embedder makes after its sink took the write', async () => {
    const release = happening();
    const slow: Connection = () => {
      let out!: ReadableStreamDefaultController<Uint8Array>;
      const readable = new ReadableStream<Uint8Array>({ start(c) { out = c; } });
      // The sink takes the write at once; the embedder answers when the test says so, which is after the guest's deadline.
      return { readable, writable: new WritableStream({ write(chunk) { void release.promise.then(() => out.enqueue(chunk)); } }) };
    };
    const r = await oneWait(slow);
    release.happen();
    expect(r.answer, 'the deadline passed first').toBe(EAGAIN);
    expect(r.passed, `the whole second passed: ${r.passed} ns`).toBeGreaterThanOrEqual(1000000000n);
  });
});
