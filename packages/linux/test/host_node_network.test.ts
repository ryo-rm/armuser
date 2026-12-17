// The datagram routes of the Node host (the `udp` and `tcp` options): what it refuses when a route is made and what it delivers.
import dgram from 'node:dgram';
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { nodeHost } from '@armuser/linux/host-node';

const EINVAL = 22, EAGAIN = 11;
const never = new AbortController().signal;
// The 18 bytes of a destination: the IPv4 address as ::ffff:a.b.c.d, then the port, big-endian.
const destination = (octets: number[], port: number) => {
  const name = new Uint8Array(18);
  name.set([0xff, 0xff, ...octets], 10);
  name.set([port >> 8, port & 255], 16);
  return name;
};
const bind = (socket: dgram.Socket) => new Promise<number>((resolve, reject) => {
  socket.once('error', reject);
  socket.bind(0, '127.0.0.1', () => resolve(socket.address().port));
});

describe('the Node host routes', () => {
  test('a datagram to port 0 is EINVAL', () => {
    using h = nodeHost({ udp: [{ address: '192.0.2.1' }] });
    const fd = h.openDatagram!(1);
    expect(h.sendto!(fd, destination([192, 0, 2, 1], 0), Buffer.from('x'))).toBe(-EINVAL);
    expect(h.close(fd)).toBe(0);
  });
  test.each([
    ['tcp', { to: { port: 70000 } }],
    ['udp', { to: { port: 70000 } }],
    ['tcp', { port: 0 }],
    ['udp', { port: 0 }],
  ] as const)('a %s route with %j is refused when it is made, as a TypeError', (option, route) => {
    expect(() => nodeHost({ [option]: [{ address: '192.0.2.1', ...route }] })).toThrow(TypeError);
  });

  describe('a route to an IPv4-mapped address', () => {
    test('delivers only what comes back from where the guest sent to', async ({ onTestFinished }) => {
      const server = dgram.createSocket('udp4');
      const stranger = dgram.createSocket('udp4');
      onTestFinished(() => { server.close(); stranger.close(); });
      const heard = new Promise<dgram.RemoteInfo>((resolve) => server.once('message', (_, from) => resolve(from)));
      const port = await bind(server);
      await bind(stranger);
      using h = nodeHost({ udp: [{ address: '127.0.0.1', to: { host: '::ffff:127.0.0.1' } }] });
      const fd = h.openDatagram!(1);
      expect(h.sendto!(fd, destination([127, 0, 0, 1], port), Buffer.from('ping'))).toBe(4);
      const from = await heard;
      // A host that is not the one the guest sent to, and a port that is not its port, are strangers whatever route the guest used. The stranger's datagram is
      // sent first, and a send to this machine has queued it when its callback runs, so the one that follows arrives behind it.
      await new Promise<void>((resolve) => stranger.send('lost', from.port, '127.0.0.1', () => resolve()));
      server.send('pong', from.port, '127.0.0.1');
      while (!(h.poll!(fd, 1) & 1)) await h.wait!(null, never);
      const got = new Uint8Array(16), source = new Uint8Array(18);
      expect(h.recvfrom!(fd, source, got)).toBe(4);
      expect(Buffer.from(got.subarray(0, 4)).toString()).toBe('pong');
      expect(h.recvfrom!(fd, source, got)).toBe(-EAGAIN);
    });
  });
});
