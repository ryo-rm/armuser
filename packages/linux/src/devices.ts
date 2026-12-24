// The character devices both reference hosts serve (include/armuser/host.h, "Devices"), the same in each: /dev/null, /dev/zero, /dev/full,
// /dev/urandom, /dev/random and /dev/tty. What each does is what tests/e2e/linux/expected/dev.txt records from a Linux kernel. The hosts overlay them on the
// paths of their files, so this module holds the part that does not depend on where the files live. It uses nothing of Node.
const S_IFCHR = 0o020000, S_IFDIR = 0o040000;
const ERRNO = { EPERM: 1, ENXIO: 6, EBUSY: 16, EEXIST: 17, ENOTDIR: 20, ENOSPC: 28 };
const O_RDONLY = 0, O_WRONLY = 1, O_ACCMODE = 3, O_CREAT = 0o100, O_EXCL = 0o200, O_DIRECTORY = 0o40000;

// The device numbers of Linux (Documentation/admin-guide/devices.txt) in the encoding of the stat structure: (major << 8) | minor.
const DEVICES = { null: 0x103, zero: 0x105, full: 0x107, random: 0x108, urandom: 0x109, tty: 0x500 };
// Names in the order a listing of /dev gives them, which is the order of their names.
const NAMES = Object.keys(DEVICES).sort();
const INO_DEV = 0x7fffff00n;   // the inode numbers: fixed, so that two runs see the same ones

// The name of a device: its name in /dev.
export type DeviceName = 'null' | 'zero' | 'full' | 'random' | 'urandom' | 'tty';
// What a path is to the overlay (see claim): one member set.
export interface Claim { readonly device?: DeviceName; readonly vdir?: true; readonly below?: true }
// What a step of a walk does (see reach): a claim, or one of its own two members set.
export interface Reach extends Claim { readonly up?: true; readonly absent?: true }
// An open device: what open returns, and what read and write take.
export interface DeviceHandle { device: DeviceName; flags: number }

// What a path is to the overlay. path is a normalized guest path as a string. hasDev tells whether the files have a directory /dev of their own, which then
// stays as it is and only gets the devices by name.
//   { device: name }   one of the devices
//   { vdir: true }     /dev, when the files have none: a directory that lists the devices
//   { below: true }    a path below a device, which names nothing
//   null               not the overlay's
function claim(path: string, hasDev: boolean): Claim | null {
  if (path === '/dev') return hasDev ? null : { vdir: true };
  if (!path.startsWith('/dev/')) return null;
  const name = path.slice(5);
  if (Object.hasOwn(DEVICES, name)) return { device: name as DeviceName };
  const slash = name.indexOf('/');
  if (slash > 0 && Object.hasOwn(DEVICES, name.slice(0, slash))) return { below: true };
  return null;
}

// What a host's walk of a path does when it has reached `path`, a path with every link before it resolved, and `rest` from index `from` is the components
// still to walk.
// A host asks it only for a component that is not a link it follows, so the overlay applies to where the links lead and not to the text the guest wrote.
//   null              the overlay holds nothing here: go on
//   { up: true }      the path is the /dev the files lack and the next component is "..": go on without having entered it
//   { absent: true }  the path is below the /dev the files lack and names nothing: ENOENT
//   otherwise         the claim of the path (see claim), which ends the walk
export function reach(path: string, hasDev: boolean, rest: string[], from = 0): Reach | null {
  const c = claim(path, hasDev);
  if (!c) return null;
  let next = from;   // rest from this index on: an index and not a copy, so that a step of a deep walk does not cost the depth
  while (next < rest.length && (rest[next] === '' || rest[next] === '.')) next++;
  if (next === rest.length || c.below) return c;
  if (c.device) return { below: true };
  // /dev without a directory behind it: only the name of a device, or "..", can follow.
  if (rest[next] === '..') return { up: true };
  return reach(`${path}/${rest[next]}`, false, rest, next + 1) ?? { absent: true };
}

