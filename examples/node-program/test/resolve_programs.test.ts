// Programs that resolve a name through the name server of /etc/resolv.conf, on the Node host of @armuser/linux: the nslookup of the pinned static busybox, and
// the getaddrinfo of glibc in the busybox of the pinned Debian packages. The name server is a small DNS server that the test starts on this machine, and
// the guest reaches it at 192.0.2.53, an address of a network reserved for documentation, which the host lists in its udp and tcp options.
import { describe, expect } from 'vitest';
import { PEER, RESOLVER } from '../../../tests/support/dns.ts';
import { programTest as test } from './fixtures.ts';

describe('nslookup of the static busybox', { timeout: 120000 }, () => {
  test('asks the name server of /etc/resolv.conf', ({ nslookup: text }) => {
    expect(text).toMatch(new RegExp(`Server:\\s+${RESOLVER.replaceAll('.', '\\.')}\\n`));
  });
  test('prints the address of the first family', ({ nslookup: text }) => {
    expect(text).toMatch(new RegExp(`Name:\\s+db\\.example\\.test\\nAddress: ${PEER.replaceAll('.', '\\.')}\\n`));
  });
  test('prints the address of the second family', ({ nslookup: text }) => {
    expect(text).toMatch(/Name:\s+db\.example\.test\nAddress: 2001:db8::1\n/);
  });
  test('exits normally', ({ nslookup: text }) => {
    expect(text).toMatch(/\nexit 0\n$/);
  });
});

// glibc asks for the errors of the path on its datagram socket (IP_RECVERR), connects it, sends its two queries in one call and asks for the length of each
// answer before it receives it. With more than one address it then asks the kernel for the addresses of the machine over a netlink socket, to sort them: the
// layer answers with its one interface, the loopback interface.
describe('getaddrinfo of glibc in the busybox of the Debian packages', () => {
  test.for([
    ['a name with one address', 'four.example.test'],
    ['a name with several addresses, which it sorts over a netlink socket', 'db.example.test'],
  ])('resolves %s and nc connects by name', { timeout: 120000 }, async ([, name], { resolveGuest, debianBusybox: { elf, glibc } }) => {
    await expect(resolveGuest(elf, ['busybox', 'sh', '-c', `echo by glibc | busybox nc ${name} 7004`], glibc)).resolves.toBe('BY GLIBC\nexit 0\n');
  });
});
