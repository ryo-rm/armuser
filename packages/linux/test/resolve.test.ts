// Datagrams to the world outside the run, and the names they resolve (include/armuser/host.h, "Datagrams").
// tests/e2e/linux/datagram.c sends to 192.0.2.1, an address of a network reserved for documentation, which the test lists in the udp option of the Node host
// with a peer it starts on the loopback interface of this machine: what the program prints through the host is what it printed on a Linux kernel with its
// peer on the kernel's loopback.
// Then names: the guest's /etc/resolv.conf names 192.0.2.53, where the test puts a small DNS server that answers A and AAAA queries from a table, over
// datagrams and over a stream for an answer that does not fit a datagram. tests/e2e/guest/resolve.c, linked against the pinned musl, resolves through it
// and then connects by name through the streams of the host. The last tests have no socket at all: the memory host answers each datagram from the same
// table, as a worker would with DNS over HTTPS.
import { execFileSync, spawnSync } from 'node:child_process';
import dgram from 'node:dgram';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, beforeAll, beforeEach, describe, expect, test } from 'vitest';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { built } from '../../../tests/support/built.ts';
import { NAMES, PEER, RESOLVER, answerOf, startDns } from '../../../tests/support/dns.ts';
import { buildProgram, kernelOutput } from '../../../tests/support/linux_programs.ts';
import { bind, capitalsServer, close, listen } from '../../../tests/support/net.ts';
import { MUSL, MUSL_DEV, pinned } from '../../../tests/support/pinned.ts';
import { shippedModule } from './module.ts';
import { transcript } from './transcript.ts';

const repo = fileURLToPath(new URL('../../..', import.meta.url));
type Route = { address: string; port: number; to: { host: string; port: number } };
const to = (port: number) => ({ host: '127.0.0.1', port });
const unpack = (name: string, into: string) => execFileSync('tar', ['-xzf', pinned(name), '-C', into, '--exclude', '.*'], { stdio: 'ignore' });
const addressLines = (text: string) => text.split('\n').filter((l) => l.startsWith('address ')).sort();

let module: WebAssembly.Module, work: string;
beforeAll(async () => {
  module = await shippedModule();
  work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-resolve-'));
});
afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

describe('datagrams through the Node host', () => {
  const closing: (net.Server | dgram.Socket)[] = [];
  let client: Buffer, udp: Route[], tcp: Route[];

  beforeAll(async () => {
    client = buildProgram('datagram', path.join(work, 'datagram'));
    // The peer of datagram.c, as its own child plays it.
    const peer = dgram.createSocket('udp4'), other = dgram.createSocket('udp4');
    peer.on('message', (bytes, from) => {
      const text = bytes.toString('latin1'), where = [from.port, from.address] as const;
      if (text === 'two') {
        peer.send('first', ...where);
        peer.send('second', ...where);
      } else if (text === 'big') {
        peer.send(Buffer.alloc(300, 'b'), ...where);
      } else if (text === 'other') {
        other.send('stray', ...where, () => peer.send(`re:${text}`, ...where));
      } else {
        peer.send(`re:${text}`, ...where);
      }
    });
    // And the peer of its stream: a message of two bytes of length and that many bytes, answered in the same form with "re:" before it.
    const framed = net.createServer((socket) => {
      let got = Buffer.alloc(0);
      socket.on('error', () => {});
      socket.on('data', (bytes: Buffer) => {
        got = Buffer.concat([got, bytes]);
        if (got.length < 2 || got.length < 2 + got.readUInt16BE(0)) return;
        const body = Buffer.concat([Buffer.from('re:'), got.subarray(2, 2 + got.readUInt16BE(0))]);
        socket.write(Buffer.concat([Buffer.from([body.length >> 8, body.length & 255]), body]));
      });
    });
    closing.push(peer, other, framed);
    const [peerPort] = await Promise.all([peer, other].map(bind)) as [number, number];
    const framedPort = await listen(framed);
    udp = [{ address: PEER, port: 7053, to: to(peerPort) }];
    tcp = [{ address: PEER, port: 7054, to: to(framedPort) }];
  });
  afterAll(() => Promise.all(closing.map(close)));

  test('a program sees of a peer outside the run what Linux shows it of a peer on the loopback', async () => {
    await expect(transcript(module, (io) => nodeHost({ ...io, udp, tcp }), client, ['/bin/datagram', 'outside'])).resolves.toBe(kernelOutput('datagram'));
  });

  test('a host object without the datagram functions stops the run by name at the first datagram', async () => {
    const text = await transcript(module, (io) => ({ ...nodeHost(io), openDatagram: undefined, sendto: undefined, recvfrom: undefined }), client, ['/bin/datagram', 'outside']);
    expect(text).toMatch(/\nsend more than a datagram holds = EMSGSIZE\nstopped: unimplemented sendto of a datagram to an address outside the run\n$/);
  });
});

