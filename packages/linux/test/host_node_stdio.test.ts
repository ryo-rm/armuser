// The standard streams of the Node host given as WHATWG streams, as a descriptor of this process, and what it refuses as a standard stream (host.ts): the host
// takes a lock, never closes, aborts or cancels the stream, and releases the lock when the guest closes the descriptor or at dispose.
import fs from 'node:fs';
import path from 'node:path';
import net from 'node:net';
import { PassThrough } from 'node:stream';
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { run } from '@armuser/linux';
import { movz, SVC, tinyElf } from '../../../tests/support/guest.ts';
import { adr } from './spawn_guests.ts';
import { nodeHost } from '@armuser/linux/host-node';

const EAGAIN = 11, EPIPE = 32;
const never = new AbortController().signal;
const bytes = (text: string) => new TextEncoder().encode(text);
// A promise and the function that settles it: what the test waits for, with no timer.
const deferred = () => { let resolve!: () => void; const promise = new Promise<void>((r) => { resolve = r; }); return { promise, resolve }; };

describe('standard output as a WritableStream', () => {
  const test = base.extend('output', ({ resources }) => {
    const got: string[] = [];
    const sink = { writing: deferred(), release: () => {} };
    const stdout = new WritableStream<Uint8Array>({ write(chunk) { got.push(new TextDecoder().decode(chunk)); sink.writing.resolve(); return new Promise<void>((resolve) => { sink.release = resolve; }); } });
    const h = resources.use(nodeHost({ stdout }));
    return { sink, h, got };
  });

  test('the stream gets its own copy of a write: the layer reuses its buffer after the call', async ({ output: { sink, got, h } }) => {
    const one = bytes('one');
    expect(h.write(1, one)).toBe(3);
    one.fill(0);
    await sink.writing.promise;
    expect(got).toEqual(['one']);
  });
  test('a write answers "not now" while the queue of the stream is full', async ({ output: { sink, h } }) => {
    h.write(1, bytes('one'));
    await sink.writing.promise;
    expect(h.poll!(1, 4) & 4).toBe(0);
    expect(h.write(1, bytes('two'))).toBe(-EAGAIN);
  });
  test('it says when the stream has room again, and then the write is taken', async ({ output: { sink, got, h } }) => {
    h.write(1, bytes('one'));
    await sink.writing.promise;
    const woken = h.wait!(null, never);
    sink.release();
    await woken;
    expect(h.poll!(1, 4) & 4).toBe(4);
    sink.writing = deferred();
    expect(h.write(1, bytes('two'))).toBe(3);
    await sink.writing.promise;
    expect(got).toEqual(['one', 'two']);
  });
});

describe('a stream given as a standard stream', () => {
  const test = base.extend('streams', () => {
    const events = { cancelled: false, closed: false, aborted: false };
    const stdin = new ReadableStream({ cancel() { events.cancelled = true; } });
    const stdout = new WritableStream({ close() { events.closed = true; }, abort() { events.aborted = true; } });
    using h = nodeHost({ stdin, stdout });
    h.read(0, new Uint8Array(1));   // a read is pending on the stream
    h.write(1, bytes('x'));
    h.close(0);
    h.dispose();
    return { stdin, stdout, events };
  });

  test('is the embedder\'s again once the guest closed the descriptor or the host was disposed', ({ streams: { stdin, stdout } }) => {
    expect([stdin.locked, stdout.locked]).toEqual([false, false]);
  });
  test('is never cancelled, closed or aborted by the host', async ({ streams: { events } }) => {
    await new Promise((resolve) => setImmediate(resolve));   // what the host would do after dispose, if it did
    expect(events).toEqual({ cancelled: false, closed: false, aborted: false });
  });
});

base('a stream of standard output that fails is EPIPE for the guest', async () => {
  const stdout = new WritableStream({ write() { throw new Error('the sink failed'); } });
  using h = nodeHost({ stdout });
  expect(h.write(1, bytes('abc'))).toBe(3);
  while (!(h.poll!(1, 4) & 8)) await h.wait!(null, never);
  expect(h.write(1, bytes('abc'))).toBe(-EPIPE);
});

