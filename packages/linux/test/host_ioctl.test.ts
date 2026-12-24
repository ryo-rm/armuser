// Host.ioctl through the JavaScript API (include/armuser/host.h and linux.h, "Devices of the host"): a guest of each ELF class calls ioctl on standard input,
// the host answers it and writes into the guest memory of the call. tests/unit/linux/device.cpp has the rules of the layer.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { NOT_NOW, drive, start, type IoctlCall } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { memoryHost } from '@armuser/linux/host-memory';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';
import { elf as armElf, words } from '../../../tests/support/arm_guest.ts';

const TIOCGWINSZ = 0x5413;
// ioctl(0, TIOCGWINSZ, sp - 16), then exit_group with the result of the call as the status.
const guest64 = tinyElf([0xd10043e2, movz(0, 0), movz(1, TIOCGWINSZ), movz(8, 29), SVC, movz(8, 94), SVC]);
// The same for ELF32: exit (1) in place of exit_group.
const guest32 = ((): Uint8Array => {
  const image = armElf.slice();
  words(image, 256, [0xe24d2010, 0xe3a00000, 0xe3051413, 0xe3a07036, 0xef000000, 0xe3a07001, 0xef000000]);
  return image;
})();
const WINSIZE = Uint8Array.of(24, 0, 80, 0, 0, 0, 0, 0);
const ENOTTY_STATUS = 256 - 25;   // exit_group(-ENOTTY) as a process status

describe.each([[64, guest64], [32, guest32]] as const)('a guest of the ELF class %i', (bits, elf) => {
  test('reaches Host.ioctl, which answers it and writes the winsize into guest memory', async ({ module }) => {
    const seen: { fd: number; call: Omit<IoctlCall, 'read' | 'write'> }[] = [];
    let written = -1;
    const host = Object.assign(memoryHost(), {
      ioctl: (fd: number, call: IoctlCall): number => {
        const { read, write, ...fields } = call;
        seen.push({ fd, call: fields });
        written = write(call.arg, WINSIZE);
        return 9;
      },
    });
    using session = await start({ module, fingerprint: moduleFingerprint, elf, argv: ['guest'], host });
    expect(await drive(session)).toEqual({ kind: 'exit', code: 9 });
    expect(written).toBe(0);
    expect(seen).toHaveLength(1);
    expect(seen[0].fd).toBe(0);
    expect(seen[0].call).toMatchObject({ request: TIOCGWINSZ, bits, status: 0 });
    expect(seen[0].call.pid).toBeGreaterThan(0);
    const back = new Uint8Array(8);
    expect(session.memRead(seen[0].call.pid, seen[0].call.arg, back)).toBe(8);
    expect(back).toEqual(WINSIZE);
  });

  test('answers ENOTTY, as for any file, from a host without ioctl', async ({ module }) => {
    using session = await start({ module, fingerprint: moduleFingerprint, elf, argv: ['guest'], host: memoryHost() });
    expect(await drive(session)).toEqual({ kind: 'exit', code: ENOTTY_STATUS });
  });

  test('stops the run by name on an answer that is no result and no errno', async ({ module }) => {
    const host = Object.assign(memoryHost(), { ioctl: (): number => -5000 });
    using session = await start({ module, fingerprint: moduleFingerprint, elf, argv: ['guest'], host });
    expect(await drive(session)).toMatchObject({ kind: 'stop', reason: 'host' });
  });
});

test('NOT_NOW is -65537', () => {
  expect(NOT_NOW).toBe(-65537);
});

test('the guest memory accessors answer EIO outside the ioctl of the host', async ({ module }) => {
  let kept: IoctlCall | undefined;
  const host = Object.assign(memoryHost(), { ioctl: (_fd: number, call: IoctlCall): number => ((kept = call), 0) });
  using session = await start({ module, fingerprint: moduleFingerprint, elf: guest64, argv: ['guest'], host });
  await drive(session);
  expect([kept!.read(kept!.arg, new Uint8Array(1)), kept!.write(kept!.arg, new Uint8Array(1))]).toEqual([-5, -5]);
});

test('the guest memory accessors answer EIO once the session is freed', async ({ module }) => {
  let kept: IoctlCall | undefined;
  const host = Object.assign(memoryHost(), { ioctl: (_fd: number, call: IoctlCall): number => ((kept = call), 0) });
  const session = await start({ module, fingerprint: moduleFingerprint, elf: guest64, argv: ['guest'], host });
  await drive(session);
  session.free();
  expect([kept!.read(kept!.arg, new Uint8Array(1)), kept!.write(kept!.arg, new Uint8Array(1))]).toEqual([-5, -5]);
});