describe('the resolver of musl through a name server outside the run', () => {
  const closing: net.Server[] = [];
  const asked: string[] = [];
  let dns: Awaited<ReturnType<typeof startDns>>, resolver: Buffer, root: string, udp: Route[], tcp: Route[];

  // Builds tests/e2e/guest/resolve.c against the musl of the pinned packages, as a program with an interpreter.
  function buildResolve(outDir: string): Buffer {
    const bin = built('llvm-bin'), sysroot = path.join(outDir, 'sysroot');
    fs.mkdirSync(sysroot, { recursive: true });
    for (const name of [MUSL, MUSL_DEV]) unpack(name, sysroot);
    const tool = (name: string, args: string[]) => {
      const r = spawnSync(path.join(bin, name), args, { encoding: 'utf8' });
      if (r.status !== 0) throw new Error(`${name} failed for resolve: ${r.error ?? r.stderr}`);
      return r.stdout;
    };
    const resource = tool('clang', ['--print-resource-dir']).trim(), lib = path.join(sysroot, 'usr', 'lib');
    tool('clang', ['--target=aarch64-linux-musl', `--sysroot=${sysroot}`, '-nostdinc', '-isystem', path.join(resource, 'include'), '-isystem', path.join(sysroot, 'usr', 'include'), '-O1', '-fPIE',
      '-Wall', '-Wextra', '-Werror', '-c', path.join(repo, 'tests', 'e2e', 'guest', 'resolve.c'), '-o', path.join(outDir, 'resolve.o')]);
    tool('lld', ['-flavor', 'gnu', '--build-id=none', '-pie', '--dynamic-linker', '/lib/ld-musl-aarch64.so.1', '-o', path.join(outDir, 'resolve'), path.join(lib, 'Scrt1.o'), path.join(lib, 'crti.o'),
      path.join(outDir, 'resolve.o'), `-L${path.join(sysroot, 'lib')}`, '-l:libc.musl-aarch64.so.1', path.join(lib, 'crtn.o')]);
    return fs.readFileSync(path.join(outDir, 'resolve'));
  }

  beforeAll(async () => {
    resolver = buildResolve(path.join(work, 'resolve'));
    // The root of the guest: the C library and its interpreter, and the resolver configuration that names the name server.
    root = path.join(work, 'root');
    for (const d of ['tmp', 'etc', 'work']) fs.mkdirSync(path.join(root, d), { recursive: true });
    unpack(MUSL, root);
    fs.writeFileSync(path.join(root, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\n`);
    dns = await startDns(asked);
    const capitals = capitalsServer();
    closing.push(capitals);
    const capitalsPort = await listen(capitals);
    udp = [{ address: RESOLVER, port: 53, to: to(dns.udpPort) }];
    tcp = [{ address: RESOLVER, port: 53, to: to(dns.tcpPort) }, { address: PEER, port: 7004, to: to(capitalsPort) }];
  });
  afterAll(() => Promise.all([...closing.map(close), dns.stop()]));
  beforeEach(() => { asked.length = 0; });

  const resolve = (host: Parameters<typeof transcript>[1], name: string) => transcript(module, host, resolver, ['/work/resolve', name, '7004']);
  const served = (io: Parameters<Parameters<typeof transcript>[1]>[0]) => nodeHost({ ...io, root, udp, tcp });

  test('resolves a name of one family and the program connects by name', async () => {
    await expect(resolve(served, 'four.example.test')).resolves.toBe(`address ${PEER}\nanswer HELLO BY NAME\nexit 0\n`);
  });

  // The address of the family nobody serves is tried and found out of reach, as on a machine without a route for it.
  test('resolves a name of both families and the program connects to the one that is reachable', async () => {
    const text = await resolve(served, 'db.example.test');
    expect(addressLines(text)).toEqual([`address ${PEER}`, 'address 2001:db8::1']);
    expect(text).toMatch(/\nanswer HELLO BY NAME\nexit 0\n$/);
  });

  test('fails with "Name does not resolve" for a name the server does not know', async () => {
    await expect(resolve(served, 'nowhere.example.test')).resolves.toBe('getaddrinfo: Name does not resolve\nexit 1\n');
  });

  test('takes an answer that does not fit a datagram over a stream', async () => {
    const text = await resolve(served, 'many.example.test');
    expect(addressLines(text).map((l) => l.slice(8))).toEqual([...NAMES['many.example.test']!.A].sort());
    expect(asked).toContain('datagram');
    expect(asked).toContain('stream');
  });

  // The resolver waits its own timeout of one second for each name server that does not answer.
  describe('with a name server the embedder did not list', () => {
    let quick: string;
    beforeAll(() => {
      quick = path.join(work, 'quick');
      fs.mkdirSync(path.join(quick, 'etc'), { recursive: true });
      fs.mkdirSync(path.join(quick, 'lib'));
      fs.copyFileSync(path.join(root, 'lib', 'ld-musl-aarch64.so.1'), path.join(quick, 'lib', 'ld-musl-aarch64.so.1'));
      fs.writeFileSync(path.join(quick, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\noptions timeout:1 attempts:1\n`);
    });

    test.each<[string, () => Route[] | undefined]>([
      ['no udp option', () => undefined],
      ['a udp route of another address', () => [{ address: '192.0.2.54', port: 53, to: udp[0]!.to }]],
    ])('the name does not resolve with %s', async (_, routes) => {
      const text = await resolve((io) => nodeHost({ ...io, root: quick, udp: routes() }), 'four.example.test');
      expect(text).toBe('getaddrinfo: Try again\nexit 1\n');
    });
  });

  // An embedder without datagrams (a worker): the datagram it is handed is a DNS message, which it answers itself. Here from the table, at once and after a
  // turn of the event loop, as the response of a request would come; with DNS over HTTPS the function is one fetch whose body is the datagram and whose
  // response body is the answer.
  describe('on the memory host', () => {
    const files = () => {
      const mem = new MemoryFs();
      for (const d of ['/etc', '/lib', '/work']) mem.add(d, 'dir');
      mem.add('/etc/resolv.conf', 'file', { bytes: new TextEncoder().encode(`nameserver ${RESOLVER}\n`) });
      mem.add('/lib/ld-musl-aarch64.so.1', 'file', { bytes: new Uint8Array(fs.readFileSync(path.join(root, 'lib', 'ld-musl-aarch64.so.1'))), mode: 0o755 });
      return mem;
    };
    const queries: number[] = [];
    beforeEach(() => { queries.length = 0; });
    const table = ({ address, port, bytes }: { address: Uint8Array; port: number; bytes: Uint8Array }) => {
      if (port !== 53 || address.subarray(12).join('.') !== RESOLVER) return undefined;
      queries.push(bytes.length);
      return new Uint8Array(answerOf(bytes));
    };
    const afterATurn = (query: Parameters<typeof table>[0]) => {
      const answer = table(query);
      return answer && new Promise<Uint8Array>((resolveAnswer) => setTimeout(() => resolveAnswer(answer), 2));
    };

    // This host has no streams: the names resolve, and the connections find the network out of reach.
    test.each([['at once', table], ['after a turn of the event loop', afterATurn]])('resolves a name from a table that answers %s, one query for each family', async (_, udpFunction) => {
      const text = await resolve((io) => memoryHost({ ...io, fs: files(), udp: udpFunction }), 'db.example.test');
      expect(addressLines(text)).toEqual([`address ${PEER}`, 'address 2001:db8::1']);
      expect(text).toMatch(/connect to 192\.0\.2\.1: Network unreachable\n/);
      expect(queries).toHaveLength(2);
    });

    test('does not resolve a name without a udp function', async () => {
      await expect(resolve((io) => memoryHost({ ...io, fs: files() }), 'db.example.test')).resolves.toBe('getaddrinfo: Try again\nexit 1\n');
    });
  });
});