base('a write to a closed OS pipe kills the guest with SIGPIPE or returns EPIPE if ignored', async ({ module, tempDir, resources, runChild }) => {
  const fifo = path.join(tempDir, 'pipe');
  await runChild('mkfifo', [fifo]);
  const reader = fs.openSync(fifo, fs.constants.O_RDONLY | fs.constants.O_NONBLOCK);
  let writer: number;
  try {
    writer = fs.openSync(fifo, fs.constants.O_WRONLY | fs.constants.O_NONBLOCK);
  } finally {
    fs.closeSync(reader);
  }
  resources.defer(() => fs.closeSync(writer));
  const write = async (ignore: boolean) => {
    using host = nodeHost({ stdout: writer });
    const elf = tinyElf([
      ...(ignore ? [adr(1, 56), movz(0, 13), movz(2, 0), movz(3, 8), movz(8, 134), SVC] : []),
      adr(1, 32), movz(0, 1), movz(2, 1), movz(8, 64), SVC, 0xcb0003e0, movz(8, 94), SVC,
    ], '\x01' + '\0'.repeat(31));
    return await run({ module, elf, argv: ['writer'], host });
  };
  expect(await write(false)).toMatchObject({ kind: 'signal', signal: 'SIGPIPE', signo: 13 });
  expect(await write(true)).toEqual({ kind: 'exit', code: EPIPE });
});

describe('standard output as a descriptor of this process whose pipe is full', () => {
  const test = base.extend('pipe', async ({ tempDir, resources, runChild }) => {
    const fifo = path.join(tempDir, 'pipe');
    await runChild('mkfifo', [fifo]);
    const reader = fs.openSync(fifo, fs.constants.O_RDONLY | fs.constants.O_NONBLOCK);
    resources.defer(() => fs.closeSync(reader));
    const writer = fs.openSync(fifo, fs.constants.O_WRONLY | fs.constants.O_NONBLOCK);
    resources.defer(() => fs.closeSync(writer));
    const chunk = Buffer.alloc(4096);
    for (let filled = 0; filled < 1 << 22; filled += 4096) {
      try { fs.writeSync(writer, chunk); } catch (e) { if ((e as NodeJS.ErrnoException).code === 'EAGAIN') break; throw e; }
    }
    const h = resources.use(nodeHost({ stdout: writer }));
    return { h, reader, chunk };
  });

  test('a write answers "not now", and does not spin', ({ pipe: { h } }) => { expect(h.write(1, Buffer.from('x'))).toBe(-EAGAIN); });
  test('it writes again once the reader has taken bytes', ({ pipe: { h, reader, chunk } }) => {
    fs.readSync(reader, chunk);
    expect(h.write(1, Buffer.from('x'))).toBe(1);
  });
});

describe('a standard stream that is none of the forms of the Node host', () => {
  base.each([
    ['a Node stream as stdin', () => nodeHost({ stdin: new PassThrough() as never })],
    ['a Node stream as stdout', () => nodeHost({ stdout: new PassThrough() as never })],
    ['an array of bytes as stderr', () => nodeHost({ stderr: new Uint8Array(1) as never })],
  ])('%s is refused with a TypeError, instead of failing in the guest\'s calls', (_, make) => { expect(make).toThrow(TypeError); });
});

// What the guest's fstat of a standard stream says it is. A program that sizes up its output by it (libuv, so Node, does) writes to a "FIFO" or a "file" and
// to nothing it does not know: the pipes of child_process.spawn are sockets here, and a guest does not hold a socket of this host.
describe('standard output as a socket of this process', () => {
  const S_IFMT = 0o170000, S_IFIFO = 0o010000;
  base('is a FIFO to the guest, as the other streams of the host are, and not a socket it could ask for a name', async ({ tempDir, resources }) => {
    const at = path.join(tempDir, 'socket');
    const server = net.createServer();
    await new Promise<void>((resolve, reject) => { server.once('error', reject); server.listen(at, resolve); });
    resources.defer(() => server.close());
    const client = await new Promise<net.Socket>((resolve) => { const c = net.connect(at, () => resolve(c)); });
    resources.defer(() => client.destroy());
    // Node has no public API that gives the fd of a socket.
    const fd = (client as unknown as { _handle: { fd: number } })._handle.fd;
    expect(fs.fstatSync(fd).isSocket()).toBe(true);
    using h = nodeHost({ stdout: fd });
    const out = new Uint8Array(64);
    expect(h.fstat(1, out)).toBe(0);
    expect(new DataView(out.buffer).getUint32(40, true) & S_IFMT).toBe(S_IFIFO);
  });
});
