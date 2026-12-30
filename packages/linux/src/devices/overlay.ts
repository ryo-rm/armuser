// Devices of the embedder laid over a host: the paths they answer to, and optionally the three standard streams.
import { deviceChoices } from '../stdio.js';
import type { Host, IoctlCall } from '../host.js';

const EBUSY = 16, ENOTTY = 25, ENODEV = 19, ENOTDIR = 20, EEXIST = 17, ESPIPE = 29, EINVAL = 22;
const S_IFCHR = 0o020000, AT_REMOVEDIR = 0x200, O_CREAT = 0o100, O_EXCL = 0o200, O_DIRECTORY = 0o40000;
const AT_SYMLINK_NOFOLLOW = 0x100, STAT_BYTES = 96;
const INO_BASE = 0x7ffff000n;
// The host fds of the devices opened by path start here, far above the small numbers the reference hosts hand out one by one.
const FIRST_FD = 0x40000000;
// One set for every overlay, so that an overlay laid over another does not give out an fd of the inner one.
const taken = new Set<number>();
const takeFd = (): number => {
  let fd = FIRST_FD;
  while (taken.has(fd)) fd++;
  taken.add(fd);
  return fd;
};

/** What a guest reaches by a path or a standard stream. Each function answers as the member of `Host` of the same name does, without the fd. */
export interface Device {
  /** The device number as stat reports it: (major << 8) | minor. */
  readonly rdev: number;
  /** Called on each open by path, with the O_* flags; a negated errno refuses it. */
  open?(flags: number): number;
  read?(buf: Uint8Array): number;
  write?(buf: Uint8Array): number;
  /** The events of `events` the device is ready for. Without it, all of them. */
  poll?(events: number): number;
  /** Without it, -25 (ENOTTY). */
  ioctl?(call: IoctlCall): number;
  /** Without it, -19 (ENODEV). */
  mappable?(offset: bigint, length: bigint, prot: number): number;
  /** Called when the open file of a path is closed. */
  close?(): number;
}

/** The absolute paths that answer with a device, and the device the standard streams (fd 0, 1 and 2) are, if any. */
export interface Devices {
  readonly [path: `/${string}`]: Device;
  readonly streams?: Device;
}

const text = new TextDecoder();

const isNormalPath = (path: string): boolean => path.startsWith('/') && path.length > 1 && path.slice(1).split('/').every((name) => name !== '' && name !== '.' && name !== '..');

/**
 * Lays `devices` over `host`. The wrapped host also receives every ioctl of the guest, on the standard streams too; a host without `ioctl` answers ENOTTY for them.
 * Throws a TypeError for a key that is neither "streams" nor an absolute normalized path.
 */
