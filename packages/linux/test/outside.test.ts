// Connections to the world outside the run through the Node host (include/armuser/host.h, "Streams"): a guest connects to 192.0.2.1, an address of a
// network reserved for documentation, which the test lists in the tcp option of the host with servers it starts on the loopback interface of this
// machine. tests/e2e/linux/stream.c is the client: what it prints through the host is what it printed on a Linux kernel with its peer on the kernel's
// loopback. unixstream.c is the same for a local socket that the embedder serves with a function, on both hosts.
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { buildProgram, kernelOutput } from '../../../tests/support/linux_programs.ts';
import { close, listen, refusedPort } from '../../../tests/support/net.ts';
import { shippedModule } from './module.ts';
import { transcript } from './transcript.ts';

const ADDRESS = '192.0.2.1';
const encoder = new TextEncoder(), decoder = new TextDecoder();

let module: WebAssembly.Module, work: string;
beforeAll(async () => {
  module = await shippedModule();
  work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-outside-'));
});
afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

describe('the tcp routes of the Node host', () => {
  const servers: net.Server[] = [];
  let client: Buffer, routes: { address: string; port: number; to: { host: string; port: number } }[];

  beforeAll(async () => {
    client = buildProgram('stream', path.join(work, 'stream'));
    // The peer of stream.c: an exchange, two resets after the first byte, and a client that is read to its end.
    let connection = 0;
    const script = net.createServer({ allowHalfOpen: true }, (socket) => {
      const turn = connection++ % 4;
      socket.on('error', () => {});
      if (turn === 0) {
        socket.on('data', (bytes) => { if (bytes.toString() === 'ping') socket.write('pong'); });
        socket.on('end', () => socket.end('bye'));
      } else if (turn < 3) {
        socket.on('data', () => socket.resetAndDestroy());
      } else {
        socket.on('data', () => {});
        socket.on('end', () => socket.end());
      }
    });
    const echo = net.createServer((socket) => {
      socket.setNoDelay(true);
      socket.on('error', () => {});
      socket.on('data', (bytes) => socket.write(bytes));
    });
    const refused = await refusedPort();
    servers.push(script, echo);
    const [scriptPort, echoPort] = await Promise.all(servers.map(listen)) as [number, number];
    const to = (port: number) => ({ host: '127.0.0.1', port });
    routes = [{ address: ADDRESS, port: 7001, to: to(refused) }, { address: ADDRESS, port: 7002, to: to(scriptPort) }, { address: ADDRESS, port: 7003, to: to(echoPort) }];
  });
  afterAll(() => Promise.all(servers.map(close)));

  const guest = (host: Parameters<typeof transcript>[1], argv: string[]) => transcript(module, host, client, argv);

  test('a client sees of a peer outside the run what Linux shows it of a peer on the loopback', async () => {
    await expect(guest((io) => nodeHost({ ...io, tcp: routes }), ['/bin/stream', 'outside'])).resolves.toBe(kernelOutput('stream'));
  });

  // Port 7002 of another address, and the address without its port: neither is in the list, though the servers listen.
  type MakeHost = Parameters<typeof transcript>[1];
  test.each<[string, (list: typeof routes) => MakeHost]>([
    ['no tcp option', () => (io) => nodeHost(io)],
    ['the routes of another address', (list) => (io) => nodeHost({ ...io, tcp: list.map((route) => ({ ...route, address: '192.0.2.2' })) })],
    ['one route of a port the guest does not connect to', (list) => (io) => nodeHost({ ...io, tcp: [list[2]!] })],
    ['the memory host', () => (io) => memoryHost(io)],
  ])('a destination the embedder did not list is out of reach with %s', async (_, make) => {
    const text = await guest(make(routes), ['/bin/stream', 'outside']);
    expect(text).toMatch(/\nconnect to a closed port = ENETUNREACH\nthe error it leaves = 0\nconnect to a closed port without waiting = ENETUNREACH\n/);
    expect(text).toMatch(/\nconnect = ENETUNREACH\n/);
  });

  test('a host object without the stream functions stops the run by name at the connect', async () => {
    const text = await guest((io) => ({ ...nodeHost(io), connect: undefined, connectStatus: undefined, shutdown: undefined }), ['/bin/stream', 'outside']);
    expect(text).toBe('stopped: unimplemented connect to an address outside the run\n');
  });

  test('a guest makes round trips of one byte with an echo server through the host', async () => {
    const trips = 100;
    await expect(guest((io) => nodeHost({ ...io, tcp: routes }), ['/bin/stream', 'echo', String(trips)])).resolves.toBe(`connect to the echo server = 0\nround trips = ${trips}\nexit 0\n`);
  });
});

