// withDevices (packages/linux/src/devices/overlay.ts) over each reference host: the paths and standard streams it claims, and the rest it leaves to the host.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import type { Host, IoctlCall } from '@armuser/linux';
import { withDevices, type Device } from '@armuser/linux/devices';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';

const enc = (s: string): Uint8Array => new TextEncoder().encode(s);
const FIRST_DEVICE_FD = 0x40000000;
const CALL: IoctlCall = { pid: 1, tid: 1, request: 0x5401, arg: 0n, bits: 64, status: 0, read: () => 0, write: () => 0 };

// A device that records what reaches it.
function recording(rdev = 0x500) {
  const seen: string[] = [];
  const device: Device = {
    rdev,
    open: (flags) => (seen.push(`open ${flags}`), 0),
    read: (buf) => (buf.set([65, 66]), seen.push('read'), 2),
    write: (buf) => (seen.push(`write ${buf.length}`), buf.length),
    poll: (events) => (seen.push(`poll ${events}`), events & 4),
    ioctl: (call) => (seen.push(`ioctl ${call.request}`), 7),
    mappable: () => (seen.push('mappable'), 0),
    close: () => (seen.push('close'), 0),
  };
  return { device, seen };
}
// The names of every record readdir gives for the directory open as fd.
function listed(host: Host, fd: number): string[] {
  const out: string[] = [], b = new Uint8Array(64);
  for (let n = host.readdir(fd, b); n > 0; n = host.readdir(fd, b)) {
    for (let at = 0; at < n; at += 11 + b[at + 8]!) out.push(new TextDecoder().decode(b.subarray(at + 11, at + 11 + b[at + 8]!)));
  }
  return out;
}
const statOf = (host: { stat(path: Uint8Array, flags: number, out: Uint8Array): number }, path: string) => {
  const out = new Uint8Array(64), result = host.stat(enc(path), 0, out), v = new DataView(out.buffer);
  return { result, mode: v.getUint32(40, true), rdev: v.getBigUint64(56, true) };
};

describe('the keys of devices', () => {
  test.for(['dev/tty', '/dev//tty', '/dev/tty/', '/dev/./tty', '/dev/../tty', '/'] as const)('%j is refused', (key) => {
    expect(() => withDevices({} as Host, { [key]: { rdev: 1 } } as never)).toThrow(TypeError);
  });
});

