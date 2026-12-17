// MemoryFs and the standard streams of the memory host that its conformance list does not cover.
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';

describe('MemoryFs.add', () => {
  const test = base.extend('fs', () => new MemoryFs(7_000_000_000n));
  test('returns nothing', ({ fs }) => {
    expect(fs.add('/d', 'dir')).toBeUndefined();
    expect(fs.add('/d/f', 'file', { bytes: Uint8Array.of(1) })).toBeUndefined();
  });
  test.for(['/', '/d', '/d/f'])('the time given to the file system is the modification time of %s', (name, { fs }) => {
    fs.add('/d', 'dir');
    fs.add('/d/f', 'file', { bytes: Uint8Array.of(1) });
    const st = new Uint8Array(64);
    expect(memoryHost({ fs }).stat(new TextEncoder().encode(name), 0, st)).toBe(0);
    expect(new DataView(st.buffer).getBigInt64(24, true)).toBe(7_000_000_000n);
  });
});

describe('standard input of the memory host as a ReadableStream', () => {
  // No time passes while the guest waits for the stream, and a deadline moves the clock as it does with no input to wait for.
  base('a wait with a deadline moves the virtual clock by it', async () => {
    const h = memoryHost({ stdin: new ReadableStream<Uint8Array>() });
    expect(h.read(0, new Uint8Array(16))).toBe(-11);
    const start = h.clock(1);
    await h.wait(5e9, new AbortController().signal);
    expect(h.clock(1) - start >= 5000000000n).toBe(true);
  });
  base('a WritableStream as stdin is refused with a TypeError', () => {
    expect(() => memoryHost({ stdin: new WritableStream() as never })).toThrow(TypeError);
  });
});
