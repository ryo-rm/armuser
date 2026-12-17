// Datagrams to the world outside the run, and the names they resolve (include/armuser/host.h, "Datagrams").
// tests/e2e/linux/datagram.c sends to 192.0.2.1, an address of a network reserved for documentation, which the test lists in the udp option of the Node host
// with a peer it starts on the loopback interface of this machine: what the program prints through the host is what it printed on a Linux kernel with its
// peer on the kernel's loopback.
// Then names: the guest's /etc/resolv.conf names 192.0.2.53, where the test puts a small DNS server that answers A and AAAA queries from a table, over
// datagrams and over a stream for an answer that does not fit a datagram. tests/e2e/guest/resolve.c, linked against the pinned musl, resolves through it
// and then connects by name through the streams of the host. The last tests have no socket at all: the memory host answers each datagram from the same
// table, as a worker would with DNS over HTTPS.
import dgram from 'node:dgram';
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { built } from '../../../tests/support/built.ts';
import { NAMES, PEER, RESOLVER, answerOf, startDns } from '../../../tests/support/dns.ts';
import { buildProgram, kernelOutput } from '../../../tests/support/linux_programs.ts';
import { bind, capitalsServer, close, listen } from '../../../tests/support/net.ts';
import { MUSL, MUSL_DEV, pinned } from '../../../tests/support/pinned.ts';
import { transcript } from './transcript.ts';

const repo = fileURLToPath(new URL('../../..', import.meta.url));
type Route = { address: string; port: number; to: { host: string; port: number } };
const to = (port: number) => ({ host: '127.0.0.1', port });

const test = base.extend('unpack', ({ runChild }) => (name: string, into: string) => runChild('tar', ['-xzf', pinned(name), '-C', into, '--exclude', '.*']));
const addressLines = (text: string) => text.split('\n').filter((l) => l.startsWith('address ')).sort();

describe('datagrams through the Node host', () => {
  const routesTest = test
    .extend('client', ({ tempDir, runChild }) => buildProgram('datagram', path.join(tempDir, 'datagram'), runChild))
    .extend('routes', async ({}, { onCleanup }) => {
      const closing: (net.Server | dgram.Socket)[] = [];
      onCleanup(async () => { await Promise.all(closing.map(close)); });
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
      const udp = [{ address: PEER, port: 7053, to: to(peerPort) }];
      const tcp = [{ address: PEER, port: 7054, to: to(framedPort) }];
      return { udp, tcp };
    });

  routesTest('a program sees of a peer outside the run what Linux shows it of a peer on the loopback', async ({ module, client, routes: { udp, tcp } }) => {
    await expect(transcript(module, (io) => nodeHost({ ...io, udp, tcp }), client, ['/bin/datagram', 'outside'])).resolves.toBe(kernelOutput('datagram'));
  });

  routesTest('a host object without the datagram functions stops the run by name at the first datagram', async ({ module, client }) => {
    const text = await transcript(module, (io) => ({ ...nodeHost(io), openDatagram: undefined, sendto: undefined, recvfrom: undefined }), client, ['/bin/datagram', 'outside']);
    expect(text).toMatch(/\nsend more than a datagram holds = EMSGSIZE\nstopped: unimplemented sendto of a datagram to an address outside the run\n$/);
  });
});

