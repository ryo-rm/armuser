// The standard streams of the Node host given as WHATWG streams, as a descriptor of this process, and what it refuses as a standard stream (host.ts): the host
// takes a lock, never closes, aborts or cancels the stream, and releases the lock when the guest closes the descriptor or at dispose.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import net from 'node:net';
import { PassThrough } from 'node:stream';
import { afterEach, beforeEach, describe, expect, test } from 'vitest';
import { nodeHost, type NodeHost } from '@armuser/linux/host-node';
import { useScratch } from './scratch.ts';

const EAGAIN = 11, EPIPE = 32;
const never = new AbortController().signal;
const bytes = (text: string) => new TextEncoder().encode(text);
// A promise and the function that settles it: what the test waits for, with no timer.
const deferred = () => { let resolve!: () => void; const promise = new Promise<void>((r) => { resolve = r; }); return { promise, resolve }; };

describe('standard output as a WritableStream', () => {
  let h: NodeHost, got: string[], writing: ReturnType<typeof deferred>, release: () => void;
  beforeEach(() => {
    got = [];
    writing = deferred();
    const stdout = new WritableStream<Uint8Array>({ write(chunk) { got.push(new TextDecoder().decode(chunk)); writing.resolve(); return new Promise<void>((resolve) => { release = resolve; }); } });
    h = nodeHost({ stdout });
  });
  afterEach(() => { h.dispose(); });

  test('the stream gets its own copy of a write: the layer reuses its buffer after the call', async () => {
    const one = bytes('one');
    expect(h.write(1, one)).toBe(3);
    one.fill(0);
    await writing.promise;
    expect(got).toEqual(['one']);
  });
  test('a write answers "not now" while the queue of the stream is full', async () => {
    h.write(1, bytes('one'));
    await writing.promise;
    expect(h.poll!(1, 4) & 4).toBe(0);
    expect(h.write(1, bytes('two'))).toBe(-EAGAIN);
  });
  test('it says when the stream has room again, and then the write is taken', async () => {
    h.write(1, bytes('one'));
    await writing.promise;
    const woken = h.wait!(null, never);
    release();
    await woken;
    expect(h.poll!(1, 4) & 4).toBe(4);
    writing = deferred();
    expect(h.write(1, bytes('two'))).toBe(3);
    await writing.promise;
    expect(got).toEqual(['one', 'two']);
  });
});

describe('a stream given as a standard stream', () => {
  let cancelled: boolean, closed: boolean, aborted: boolean, stdin: ReadableStream, stdout: WritableStream, h: NodeHost;
  beforeEach(() => {
    cancelled = closed = aborted = false;
    stdin = new ReadableStream({ cancel() { cancelled = true; } });
    stdout = new WritableStream({ close() { closed = true; }, abort() { aborted = true; } });
    h = nodeHost({ stdin, stdout });
    h.read(0, new Uint8Array(1));   // a read is pending on the stream
    h.write(1, bytes('x'));
    h.close(0);
    h.dispose();
  });

  test('is the embedder\'s again once the guest closed the descriptor or the host was disposed', () => {
    expect([stdin.locked, stdout.locked]).toEqual([false, false]);
  });
  test('is never cancelled, closed or aborted by the host', async () => {
    await new Promise((resolve) => setImmediate(resolve));   // what the host would do after dispose, if it did
    expect({ cancelled, closed, aborted }).toEqual({ cancelled: false, closed: false, aborted: false });
  });
});

test('a stream of standard output that fails is EPIPE for the guest', async () => {
  const stdout = new WritableStream({ write() { throw new Error('the sink failed'); } });
  const h = nodeHost({ stdout });
  expect(h.write(1, bytes('abc'))).toBe(3);
  while (!(h.poll!(1, 4) & 8)) await h.wait!(null, never);
  expect(h.write(1, bytes('abc'))).toBe(-EPIPE);
  h.dispose();
});

describe('standard output as a descriptor of this process whose pipe is full', () => {
  const scratch = useScratch();
  let h: NodeHost, reader: number, writer: number, chunk: Buffer;
  beforeEach(() => {
    const fifo = path.join(scratch.dir, 'pipe');
    execFileSync('mkfifo', [fifo]);
    reader = fs.openSync(fifo, fs.constants.O_RDONLY | fs.constants.O_NONBLOCK);
    writer = fs.openSync(fifo, fs.constants.O_WRONLY | fs.constants.O_NONBLOCK);
    chunk = Buffer.alloc(4096);
    for (let filled = 0; filled < 1 << 22; filled += 4096) {
      try { fs.writeSync(writer, chunk); } catch (e) { if ((e as NodeJS.ErrnoException).code === 'EAGAIN') break; throw e; }
    }
    h = nodeHost({ stdout: writer });
  });
  afterEach(() => { fs.closeSync(reader); fs.closeSync(writer); });

  test('a write answers "not now", and does not spin', () => { expect(h.write(1, Buffer.from('x'))).toBe(-EAGAIN); });
  test('it writes again once the reader has taken bytes', () => {
    fs.readSync(reader, chunk);
    expect(h.write(1, Buffer.from('x'))).toBe(1);
  });
});

describe('a standard stream that is none of the forms of the Node host', () => {
  test.each([
    ['a Node stream as stdin', () => nodeHost({ stdin: new PassThrough() as never })],
    ['a Node stream as stdout', () => nodeHost({ stdout: new PassThrough() as never })],
    ['an array of bytes as stderr', () => nodeHost({ stderr: new Uint8Array(1) as never })],
  ])('%s is refused with a TypeError, instead of failing in the guest\'s calls', (_, make) => { expect(make).toThrow(TypeError); });
});

// What the guest's fstat of a standard stream says it is. A program that sizes up its output by it (libuv, so Node, does) writes to a "FIFO" or a "file" and
// to nothing it does not know: the pipes of child_process.spawn are sockets here, and a guest does not hold a socket of this host.
describe('standard output as a socket of this process', () => {
  const scratch = useScratch();
  const S_IFMT = 0o170000, S_IFIFO = 0o010000;
  let server: net.Server, client: net.Socket, h: NodeHost;
  beforeEach(async () => {
    const at = path.join(scratch.dir, 'socket');
    server = net.createServer();
    await new Promise<void>((resolve) => server.listen(at, resolve));
    client = await new Promise<net.Socket>((resolve) => { const c = net.connect(at, () => resolve(c)); });
    // Node has no public API that gives the fd of a socket.
    const fd = (client as unknown as { _handle: { fd: number } })._handle.fd;
    expect(fs.fstatSync(fd).isSocket()).toBe(true);
    h = nodeHost({ stdout: fd });
  });
  afterEach(() => { h.dispose(); client.destroy(); server.close(); });

  test('is a FIFO to the guest, as the other streams of the host are, and not a socket it could ask for a name', () => {
    const out = new Uint8Array(64);
    expect(h.fstat(1, out)).toBe(0);
    expect(new DataView(out.buffer).getUint32(40, true) & S_IFMT).toBe(S_IFIFO);
  });
});
