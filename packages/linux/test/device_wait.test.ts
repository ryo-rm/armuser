// A device of the host that is not ready makes the guest wait (include/armuser/linux.h, "Devices of the host"): a read, a ppoll and an ioctl that the host
// answers "not now" end the step with a wait outcome, and the guest goes on when the host has the answer. tests/unit/linux/device_wait.cpp has the rules of the layer.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { NOT_NOW, restore, start, type Host, type IoctlCall } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { SVC, movk, movz, tinyElf } from '../../../tests/support/guest.ts';

const DEVICE_FD = 100, S_IFCHR = 0o020000, TTY = 0x500n, TIOCGWINSZ = 0x5413, ENOTTY = 25;
const SUB_SP_16 = 0xd10043ff, MOV_X1_SP = 0x910003e1, MOV_X2_SP = 0x910003e2, MOV_X0_SP = 0x910003e0, LDRB_W0_SP = 0x394003e0, LDRH_W0_SP_6 = 0x79400fe0, STR_X9_SP = 0xf90003e9;
const MOVN_X0_99 = 0x92800c60;   // x0 = -100: AT_FDCWD
const PATH = '/dev/tty\0';

// A program whose first words open the device (fd 3) with a path that follows the code; `after` is the rest. The path is where adr x1 points.
function onDevice(after: number[]): Buffer<ArrayBuffer> {
  const open = (adr: number) => [MOVN_X0_99, adr, movz(2, 2), movz(3, 0), movz(8, 56), SVC];
  const total = 1 + open(0).length + after.length + 2;
  const adr = (0x10000000 | (((total - 2) * 4 & 3) << 29) | ((((total - 2) * 4 >> 2) & 0x7ffff) << 5) | 1) >>> 0;
  return tinyElf([SUB_SP_16, ...open(adr), ...after, movz(8, 94), SVC], PATH);
}
// exit_group with the first byte that read(3) put at sp.
const READS = onDevice([movz(0, 3), MOV_X1_SP, movz(2, 1), movz(8, 63), SVC, LDRB_W0_SP]);
// exit_group with the revents of ppoll({fd 3, POLLIN}, 1, no timeout).
const POLLS = onDevice([movz(9, 3), movk(9, 1, 2), STR_X9_SP, MOV_X0_SP, movz(1, 1), movz(2, 0), movz(3, 0), movz(8, 73), SVC, LDRH_W0_SP_6]);
// exit_group with the result of ioctl(3, TIOCGWINSZ, sp).
const CONTROLS = onDevice([movz(0, 3), movz(1, TIOCGWINSZ), MOV_X2_SP, movz(8, 29), SVC]);

interface Device {
  read?(buf: Uint8Array): number;
  poll?(events: number): number;
  ioctl?(call: IoctlCall): number;
}
// A host that serves /dev/tty as a character device and hands it to `device`.
function hostWith(device: Device): Host {
  const served = memoryHost();
  const base = { ...served };
  const isTty = (path: Uint8Array) => new TextDecoder().decode(path) === '/dev/tty';
  const fill = (out: Uint8Array) => {
    const view = new DataView(out.buffer, out.byteOffset, out.byteLength);
    view.setBigUint64(0, 77n, true);
    view.setUint32(40, S_IFCHR | 0o666, true);
    view.setUint32(44, 1, true);
    view.setBigUint64(56, TTY, true);
    return 0;
  };
  return Object.assign(served, {
    open: (path: Uint8Array, flags: number, mode: number) => (isTty(path) ? DEVICE_FD : base.open(path, flags, mode)),
    stat: (path: Uint8Array, flags: number, out: Uint8Array) => (isTty(path) ? fill(out) : base.stat(path, flags, out)),
    fstat: (fd: number, out: Uint8Array) => (fd === DEVICE_FD ? fill(out) : base.fstat(fd, out)),
    close: (fd: number) => (fd === DEVICE_FD ? 0 : base.close(fd)),
    read: (fd: number, buf: Uint8Array) => (fd === DEVICE_FD ? (device.read?.(buf) ?? -ENOTTY) : base.read(fd, buf)),
    poll: (fd: number, events: number) => (fd === DEVICE_FD ? (device.poll?.(events) ?? events) : (base.poll?.(fd, events) ?? events)),
    ioctl: (fd: number, call: IoctlCall) => (fd === DEVICE_FD ? (device.ioctl?.(call) ?? -ENOTTY) : -ENOTTY),
  });
}
const WAIT = { kind: 'wait', timeoutNs: null };

describe('a guest on a device of the host', () => {
  test('waits in read while the host answers EAGAIN, and reads what the host has after it', async ({ loaded }) => {
    let held: number[] = [];
    const host = hostWith({ read: (buf) => (held.length === 0 ? -11 : (buf.set(held.splice(0, 1)), 1)) });
    using session = await start({ ...loaded, elf: READS, argv: ['guest'], host });
    expect(session.step()).toMatchObject(WAIT);
    held = [42];
    expect(session.step()).toEqual({ kind: 'exit', code: 42 });
  });

  test('waits in ppoll until the host says the device is readable', async ({ loaded }) => {
    let readable = false;
    const host = hostWith({ poll: (events) => (readable ? events : 0) });
    using session = await start({ ...loaded, elf: POLLS, argv: ['guest'], host });
    expect(session.step()).toMatchObject(WAIT);
    readable = true;
    expect(session.step()).toEqual({ kind: 'exit', code: 1 });
  });

  test('waits in ioctl while the host answers NOT_NOW, and asks again with the same arguments', async ({ loaded }) => {
    const calls: { tid: number; request: number; arg: bigint }[] = [];
    let ready = false;
    const host = hostWith({
      ioctl: ({ tid, request, arg }) => {
        calls.push({ tid, request, arg });
        return ready ? 9 : NOT_NOW;
      },
    });
    using session = await start({ ...loaded, elf: CONTROLS, argv: ['guest'], host });
    expect(session.step()).toMatchObject(WAIT);
    ready = true;
    expect(session.step()).toEqual({ kind: 'exit', code: 9 });
    expect(calls).toHaveLength(2);
    expect(calls[1]).toEqual(calls[0]);
  });

  test('is asked again by the host of a run restored from a snapshot taken while it waited', async ({ loaded }) => {
    const first = hostWith({ read: () => -11 });
    using session = await start({ ...loaded, elf: READS, argv: ['guest'], host: first });
    expect(session.step()).toMatchObject(WAIT);
    const snapshot = session.snapshot();
    let asked = 0;
    const second = hostWith({ read: (buf) => (asked++, buf.set([7]), 1) });
    using restored = await restore({ ...loaded, host: second, snapshot });
    expect(restored.step()).toEqual({ kind: 'exit', code: 7 });
    expect(asked).toBe(1);
  });
});