// A handler is a function of the bytes the guest writes (null at the end of its writing) and of an object that belongs to the connection, and it answers
// bytes. Both hosts take a function from the path to a Connection ({ readable, writable }), which connectionOf makes of a handler.
type Handler = (bytes: Uint8Array | null, state: { pinged?: boolean }) => Uint8Array | null | Promise<Uint8Array | null>;
function connectionOf(handler: Handler) {
  const state = {};
  let out!: ReadableStreamDefaultController<Uint8Array>;
  const readable = new ReadableStream<Uint8Array>({ start(controller) { out = controller; } });
  const reset = (e: unknown): never => { out.error(new Error('reset')); throw e; };
  const writable = new WritableStream<Uint8Array>({
    async write(chunk) {
      const answer = await Promise.resolve().then(() => handler(Uint8Array.from(chunk), state)).catch(reset);
      if (answer) out.enqueue(Uint8Array.from(answer));
    },
    async close() {
      const answer = await Promise.resolve().then(() => handler(null, state)).catch(reset);
      if (answer) out.enqueue(Uint8Array.from(answer));
      out.close();
    },
  });
  return { readable, writable };
}
const served = (handlers: Record<string, Handler>) => Object.fromEntries(Object.entries(handlers).map(([at, h]) => [at, () => connectionOf(h)]));
// The peer of unixstream.c: "ping" is answered with "pong", the end of the writing with "bye", and a byte "x" resets the connection.
const script: Handler = (bytes, connection) => {
  if (bytes === null) return connection.pinged ? encoder.encode('bye') : null;
  if (decoder.decode(bytes) === 'x') throw new Error('reset');
  if (decoder.decode(bytes) === 'ping') connection.pinged = true;
  return connection.pinged ? encoder.encode('pong') : null;
};

describe.each([
  ['Node', (io: Parameters<typeof nodeHost>[0], handlers: Record<string, Handler>) => nodeHost({ ...io, unixSockets: served(handlers) })],
  ['memory', (io: Parameters<typeof memoryHost>[0], handlers: Record<string, Handler>) => memoryHost({ ...io, unixSockets: served(handlers) })],
])('the unixSockets of the %s host', (_, host) => {
  let unixstream: Buffer;
  beforeAll(() => { unixstream = buildProgram('unixstream', path.join(work, 'unixstream')); });

  test('a client sees of a local socket the embedder serves what Linux shows it of a peer on a local socket', async () => {
    await expect(transcript(module, (io) => host(io, { '/work/svc': script }), unixstream, ['/bin/unixstream', 'outside'])).resolves.toBe(kernelOutput('unixstream'));
  });

  test('a host that serves no path answers a connect as a kernel does for a path with no file', async () => {
    const text = await transcript(module, (io) => host(io, {}), unixstream, ['/bin/unixstream', 'outside']);
    expect(text).toMatch(/^connect to a path nobody serves = ENOENT\nconnect to a path in a directory that is missing = ENOENT\n/);
    expect(text).toMatch(/\nconnect = ENOENT\n/);
    expect(text).toMatch(/\nconnect to a peer that resets = ENOENT\n/);
    expect(text).toMatch(/\nconnect without waiting = ENOENT\n/);
  });
});
