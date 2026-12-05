// Programs that resolve a name through the name server of /etc/resolv.conf, on the Node host of @armuser/linux: the nslookup of the pinned static busybox, and
// the getaddrinfo of glibc in the busybox of the pinned Debian packages. The name server is a small DNS server that the test starts on this machine, and
// the guest reaches it at 192.0.2.53, an address of a network reserved for documentation, which the host lists in its udp and tcp options.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { run } from '@armuser/linux';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
import { PEER, RESOLVER, startDns } from '../../../tests/support/dns.ts';
import { ending } from '../../../tests/support/hosts.ts';
import { capitalsServer, close, listen } from '../../../tests/support/net.ts';
import { BUSYBOX_STATIC, pinned } from '../../../tests/support/pinned.ts';

const repo = path.join(import.meta.dirname, '..', '..', '..');
type NodeHostOptions = NonNullable<Parameters<typeof nodeHost>[0]>;
const to = (port: number) => ({ host: '127.0.0.1', port });

let work: string, dns: Awaited<ReturnType<typeof startDns>>, capitals: net.Server, routes: Pick<NodeHostOptions, 'udp' | 'tcp'>;
beforeAll(async () => {
  work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-resolve-programs-'));
  dns = await startDns();
  capitals = capitalsServer();
  const capitalsPort = await listen(capitals);
  routes = { udp: [{ address: RESOLVER, port: 53, to: to(dns.udpPort) }], tcp: [{ address: RESOLVER, port: 53, to: to(dns.tcpPort) }, { address: PEER, port: 7004, to: to(capitalsPort) }] };
});
afterAll(async () => {
  await Promise.all([dns.stop(), close(capitals)]);
  fs.rmSync(work, { recursive: true, force: true });
});

/** What the program printed and how it ended, with the host rooted at `root` (a directory with /etc/resolv.conf) or at no directory. */
async function guest(elf: Uint8Array, argv: string[], root?: string): Promise<string> {
  const out: Buffer[] = [];
  const sink = (chunk: Uint8Array) => { out.push(Buffer.from(chunk)); };
  const outcome = await run({ ...moduleOptions(), elf, argv, memoryBytes: 128 * 2 ** 20, host: nodeHost({ ...routes, root, stdin: new Uint8Array(0), stdout: sink, stderr: sink }) });
  return Buffer.concat(out).toString('latin1') + ending(outcome);
}

describe('nslookup of the static busybox', () => {
  let text: string;
  beforeAll(async () => {
    const root = path.join(work, 'busybox');
    fs.mkdirSync(path.join(root, 'etc'), { recursive: true });
    fs.writeFileSync(path.join(root, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\n`);
    execFileSync('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', work, 'bin/busybox.static'], { stdio: 'ignore' });
    text = await guest(fs.readFileSync(path.join(work, 'bin', 'busybox.static')), ['nslookup', 'db.example.test'], root);
  }, 120000);

  test('asks the name server of /etc/resolv.conf', () => {
    expect(text).toMatch(new RegExp(`Server:\\s+${RESOLVER.replaceAll('.', '\\.')}\\n`));
  });
  test('prints the address of the first family', () => {
    expect(text).toMatch(new RegExp(`Name:\\s+db\\.example\\.test\\nAddress: ${PEER.replaceAll('.', '\\.')}\\n`));
  });
  test('prints the address of the second family', () => {
    expect(text).toMatch(/Name:\s+db\.example\.test\nAddress: 2001:db8::1\n/);
  });
  test('exits normally', () => {
    expect(text).toMatch(/\nexit 0\n$/);
  });
});

// A .deb is an ar archive: the magic, then members of a 60-byte header (name, ..., size in decimal at 48) and their bytes, padded to even length.
// The files are in the member data.tar.*, which tar reads whatever its compression.
function unpackDeb(deb: string, into: string) {
  const b = fs.readFileSync(deb);
  expect(b.subarray(0, 8).toString('latin1')).toBe('!<arch>\n');
  for (let at = 8; at + 60 <= b.length;) {
    const name = b.subarray(at, at + 16).toString('latin1').trim(), size = Number(b.subarray(at + 48, at + 58).toString('latin1'));
    if (name.startsWith('data.tar')) {
      const data = path.join(path.dirname(into), name);
      fs.writeFileSync(data, b.subarray(at + 60, at + 60 + size));
      execFileSync('tar', ['-xf', data, '-C', into], { stdio: 'ignore' });
      return;
    }
    at += 60 + size + (size % 2);
  }
  throw new Error(`no data.tar in ${deb}`);
}

// glibc asks for the errors of the path on its datagram socket (IP_RECVERR), connects it, sends its two queries in one call and asks for the length of each
// answer before it receives it. With more than one address it then asks the kernel for the addresses of the machine over a netlink socket, to sort them: the
// layer answers with its one interface, the loopback interface.
describe('getaddrinfo of glibc in the busybox of the Debian packages', () => {
  let glibc: string, elf: Buffer;
  beforeAll(() => {
    glibc = path.join(work, 'glibc');
    fs.mkdirSync(path.join(glibc, 'etc'), { recursive: true });
    for (const name of fs.readdirSync(path.join(repo, 'build', 'ext')).filter((n) => /^debian-.*\.deb$/.test(n)).sort()) unpackDeb(pinned(name), glibc);
    // A merged /usr, as Debian has it.
    fs.rmSync(path.join(glibc, 'bin'), { recursive: true, force: true });
    fs.symlinkSync('usr/bin', path.join(glibc, 'bin'));
    fs.symlinkSync('usr/lib', path.join(glibc, 'lib'));
    fs.writeFileSync(path.join(glibc, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\n`);
    elf = fs.readFileSync(path.join(glibc, 'usr', 'bin', 'busybox'));
  });

  test.each([
    ['a name with one address', 'four.example.test'],
    ['a name with several addresses, which it sorts over a netlink socket', 'db.example.test'],
  ])('resolves %s and nc connects by name', async (_, name) => {
    await expect(guest(elf, ['busybox', 'sh', '-c', `echo by glibc | busybox nc ${name} 7004`], glibc)).resolves.toBe('BY GLIBC\nexit 0\n');
  }, 120000);
});