describe('the resolver of musl through a name server outside the run', () => {
  // Builds tests/e2e/guest/resolve.c against the musl of the pinned packages, as a program with an interpreter.
  const resolverTest = test
    .extend('resolver', async ({ unpack, runChild, tempDir }) => {
      const outDir = path.join(tempDir, 'resolve');
      const bin = built('llvm-bin'), sysroot = path.join(outDir, 'sysroot');
      fs.mkdirSync(sysroot, { recursive: true });
      for (const name of [MUSL, MUSL_DEV]) await unpack(name, sysroot);
      const resource = (await runChild(path.join(bin, 'clang'), ['--print-resource-dir'])).stdout.trim();
      const lib = path.join(sysroot, 'usr', 'lib');
      await runChild(path.join(bin, 'clang'), ['--target=aarch64-linux-musl', `--sysroot=${sysroot}`, '-nostdinc', '-isystem', path.join(resource, 'include'), '-isystem', path.join(sysroot, 'usr', 'include'), '-O1', '-fPIE',
        '-Wall', '-Wextra', '-Werror', '-c', path.join(repo, 'tests', 'e2e', 'guest', 'resolve.c'), '-o', path.join(outDir, 'resolve.o')]);
      await runChild(path.join(bin, 'lld'), ['-flavor', 'gnu', '--build-id=none', '-pie', '--dynamic-linker', '/lib/ld-musl-aarch64.so.1', '-o', path.join(outDir, 'resolve'), path.join(lib, 'Scrt1.o'), path.join(lib, 'crti.o'),
        path.join(outDir, 'resolve.o'), `-L${path.join(sysroot, 'lib')}`, '-l:libc.musl-aarch64.so.1', path.join(lib, 'crtn.o')]);
      return fs.readFileSync(path.join(outDir, 'resolve'));
    })
    .extend('root', async ({ tempDir: work, unpack }) => {
      const root = path.join(work, 'root');
      for (const d of ['tmp', 'etc', 'work']) fs.mkdirSync(path.join(root, d), { recursive: true });
      await unpack(MUSL, root);
      fs.writeFileSync(path.join(root, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\n`);
      return root;
    })
    .extend('dnsServer', async ({}, { onCleanup }) => {
      const asked: string[] = [];
      const dns = await startDns(asked);
      onCleanup(() => dns.stop());
      return { dns, asked };
    })
    .extend('nameServer', async ({ dnsServer: { dns, asked } }, { onCleanup }) => {
      const capitals = capitalsServer();
      onCleanup(() => close(capitals));
      const capitalsPort = await listen(capitals);
      const udp = [{ address: RESOLVER, port: 53, to: to(dns.udpPort) }];
      const tcp = [{ address: RESOLVER, port: 53, to: to(dns.tcpPort) }, { address: PEER, port: 7004, to: to(capitalsPort) }];
      return { asked, udp, tcp };
    })
    .extend('resolve', ({ module, resolver }) => (host: Parameters<typeof transcript>[1], name: string) => transcript(module, host, resolver, ['/work/resolve', name, '7004']))
    .extend('served', ({ root, nameServer: { udp, tcp } }) => (io: Parameters<Parameters<typeof transcript>[1]>[0]) => nodeHost({ ...io, root, udp, tcp }));

  resolverTest('resolves a name of one family and the program connects by name', async ({ resolve, served }) => {
    await expect(resolve(served, 'four.example.test')).resolves.toBe(`address ${PEER}\nanswer HELLO BY NAME\nexit 0\n`);
  });

  // The address of the family nobody serves is tried and found out of reach, as on a machine without a route for it.
  resolverTest('resolves a name of both families and the program connects to the one that is reachable', async ({ resolve, served }) => {
    const text = await resolve(served, 'db.example.test');
    expect(addressLines(text)).toEqual([`address ${PEER}`, 'address 2001:db8::1']);
    expect(text).toMatch(/\nanswer HELLO BY NAME\nexit 0\n$/);
  });

  resolverTest('fails with "Name does not resolve" for a name the server does not know', async ({ resolve, served }) => {
    await expect(resolve(served, 'nowhere.example.test')).resolves.toBe('getaddrinfo: Name does not resolve\nexit 1\n');
  });

  resolverTest('takes an answer that does not fit a datagram over a stream', async ({ resolve, served, nameServer: { asked } }) => {
    const text = await resolve(served, 'many.example.test');
    expect(addressLines(text).map((l) => l.slice(8))).toEqual([...NAMES['many.example.test']!.A].sort());
    expect(asked).toContain('datagram');
    expect(asked).toContain('stream');
  });

  // The resolver waits its own timeout of one second for each name server that does not answer.
  describe('with a name server the embedder did not list', () => {
    const quickTest = resolverTest.extend('quick', ({ tempDir: work, root }) => {
      const quick = path.join(work, 'quick');
      fs.mkdirSync(path.join(quick, 'etc'), { recursive: true });
      fs.mkdirSync(path.join(quick, 'lib'));
      fs.copyFileSync(path.join(root, 'lib', 'ld-musl-aarch64.so.1'), path.join(quick, 'lib', 'ld-musl-aarch64.so.1'));
      fs.writeFileSync(path.join(quick, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\noptions timeout:1 attempts:1\n`);
      return quick;
    });

    quickTest.for<[string, (udp: Route[]) => Route[] | undefined]>([
      ['no udp option', () => undefined],
      ['a udp route of another address', (udp) => [{ address: '192.0.2.54', port: 53, to: udp[0]!.to }]],
    ])('the name does not resolve with %s', async ([_, routes], { resolve, quick, nameServer: { udp } }) => {
      const text = await resolve((io) => nodeHost({ ...io, root: quick, udp: routes(udp) }), 'four.example.test');
      expect(text).toBe('getaddrinfo: Try again\nexit 1\n');
    });
  });

  // An embedder without datagrams (a worker): the datagram it is handed is a DNS message, which it answers itself. Here from the table, at once and after a
  // turn of the event loop, as the response of a request would come; with DNS over HTTPS the function is one fetch whose body is the datagram and whose
  // response body is the answer.
  describe('on the memory host', () => {
    const queriesTest = resolverTest
      .extend('queries', () => [] as number[])
      .extend('files', ({ root }) => () => {
        const mem = new MemoryFs();
        for (const d of ['/etc', '/lib', '/work']) mem.add(d, 'dir');
        mem.add('/etc/resolv.conf', 'file', { bytes: new TextEncoder().encode(`nameserver ${RESOLVER}\n`) });
        mem.add('/lib/ld-musl-aarch64.so.1', 'file', { bytes: new Uint8Array(fs.readFileSync(path.join(root, 'lib', 'ld-musl-aarch64.so.1'))), mode: 0o755 });
        return mem;
      })
      .extend('table', ({ queries }) => ({ address, port, bytes }: { address: Uint8Array; port: number; bytes: Uint8Array }) => {
        if (port !== 53 || address.subarray(12).join('.') !== RESOLVER) return undefined;
        queries.push(bytes.length);
        return new Uint8Array(answerOf(bytes));
      })
      .extend('afterATurn', ({ table }) => (query: Parameters<typeof table>[0]) => {
        const answer = table(query);
        return answer && new Promise<Uint8Array>((resolveAnswer) => setTimeout(() => resolveAnswer(answer), 2));
      });

    // This host has no streams: the names resolve, and the connections find the network out of reach.
    queriesTest.for(['at once', 'after a turn of the event loop'])('resolves a name from a table that answers %s, one query for each family', async (when, { table, afterATurn, resolve, files, queries }) => {
      const udpFunction = when === 'at once' ? table : afterATurn;
      const text = await resolve((io) => memoryHost({ ...io, fs: files(), udp: udpFunction }), 'db.example.test');
      expect(addressLines(text)).toEqual([`address ${PEER}`, 'address 2001:db8::1']);
      expect(text).toMatch(/connect to 192\.0\.2\.1: Network unreachable\n/);
      expect(queries).toHaveLength(2);
    });

    queriesTest('does not resolve a name without a udp function', async ({ resolve, files }) => {
      await expect(resolve((io) => memoryHost({ ...io, fs: files() }), 'db.example.test')).resolves.toBe('getaddrinfo: Try again\nexit 1\n');
    });
  });
});