export function withDevices<H extends Host>(host: H, devices: Devices): H {
  const byPath = new Map<string, Device>();
  for (const [path, device] of Object.entries(devices)) {
    if (path === 'streams') continue;
    if (!isNormalPath(path)) throw new TypeError(`the key ${JSON.stringify(path)} is neither "streams" nor an absolute normalized path`);
    byPath.set(path, device);
  }
  const inodes = new Map<Device, bigint>();
  for (const device of [...byPath.values(), ...(devices.streams ? [devices.streams] : [])]) if (!inodes.has(device)) inodes.set(device, INO_BASE + BigInt(inodes.size));
  const open = new Map<number, Device>();
  // For each directory that holds devices, their names; and for each open fd of one, what its listing has named so far.
  const inDirectory = new Map<string, [string, Device][]>();
  for (const [path, device] of byPath) {
    const cut = path.lastIndexOf('/'), dir = path.slice(0, cut) || '/';
    inDirectory.set(dir, [...(inDirectory.get(dir) ?? []), [path.slice(cut + 1), device]]);
  }
  const aboveDevices = new Set<string>();
  for (const dir of inDirectory.keys()) for (let at = dir; at !== '/'; at = at.slice(0, at.lastIndexOf('/')) || '/') aboveDevices.add(at);
  const listings = new Map<number, { devices: [string, Device][]; named: Set<string>; next: number }>();
  const encoder = new TextEncoder();

  const deviceOf = (fd: number): Device | undefined => (fd >= 0 && fd <= 2 ? devices.streams : open.get(fd));
  const putStat = (out: Uint8Array, device: Device): number => {
    const v = new DataView(out.buffer, out.byteOffset, 64);
    out.fill(0, 0, 64);
    v.setBigUint64(0, inodes.get(device)!, true);
    v.setUint32(40, S_IFCHR | 0o620, true);
    v.setUint32(44, 1, true);
    v.setBigUint64(56, BigInt(device.rdev), true);
    return 0;
  };
  const viaDevice = <A extends unknown[]>(fd: number, use: (device: Device, ...args: A) => number, otherwise: (...args: A) => number) =>
    (...args: A): number => {
      const device = deviceOf(fd);
      return device ? use(device, ...args) : otherwise(...args);
    };

  // The records of readdir (host.h): the host's, then one for each device it did not name.
  const list = (fd: number, buf: Uint8Array): number => {
    const listing = listings.get(fd), given = host.readdir(fd, buf);
    if (!listing || given < 0) return given;
    const v = new DataView(buf.buffer, buf.byteOffset, buf.length);
    for (let at = 0; at < given; at += 11 + v.getUint16(at + 8, true)) listing.named.add(text.decode(buf.slice(at + 11, at + 11 + v.getUint16(at + 8, true))));
    if (given > 0) return given;
    let used = 0;
    for (; listing.next < listing.devices.length; listing.next++) {
      const [key, device] = listing.devices[listing.next]!;
      if (listing.named.has(key)) continue;
      const name = encoder.encode(key);
      if (used + 11 + name.length > buf.length) return used || -EINVAL;
      v.setBigUint64(used, inodes.get(device)!, true);
      v.setUint16(used + 8, name.length, true);
      v.setUint8(used + 10, S_IFCHR >> 12);
      buf.set(name, used + 11);
      used += 11 + name.length;
    }
    return used;
  };

  const overrides = Object.assign(Object.create(Object.getPrototypeOf(host)), {
    ...deviceChoices(host, devices),
    // A directory that holds devices stays as one with a mount in it does, and those above it stay too: the devices are known by their paths.
    unlink(path: Uint8Array, flags: number): number {
      return flags & AT_REMOVEDIR && inDirectory.has(text.decode(path)) ? -EBUSY : host.unlink(path, flags);
    },
    rename(from: Uint8Array, to: Uint8Array): number {
      if (aboveDevices.has(text.decode(from))) return -EBUSY;
      if (!inDirectory.has(text.decode(to))) return host.rename(from, to);
      // A missing source is answered first.
      const source = overrides.stat(from, AT_SYMLINK_NOFOLLOW, new Uint8Array(STAT_BYTES));
      return source < 0 ? source : -EBUSY;
    },
    stat(path: Uint8Array, flags: number, out: Uint8Array): number {
      const device = byPath.get(text.decode(path));
      return device ? putStat(out, device) : host.stat(path, flags, out);
    },
    open(path: Uint8Array, flags: number, mode: number): number {
      const at = text.decode(path), device = byPath.get(at);
      if (!device) {
        const fd = host.open(path, flags, mode), devicesThere = inDirectory.get(at);
        if (fd >= 0 && devicesThere) listings.set(fd, { devices: devicesThere, named: new Set(), next: 0 });
        return fd;
      }
      if ((flags & (O_CREAT | O_EXCL)) === (O_CREAT | O_EXCL)) return -EEXIST;
      if (flags & O_DIRECTORY) return -ENOTDIR;
      const opened = device.open?.(flags) ?? 0;
      if (opened < 0) return opened;
      const fd = takeFd();
      open.set(fd, device);
      return fd;
    },
    fstat: (fd: number, out: Uint8Array): number => viaDevice(fd, (d) => putStat(out, d), () => host.fstat(fd, out))(),
    read: (fd: number, buf: Uint8Array): number => viaDevice(fd, (d) => d.read?.(buf) ?? 0, () => host.read(fd, buf))(),
    write: (fd: number, buf: Uint8Array): number => viaDevice(fd, (d) => d.write?.(buf) ?? buf.length, () => host.write(fd, buf))(),
    poll: (fd: number, events: number): number => viaDevice(fd, (d) => d.poll?.(events) ?? events, () => host.poll?.(fd, events) ?? events)(),
    ioctl: (fd: number, call: IoctlCall): number => viaDevice(fd, (d) => d.ioctl?.(call) ?? -ENOTTY, () => host.ioctl?.(fd, call) ?? -ENOTTY)(),
    mappable: (fd: number, offset: bigint, length: bigint, prot: number): number =>
      viaDevice(fd, (d) => d.mappable?.(offset, length, prot) ?? -ENODEV, () => host.mappable?.(fd, offset, length, prot) ?? -ENODEV)(),
    seek(fd: number, offset: bigint, whence: number): bigint {
      if (deviceOf(fd)) return BigInt(-ESPIPE);
      const listing = listings.get(fd), at = host.seek(fd, offset, whence);
      if (listing && at === 0n) [listing.named, listing.next] = [new Set(), 0];
      return at;
    },
    ftruncate: (fd: number, size: bigint): number => viaDevice(fd, () => -EINVAL, () => host.ftruncate(fd, size))(),
    readdir: (fd: number, buf: Uint8Array): number => viaDevice(fd, () => -ENOTDIR, () => list(fd, buf))(),
    close(fd: number): number {
      if (fd >= 0 && fd <= 2) return devices.streams ? 0 : host.close(fd);
      listings.delete(fd);
      const device = open.get(fd);
      if (!device) return host.close(fd);
      open.delete(fd);
      taken.delete(fd);
      return device.close?.() ?? 0;
    },
  } satisfies Partial<Host>);
  // What is not overridden is the host's, called on the host: a host may keep its state in `this`.
  return new Proxy(overrides, {
    get(target, key) {
      if (Object.hasOwn(target, key)) return Reflect.get(target, key);
      const value: unknown = Reflect.get(host, key);
      return typeof value === 'function' ? value.bind(host) : value;
    },
    has: (target, key) => Object.hasOwn(target, key) || key in host,
  }) as H;
}