describe.each(HOST_KINDS)('over the %s host', (kind) => {
  test('stat of the path reports the character device', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': recording().device });
    expect(statOf(host, '/dev/tty')).toEqual({ result: 0, mode: 0o020620, rdev: 0x500n });
  });

  test('the devices of the host are still served', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': recording().device });
    expect(statOf(host, '/dev/null')).toMatchObject({ result: 0, rdev: 0x103n });
  });

  test('open by path gives a host fd above the ones the host hands out, and its calls reach the device', ({ hostsFor }) => {
    const { device, seen } = recording();
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': device });
    const fd = host.open(enc('/dev/tty'), 2, 0);
    const buf = new Uint8Array(4);
    expect(fd).toBeGreaterThanOrEqual(FIRST_DEVICE_FD);
    expect([host.read(fd, buf), [...buf.subarray(0, 2)], host.write(fd, enc('xyz')), host.poll!(fd, 5), host.ioctl!(fd, { ...CALL, request: 9 }), host.mappable!(fd, 0n, 1n, 3), host.close(fd)])
      .toEqual([2, [65, 66], 3, 4, 7, 0, 0]);
    expect(seen).toEqual(['open 2', 'read', 'write 3', 'poll 5', 'ioctl 9', 'mappable', 'close']);
  });

  test('fstat of the fd reports the device', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': recording().device });
    const fd = host.open(enc('/dev/tty'), 2, 0), out = new Uint8Array(96);
    expect([host.fstat(fd, out), new DataView(out.buffer).getBigUint64(56, true)]).toEqual([0, 0x500n]);
  });

  test('a device is two names, two fds', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': recording().device });
    expect(host.open(enc('/dev/tty'), 2, 0)).not.toBe(host.open(enc('/dev/tty'), 2, 0));
  });

  test('a path that is no device goes to the host', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': recording().device });
    const fd = host.open(enc('/dev/null'), 2, 0);
    expect([fd, host.write(fd, enc('abc')), host.ioctl!(fd, CALL)]).toEqual([3, 3, -25]);
  });

  test.for([
    ['rmdir', (host: Host) => host.unlink(enc('/dir'), 0x200)],
    ['rename', (host: Host) => host.rename(enc('/dir'), enc('/moved'))],
    ['a rename onto it', (host: Host) => host.rename(enc('/dev/null'), enc('/dir'))],
  ] as const)('%s of the directory that holds a device is EBUSY', ([_, call], { hostsFor }) => {
    const files = hostsFor(kind)();
    files.mkdir(enc('/dir'), 0o755);
    expect(call(withDevices(files, { '/dir/dev0': recording().device }))).toBe(-16);
  });

  test('a listing of the directory of a device names it once, beside what the host lists', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/fb0': recording().device, '/dev/null': recording().device });
    const fd = host.open(enc('/dev'), 0o40000, 0);
    expect(listed(host, fd).sort()).toEqual(['fb0', 'full', 'null', 'random', 'tty', 'urandom', 'zero']);
  });

  test('a listing that starts again after a seek names them again', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/fb0': recording().device });
    const fd = host.open(enc('/dev'), 0o40000, 0), first = listed(host, fd);
    expect([host.seek(fd, 0n, 0), listed(host, fd)]).toEqual([0n, first]);
  });

  test('a device may refuse the open', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': { rdev: 0x500, open: () => -6 } });
    expect(host.open(enc('/dev/tty'), 2, 0)).toBe(-6);
  });

  test('a device is no directory and is not created exclusively', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': recording().device });
    expect([host.open(enc('/dev/tty'), 0o40000, 0), host.open(enc('/dev/tty'), 0o300, 0)]).toEqual([-20, -17]);
  });

  test('a device without functions answers as a device that does nothing', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': { rdev: 0x500 } });
    const fd = host.open(enc('/dev/tty'), 2, 0);
    expect([host.ioctl!(fd, CALL), host.mappable!(fd, 0n, 1n, 1), host.poll!(fd, 5), host.close(fd)]).toEqual([-25, -19, 5, 0]);
  });

  test('without streams the standard streams stay the host\'s', ({ hostsFor }) => {
    const seen: Uint8Array[] = [];
    const host = withDevices(hostsFor(kind)({ stdout: (b) => seen.push(b.slice()) }), { '/dev/tty': recording().device });
    host.write(1, enc('out'));
    expect(seen).toEqual([enc('out')]);
  });

  test('the standard streams are the device of `streams`, which stays open', ({ hostsFor }) => {
    const { device, seen } = recording();
    const host = withDevices(hostsFor(kind)(), { streams: device });
    const buf = new Uint8Array(4);
    expect([host.read(0, buf), host.write(1, enc('a')), host.write(2, enc('bc')), host.ioctl!(0, CALL), host.close(0)]).toEqual([2, 1, 2, 7, 0]);
    expect(seen).toEqual(['read', 'write 1', 'write 2', 'ioctl 21505']);
  });

  test('a host without ioctl answers ENOTTY for a file', ({ hostsFor }) => {
    const host = withDevices(hostsFor(kind)(), { '/dev/tty': recording().device });
    expect(host.ioctl!(3, CALL)).toBe(-25);
  });
});

test.for([
  ['rename of a directory above a device', 'EBUSY', (host: Host) => host.rename(enc('/a'), enc('/z'))],
  ['rename of a missing path onto the directory that holds a device', 'ENOENT', (host: Host) => host.rename(enc('/none'), enc('/a/b'))],
] as const)('%s is %s', ([_, name, call], { hostsFor }) => {
  const files = hostsFor('memory')();
  files.mkdir(enc('/a'), 0o755);
  files.mkdir(enc('/a/b'), 0o755);
  expect(call(withDevices(files, { '/a/b/dev0': recording().device }))).toBe(name === 'EBUSY' ? -16 : -2);
});

describe('one overlay over another', () => {
  test('gives the devices of the two host fds of their own', ({ hostsFor }) => {
    const inner = recording(), outer = recording();
    const host = withDevices(withDevices(hostsFor('memory')(), { '/dev/a': inner.device }), { '/dev/b': outer.device });
    const a = host.open(enc('/dev/a'), 2, 0), b = host.open(enc('/dev/b'), 2, 0);
    expect(a).not.toBe(b);
    host.close(a);
    host.close(b);
    expect([inner.seen, outer.seen]).toEqual([['open 2', 'close'], ['open 2', 'close']]);
  });

  test('a closed fd is given out again', ({ hostsFor }) => {
    const host = withDevices(hostsFor('memory')(), { '/dev/tty': recording().device });
    const first = host.open(enc('/dev/tty'), 2, 0);
    host.close(first);
    expect(host.open(enc('/dev/tty'), 2, 0)).toBe(first);
  });
});

// A host written as a class: its members need the instance as `this`.
class CountingHost {
  #asked = 0;
  slept = 0;
  ask(): number { return ++this.#asked; }
  sleep(): void { this.slept++; }
}

test('a host that is a class instance keeps its own `this`', () => {
  const inner = new CountingHost() as CountingHost & Host;
  const host = withDevices(inner, { '/dev/tty': recording().device });
  expect(host.ask()).toBe(1);
  host.sleep!(0n);
  expect([inner.slept, host.slept, host instanceof CountingHost]).toEqual([1, 1, true]);
});
