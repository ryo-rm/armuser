import { describe, expect, test as plain } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { drive, start } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';

const adr = (rd: number, bytes: number) => (0x10000000 | ((bytes >> 2) << 5) | rd) >>> 0;
const SIZE = 5000;
// write(1, text, SIZE); write(2, text, SIZE); exit_group(0)
const writesBoth = () => tinyElf([adr(1, 40), movz(0, 1), movz(2, SIZE), movz(8, 64), SVC, adr(1, 20), movz(0, 2), movz(2, SIZE), movz(8, 64), SVC, movz(0, 0), movz(8, 94), SVC].slice(0, 13), 'x'.repeat(SIZE));

describe('the standard output and error of the memory host', () => {
  const t = test.extend('base', ({ module }) => ({ module }));

  t('are functions that are given each write of the guest whole', async ({ base }) => {
    const out: number[] = [], err: number[] = [];
    const elf = writesBoth();
    const fs = new MemoryFs();
    fs.add('/p', 'file', { bytes: elf });
    const session = await start({ ...base, elf, argv: ['/p'], host: memoryHost({ fs, stdout: (chunk) => { out.push(chunk.length); }, stderr: (chunk) => { err.push(chunk.length); } }) });
    expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
    session.free();
    expect([out, err]).toEqual([[SIZE], [SIZE]]);
  });
});

describe('the wait of the memory host', () => {
  plain('leaves no listener on the signal of a wait that ended, however many waits a long run makes', async () => {
    const controller = new AbortController(), signal = controller.signal;
    let live = 0;
    const add = signal.addEventListener.bind(signal), remove = signal.removeEventListener.bind(signal);
    signal.addEventListener = ((...args: Parameters<typeof add>) => { live++; return add(...args); }) as typeof add;
    signal.removeEventListener = ((...args: Parameters<typeof remove>) => { live--; return remove(...args); }) as typeof remove;
    let feed!: ReadableStreamDefaultController<Uint8Array>;
    const host = memoryHost({ stdin: new ReadableStream<Uint8Array>({ start(c) { feed = c; } }), sleep: false });
    const buffer = new Uint8Array(1);
    for (let i = 0; i < 50; i++) {
      expect(host.read(0, buffer)).toBeLessThan(0);
      const waited = host.wait(null, signal);
      feed.enqueue(Uint8Array.of(1));
      await waited;
      expect(host.read(0, buffer)).toBe(1);
    }
    expect(live).toBe(0);
  });
});
