import { linuxTest } from './fixtures.ts';
import { elf as guest, words } from '../../../tests/support/arm_guest.ts';
import { memoryHost } from '@armuser/linux/host-memory';
import { compactPageSource } from '@armuser/linux/snapshot';
import { expect, test } from 'vitest';
import { drive, restore, start } from '@armuser/linux';
import * as ffi from '@armuser/linux/ffi';

const elf = Uint8Array.of(0x7f, 0x45, 0x4c, 0x46, 1);

test('ELF32 refuses FFI before instantiation', async () => {
  const refusal = { code: 'ERR_ARMUSER_UNIMPL', message: expect.stringContaining('ELF32') };
  await expect(ffi.start({ elf } as ffi.StartOptions)).rejects.toMatchObject(refusal);
});

linuxTest('ELF32 compact continuation under a 1 MiB limit', async ({ loaded }) => {
  const out: number[] = [];
  const host = () => memoryHost({ stdout: bytes => out.push(...bytes) });
  using live = await start({ ...loaded, host: host(), elf: guest, argv: ['guest'], memoryBytes: 16 << 20, exactBudget: true, compactReserveBytes: 64 << 20 });
  expect(live.step(2).kind).toBe('yield');
  const compact = live.compactSnapshot();
  const { format, head } = compact;
  using resumed = await restore({ ...loaded, host: host(), snapshot: { format, head }, pageSource: compactPageSource(compact), residentLimitBytes: 1 << 20 });
  for (const s of [live, resumed]) {
    out.length = 0;
    expect(s.pageSourceTotals()?.residentBytes).toBe(0);
    expect(await drive(s)).toEqual({ kind: 'exit', code: 3 });
    expect(out).toEqual([65, 0, 10]);
    expect(s.pageSourceTotals()?.pagesBroughtIn).toBeGreaterThan(0);
  }
  expect(resumed.pageSourceTotals()?.residentBytes).toBeLessThanOrEqual(1 << 20);
});

linuxTest('kuser cmpxchg retries a missing stack page', async ({ loaded }) => {
  // Replace argc with 42 through __kuser_cmpxchg, then load it as the exit code.
  const elf = Buffer.from(guest);
  words(elf, 256, [0xe1a0200d, 0xe3a00001, 0xe3a0102a, 0xe59f300c, 0xe12fff33, 0xe59d0000, 0xe3a07001, 0xef000000, 0xffff0fc0]);
  using live = await start({ ...loaded, host: memoryHost(), elf, argv: ['guest'], memoryBytes: 16 << 20, compactReserveBytes: 64 << 20 });
  const compact = live.compactSnapshot();
  const { format, head } = compact;
  const source = compactPageSource(compact);
  using resumed = await restore({
    ...loaded, host: memoryHost(), snapshot: { format, head }, residentLimitBytes: 1 << 20,
    fetchPages: async (block, page, count) => (source(block, page, count) as Uint8Array).slice(),
  });
  expect(await drive(resumed)).toEqual({ kind: 'exit', code: 42 });
  expect(resumed.pageSourceTotals()?.pagesBroughtIn).toBeGreaterThanOrEqual(3);
});

linuxTest('ELF32 evicts clean data pages above the resident limit', async ({ loaded }) => {
  // Read one word from each of 256 pages after the code page.
  const elf = Buffer.alloc(257 * 4096, 7);
  elf.set(guest);
  words(elf, 68, [elf.length, elf.length]);
  words(elf, 256, [0xe59f101c, 0xe3a02c01, 0xe5910000, 0xe2811a01, 0xe2522001, 0x1afffffb, 0xe3a07001, 0xef000000, 0, 0x11000]);
  using live = await start({ ...loaded, host: memoryHost(), elf, argv: ['guest'], memoryBytes: 16 << 20, compactReserveBytes: 64 << 20 });
  const compact = live.compactSnapshot();
  using resumed = await restore({ ...loaded, host: memoryHost(), snapshot: compact, pageSource: compactPageSource(compact), residentLimitBytes: 1 << 20 });
  expect(await drive(resumed)).toEqual({ kind: 'exit', code: 7 });
  expect(resumed.pageSourceTotals()?.pagesEvicted).toBeGreaterThan(0);
  expect(resumed.pageSourceTotals()?.residentBytes).toBeLessThanOrEqual(1 << 20);
});
