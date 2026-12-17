// What a run does with a guest and the host it is given, on the module the package ships: the bytes a guest writes reach the host, a host function that
// fails without an errno ends the run with a stop, a mapping that wraps the address space is refused, and the memory size of a run is a whole number of MiB.
// The guests are a few hand-assembled instructions.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { run, type Host } from '@armuser/linux';
import { SVC, movk, movz, tinyElf } from '../../../tests/support/guest.ts';
import { HOST_KINDS, failing, hostFactory } from '../../../tests/support/hosts.ts';

// write(1, "hi\n", 3); exit_group(7). The adr at word 1 points 28 bytes ahead, at the text after word 7.
const helloExit7 = () => tinyElf([movz(0, 1), 0x100000e1, movz(2, 3), movz(8, 64), SVC, movz(0, 7), movz(8, 94), SVC], 'hi\n');
// mmap(0xfffffffffffff000, 0x2000, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0); exit_group(x0)
const WRAPPING_MMAP = [movz(0, 0xf000), movk(0, 0xffff, 1), movk(0, 0xffff, 2), movk(0, 0xffff, 3), movz(1, 0x2000), movz(2, 3), movz(3, 0x32),
  movz(4, 0xffff), movk(4, 0xffff, 1), movk(4, 0xffff, 2), movk(4, 0xffff, 3), movz(5, 0), movz(8, 222), SVC, movz(8, 94), SVC];

describe.each(HOST_KINDS)('a run on the %s host', (kind) => {
  const optionsTest = test.extend('options', ({ module, hostsFor }) => (elf: Uint8Array, host = hostsFor(kind)()) => ({ module, elf, argv: ['tiny'], host }));

  optionsTest('hands the host the bytes the guest writes to descriptor 1', async ({ options, hostsFor }) => {
    const written: Buffer[] = [];
    const host = hostsFor(kind)({ stdout: (chunk) => written.push(Buffer.from(chunk)) });
    await run(options(helloExit7(), host));
    expect(Buffer.concat(written).toString()).toBe('hi\n');
  });

  optionsTest('of a guest whose mapping at a fixed address wraps past 2^64 fails the call with ENOMEM and the guest goes on', async ({ options }) => {
    await expect(run(options(tinyElf(WRAPPING_MMAP)))).resolves.toEqual({ kind: 'exit', code: 256 - 12 });   // -ENOMEM
  });

  optionsTest('ends with a stop that names a host function failing without an errno', async ({ options, hostsFor }) => {
    const host = { ...hostsFor(kind)(), write: failing(kind, 'EWHATEVER', 'write') as Host['write'] };
    await expect(run(options(helloExit7(), host))).resolves.toEqual({ kind: 'stop', reason: 'host', message: 'the host has no errno for the file error EWHATEVER (write)', pid: 0 });
  });
});

describe('the memory size of a run', () => {
  const optionsTest = test.extend('options', ({ module }) => (memoryBytes: number | string) => ({ module, elf: helloExit7(), argv: ['tiny'], host: hostFactory('memory')(), memoryBytes: memoryBytes as number }));

  optionsTest.for([0, 0.5, 1048575, 1048577, 2 ** 40 + 2 ** 20, '67108864'])('%j is a RangeError, not another size', async (memoryBytes, { options }) => {
    await expect(run(options(memoryBytes))).rejects.toThrow(RangeError);
  });

  optionsTest('a whole number of MiB is accepted', async ({ options }) => {
    await expect(run(options(16 << 20))).resolves.toEqual({ kind: 'exit', code: 7 });
  });
});
