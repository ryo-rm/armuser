// A device of the host mapped through the JavaScript API (include/armuser/linux.h, "Devices of the host"): a guest of each ELF class opens /dev/fb0, maps it
// shared and stores a byte; the host lists the mapping with Session.deviceMappings, reads the byte, and a snapshot of the run keeps both. tests/unit/linux/device_mapping.cpp has the rules of the layer.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { restore, start, type Host } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { B_SELF, SVC, movk, movz, tinyElf } from '../../../tests/support/guest.ts';
import { elf as armElf, words } from '../../../tests/support/arm_guest.ts';

const FB_PATH = '/dev/fb0', FB_FD = 100, FB_RDEV = 0x1d00n, FB_INO = 77n;
const SHARED_RW = 3, STORED = 42;

const OFFSET = 4096n, ENODEV_STATUS = 256 - 19;   // exit_group(-ENODEV) as a process status

// openat(AT_FDCWD, "/dev/fb0", O_RDWR), then mmap(0, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 4096), and `tail`.
function guest64(tail: readonly number[]): Buffer {
  const code = (path: number): number[] => [0x92800c60, movz(1, path & 0xffff), movk(1, path >>> 16, 1), movz(2, 2), movz(3, 0), movz(8, 56), SVC, 0xaa0003e4,
    movz(0, 0), movz(1, 4096), movz(2, 3), movz(3, 1), movz(5, 4096), movz(8, 222), SVC, ...tail];
  return tinyElf(code(0x400078 + 4 * code(0).length), `${FB_PATH}\0`);
}
// The same for ELF32 (openat 322, mmap2 192, whose offset is in pages of 4096 bytes).
function guest32(tail: readonly number[]): Uint8Array {
  const image = armElf.slice();
  words(image, 256, [0xe3e00063, 0xe3001200, 0xe3401001, 0xe3a02002, 0xe3a03000, 0xe3007142, 0xef000000, 0xe1a04000, 0xe3a00000, 0xe3011000, 0xe3a02003, 0xe3a03001,
    0xe3a05001, 0xe3a070c0, 0xef000000, ...tail]);
  image.set(new TextEncoder().encode(`${FB_PATH}\0`), 512);
  return image;
}

// Store STORED at the address and spin.
const storeAndSpin = { 64: [movz(1, STORED), 0x39000001, B_SELF], 32: [0xe3a0102a, 0xe5c01000, 0xeafffffe] } as const;
// Exit with the result of mmap as the status.
const exitWithResult = { 64: [movz(8, 94), SVC], 32: [0xe3a07001, 0xef000000] } as const;

interface Asked { fd: number; offset: bigint; length: bigint; prot: number }

// A host whose /dev/fb0 is a character device of major 29 that may be mapped.
function fbHost(asked: Asked[] = []): Host {
  const host = memoryHost();
  const { open, stat, fstat, close } = host;
  const isFb = (path: Uint8Array): boolean => new TextDecoder().decode(path) === FB_PATH;
  const fbStat = (out: Uint8Array): number => {
    const v = new DataView(out.buffer, out.byteOffset, out.byteLength);
    out.fill(0, 0, 64);
    v.setBigUint64(0, FB_INO, true);
    v.setUint32(40, 0o020666, true);
    v.setUint32(44, 1, true);
    v.setBigUint64(56, FB_RDEV, true);
    return 0;
  };
  return Object.assign(host, {
    open: (path: Uint8Array, flags: number, mode: number) => (isFb(path) ? FB_FD : open(path, flags, mode)),
    stat: (path: Uint8Array, flags: number, out: Uint8Array) => (isFb(path) ? fbStat(out) : stat(path, flags, out)),
    fstat: (fd: number, out: Uint8Array) => (fd === FB_FD ? fbStat(out) : fstat(fd, out)),
    close: (fd: number) => (fd === FB_FD ? 0 : close(fd)),
    ioctl: (): number => -25,
    mappable: (fd: number, offset: bigint, length: bigint, prot: number): number => (asked.push({ fd, offset, length, prot }), 0),
  });
}

describe.each([[64], [32]] as const)('a guest of the ELF class %i', (bits) => {
  const elf = (tail: readonly number[]): Uint8Array => (bits === 64 ? guest64(tail) : guest32(tail));
  test('maps the device, and the host lists the mapping and reads the byte the guest stored', async ({ loaded }) => {
    const asked: Asked[] = [];
    using session = await start({ ...loaded, elf: elf(storeAndSpin[bits]), argv: ['guest'], host: fbHost(asked) });
    expect(session.step(10_000).kind).toBe('yield');
    expect(asked).toEqual([{ fd: FB_FD, offset: OFFSET, length: 4096n, prot: SHARED_RW }]);
    const [mapping, ...more] = session.deviceMappings();
    expect(more).toEqual([]);
    expect(mapping).toMatchObject({ length: 4096n, offset: OFFSET, rdev: FB_RDEV, ino: FB_INO, prot: SHARED_RW });
    const stored = new Uint8Array(1);
    expect(session.memRead(mapping.pid, mapping.addr, stored)).toBe(1);
    expect(stored[0]).toBe(STORED);
  });

  test('keeps the mapping and its pages through a snapshot and a restore, and the host writes the pages of the restored run', async ({ loaded }) => {
    using session = await start({ ...loaded, elf: elf(storeAndSpin[bits]), argv: ['guest'], host: fbHost() });
    expect(session.step(10_000).kind).toBe('yield');
    const before = session.deviceMappings();
    const snapshot = session.snapshot();
    using restored = await restore({ ...loaded, host: fbHost(), snapshot });
    expect(restored.deviceMappings()).toEqual(before);
    const [mapping] = before;
    const page = new Uint8Array(2);
    expect(restored.memRead(mapping.pid, mapping.addr, page)).toBe(2);
    expect(Array.from(page)).toEqual([STORED, 0]);
    expect(restored.memWrite(mapping.pid, mapping.addr + 1n, Uint8Array.of(7))).toBe(1);
    expect(restored.memRead(mapping.pid, mapping.addr, page)).toBe(2);
    expect(Array.from(page)).toEqual([STORED, 7]);
  });

  test('lists nothing for a host without mappable, and mmap answers ENODEV', async ({ loaded }) => {
    const host = fbHost();
    delete host.mappable;
    using session = await start({ ...loaded, elf: elf(exitWithResult[bits]), argv: ['guest'], host });
    expect(session.step(10_000)).toEqual({ kind: 'exit', code: ENODEV_STATUS });
    expect(session.deviceMappings()).toEqual([]);
  });
});
