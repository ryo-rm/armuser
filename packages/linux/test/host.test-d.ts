// What an embedder writes against the hosts: the memory host and its files, the Node host and its connections, a host written by hand, and the errors of the library.
import { describe, expectTypeOf, test } from 'vitest';
import { ArmuserError, HostError, type ArmuserErrorCode, type DriveHooks, type Host, type StartOptions } from '@armuser/linux';
import { MemoryFs, memoryHost, HostError as MemoryHostError } from '@armuser/linux/host-memory';
import { coreOptions, errnoOf, moduleOptions, nodeHost, type NodeHost } from '@armuser/linux/host-node';
import { loadCore, type Core } from '@armuser/core';
import { withDevices } from '@armuser/linux/devices';

declare const host: Host;
declare const options: StartOptions;
type Connection = { readable: ReadableStream<Uint8Array>; writable: WritableStream<Uint8Array> };
const connection = (): Connection => ({ readable: new ReadableStream<Uint8Array>(), writable: new WritableStream<Uint8Array>() });

describe('the memory host', () => {
  test('is a host over files in memory, which the embedder adds and fills', () => {
    const fs = new MemoryFs();
    fs.add('/hello', 'file', { bytes: new Uint8Array([104, 105]), mode: 0o644 });
    fs.add('/later', 'file', { later: 5, mode: 0o644 });
    fs.fill('/later', new Uint8Array(5));
    expectTypeOf(memoryHost({ fs, stdout: (chunk) => void chunk.length })).toExtend<Host>();
  });

  test('takes a standard output and error that are functions, and no stream: a pipe is for spawn', () => {
    expectTypeOf<NonNullable<Parameters<typeof memoryHost>[0]>['stdout']>().toEqualTypeOf<((chunk: Uint8Array) => void) | undefined>();
    expectTypeOf<NonNullable<Parameters<typeof memoryHost>[0]>['stderr']>().toEqualTypeOf<((chunk: Uint8Array) => void) | undefined>();
  });

  test('takes the stdin as a stream, and says how long to wait for it', async () => {
    const fed = memoryHost({ stdin: new ReadableStream<Uint8Array>(), sleep: false });
    expectTypeOf(fed.wait).toBeFunction();
    await fed.wait(null, new AbortController().signal);
  });

  test('answers a datagram and a connection to a socket by a function of the embedder', () => {
    expectTypeOf(memoryHost({ udp: (datagram) => datagram.bytes, unixSockets: { '/run/a.sock': () => connection() }, fetchedFilesBytes: 1 << 20 })).toExtend<Host>();
  });
});

describe('the Node host', () => {
  test('is a host with the hooks that drive awaits', () => {
    expectTypeOf(nodeHost({ root: '/', stdin: new Uint8Array(0), stdout: 1, stderr: (chunk) => void chunk.length })).toExtend<Host>();
    expectTypeOf(nodeHost({ root: '/' })).toExtend<DriveHooks>();
    expectTypeOf(nodeHost()).toEqualTypeOf<NodeHost>();
  });

  test('routes connections to the machine of the embedder and to functions', () => {
    expectTypeOf(nodeHost({
      stdin: new ReadableStream<Uint8Array>(), stdout: new WritableStream<Uint8Array>(), stderr: new WritableStream<Uint8Array>(),
      tcp: [{ address: '192.0.2.1', port: 80, to: { host: '127.0.0.1' } }], udp: [{ address: '192.0.2.1' }],
      unixSockets: { '/run/a.sock': (path: string) => (path.length > 0 ? connection() : connection()), '/run/b.sock': { path: '/tmp/b.sock' } },
    })).toExtend<Host>();
  });

  test('gives the options of the module it ships, and of the core for loadCore', () => {
    expectTypeOf(moduleOptions('armuser_linux.wasm')).toHaveProperty('module');
    expectTypeOf(errnoOf(() => 0)).toEqualTypeOf<number>();
    expectTypeOf(loadCore(coreOptions())).resolves.toEqualTypeOf<Core>();
  });
});

describe('a host written by hand', () => {
  test('is the host table with a function of the embedder in place of one', () => {
    const own: Host = { ...host, clock: (id: number): bigint => BigInt(id), read: (fd: number, buf: Uint8Array): number => (fd >= 0 ? buf.length : -9) };
    expectTypeOf(own).toEqualTypeOf<Host>();
  });

  test('takes the hooks that drive awaits beside the table', () => {
    const waiting: StartOptions = { ...options, host: { ...host, wait: async (ns: number | null, signal: AbortSignal): Promise<void> => void [ns, signal.aborted] } };
    expectTypeOf(waiting.host).toExtend<DriveHooks>();
  });

  test('does not take a function that returns a string for one that returns a number', () => {
    // @ts-expect-error a host function that returns a string is not a host
    const bad: Host = { ...host, close: () => 'x' };
    void bad;
  });
});

describe('the errors', () => {
  test('a host failure of either host is an ArmuserError', () => {
    expectTypeOf<HostError>().toExtend<ArmuserError>();
    expectTypeOf<MemoryHostError>().toEqualTypeOf<HostError>();
  });

  test('carries a code that is a string of an open set', () => {
    expectTypeOf(new ArmuserError('ERR_ARMUSER_FORMAT', 'x').code).toEqualTypeOf<ArmuserErrorCode | (string & {})>();
    expectTypeOf(new ArmuserError('ERR_ARMUSER_STATE', 'a second drive').name).toBeString();
  });
});

test('supports synchronous disposal', () => {
  expectTypeOf<ReturnType<typeof nodeHost>>().toExtend<Disposable>();
});

describe('withDevices', () => {
  test('is the type of the host it wraps', () => {
    const wrapped = withDevices(memoryHost(), {});
    expectTypeOf(wrapped).toEqualTypeOf<ReturnType<typeof memoryHost>>();
    expectTypeOf(wrapped.wait).toBeFunction();
  });
});