// Writes the 64 bytes of armu_host_stat for a device or for the directory /dev into out (a Uint8Array).
export function putStat(out: Uint8Array, claimed: Claim): number {
  const v = new DataView(out.buffer, out.byteOffset, 64);
  const dev = claimed.device !== undefined;
  v.setBigUint64(0, INO_DEV + BigInt(dev ? NAMES.indexOf(claimed.device) + 1 : 0), true);
  v.setBigUint64(8, 0n, true);
  for (const at of [16, 24, 32]) v.setBigInt64(at, 0n, true);
  v.setUint32(40, dev ? S_IFCHR | 0o666 : S_IFDIR | 0o755, true);
  v.setUint32(44, dev ? 1 : 2, true);
  v.setUint32(48, 0, true);
  v.setUint32(52, 0, true);
  v.setBigUint64(56, dev ? BigInt(DEVICES[claimed.device]) : 0n, true);
  return 0;
}

// The open of a device: the handle, or a negated errno. flags are the ARMU_HOST_O_* of host.h.
export function open(name: DeviceName, flags: number): DeviceHandle | number {
  if (flags & O_CREAT && flags & O_EXCL) return -ERRNO.EEXIST;
  if (flags & O_DIRECTORY) return -ERRNO.ENOTDIR;
  if (name === 'tty') return -ERRNO.ENXIO;   // there is no controlling terminal
  return { device: name, flags };
}

// Fills bytes from a device. random(bytes) fills a Uint8Array with random bytes.
export function read(handle: DeviceHandle, bytes: Uint8Array, random: (bytes: Uint8Array) => void): number | null {
  if ((handle.flags & O_ACCMODE) === O_WRONLY) return null;   // not open for reading: the host says EBADF
  if (handle.device === 'null') return 0;
  if (handle.device === 'urandom' || handle.device === 'random') {
    for (let at = 0; at < bytes.length; at += 65536) random(bytes.subarray(at, at + 65536));
  } else {
    bytes.fill(0);
  }
  return bytes.length;
}

export function write(handle: DeviceHandle, bytes: Uint8Array): number | null {
  if ((handle.flags & O_ACCMODE) === O_RDONLY) return null;   // not open for writing: the host says EBADF
  return handle.device === 'full' ? -ERRNO.ENOSPC : bytes.length;
}

// The directory /dev as the host lists it: the records of readdir in host.h, from index on, as many as fit. Returns { used, index }.
export function listing(bytes: Uint8Array, index: number): { used: number; index: number } {
  const v = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  const encoder = new TextEncoder();
  let used = 0;
  for (; index < NAMES.length; index++) {
    const name = encoder.encode(NAMES[index]);
    if (used + 11 + name.length > bytes.length) return { used: used || -22, index };   // ARMU_ERRNO_EINVAL: the buffer holds no whole record
    v.setBigUint64(used, INO_DEV + BigInt(index + 1), true);
    v.setUint16(used + 8, name.length, true);
    v.setUint8(used + 10, S_IFCHR >> 12);
    bytes.set(name, used + 11);
    used += 11 + name.length;
  }
  return { used, index };
}
// A listing of a directory /dev of the files names the devices too, and a device wins over a file of its name, as for every other call.
export const namedWithDevices = (names: readonly string[]): string[] => [...names, ...NAMES.filter((name) => !names.includes(name))];
// What such a listing says of a name that is a device: the inode number and the type bits of its stat; null for a name that is the files'.
export function listedDevice(name: string): { ino: bigint; mode: bigint } | null {
  const at = NAMES.indexOf(name);
  return at < 0 ? null : { ino: INO_DEV + BigInt(at + 1), mode: BigInt(S_IFCHR) };
}
export const EBUSY: number = -ERRNO.EBUSY, EPERM: number = -ERRNO.EPERM, EEXIST: number = -ERRNO.EEXIST, ENOTDIR: number = -ERRNO.ENOTDIR;
