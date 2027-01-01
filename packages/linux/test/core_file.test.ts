// Session.writeCore (include/armuser/diagnostics.h, "Core file") through the JavaScript API: the pieces come in order and make an ELF core file with the
// registers of the thread at its fault, a process the call does not know is refused, and what the sink throws is what the call throws.
// tests/unit/linux/core_file.cpp has the rules of the format.
import { describe, expect } from 'vitest';
import { linuxTest as test, replayTest } from './fixtures.ts';
import { drive, record, replay, restore, run, start, type CoreFile, type RunOptions, type Session } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { memoryHost } from '@armuser/linux/host-memory';
import { BOOTTIME, WAITING_FAMILY } from './step_guests.ts';
import { elf as armElf } from '../../../tests/support/arm_guest.ts';
import { movz, tinyElf } from '../../../tests/support/guest.ts';

// x20 = 0x1234; str xzr, [x9] with x9 = 8: SIGSEGV at the third word.
const FAULT = tinyElf([movz(20, 0x1234), movz(9, 8), 0xf900013f]);
const options = (module: WebAssembly.Module, more: Partial<RunOptions> = {}): RunOptions => ({ module, fingerprint: moduleFingerprint, elf: FAULT, argv: ['guest'], host: memoryHost(), ...more });

// The file the pieces make, and whether each began at or after the end of the one before.
function collect(session: Session, pid: number): { file: Uint8Array; inOrder: boolean } {
  const pieces: { offset: bigint; bytes: Uint8Array }[] = [];
  const size = Number(session.writeCore(pid, (offset, bytes) => void pieces.push({ offset, bytes })));
  const file = new Uint8Array(size);
  let end = 0, inOrder = true;
  for (const { offset, bytes } of pieces) {
    inOrder &&= Number(offset) >= end;
    file.set(bytes, Number(offset));
    end = Number(offset) + bytes.length;
  }
  return { file, inOrder: inOrder && end <= size };
}
// The descriptors of the notes of a type, read from the PT_NOTE segment as elf(5) has them.
function notes(file: Uint8Array, type: number): DataView[] {
  const v = new DataView(file.buffer, file.byteOffset, file.byteLength), phoff = Number(v.getBigUint64(32, true)), found: DataView[] = [];
  for (let i = 0; i < v.getUint16(56, true); i++) {
    const ph = phoff + 56 * i;
    if (v.getUint32(ph, true) !== 4) continue;
    const start = Number(v.getBigUint64(ph + 8, true)), end = start + Number(v.getBigUint64(ph + 32, true));
    for (let at = start; at < end;) {
      const namesz = v.getUint32(at, true), descsz = v.getUint32(at + 4, true), desc = at + 12 + ((namesz + 3) & ~3);
      if (v.getUint32(at + 8, true) === type) found.push(new DataView(file.buffer, file.byteOffset + desc, descsz));
      at = desc + ((descsz + 3) & ~3);
    }
  }
  return found;
}

describe('writeCore', () => {
  test('writes the core of a process a signal killed, with its registers at the fault', async ({ module }) => {
    let core = null as { file: Uint8Array; inOrder: boolean } | null;
    const r = await run(options(module, { ended: (session, result) => { if (result.kind === 'signal') core = collect(session, result.pid); } }));
    expect(r).toMatchObject({ kind: 'signal', signal: 'SIGSEGV' });
    expect(core!.inOrder).toBe(true);
    const v = new DataView(core!.file.buffer);
    expect([v.getUint32(0), v.getUint16(16, true), v.getUint16(18, true)]).toEqual([0x7f454c46, 4, 183]);
    const [prstatus] = notes(core!.file, 1);
    expect(prstatus.getUint32(0, true)).toBe(11);                           // si_signo
    expect(prstatus.getBigUint64(112 + 8 * 20, true)).toBe(0x1234n);       // x20
    expect(prstatus.getBigUint64(112 + 8 * 32, true)).toBe(0x400078n + 8n);   // pc: the store
    const [siginfo] = notes(core!.file, 0x53494749);
    expect(siginfo.getBigUint64(16, true)).toBe(8n);                        // si_addr
  });

  test('reports unsupported ARM EABI thread state when writing a core', async ({ module }) => {
    using session = await start(options(module, { elf: armElf }));
    expect(() => session.writeCore(100, () => {})).toThrow(/ARM EABI/);
  });

  test('refuses a process the run does not have, and throws what the sink throws', async ({ module }) => {
    using session = await start(options(module));
    expect(() => session.writeCore(99, () => {})).toThrow(RangeError);
    const failure = new Error('the disk is full');
    let pieces = 0;
    expect(() => session.writeCore(100, () => { if (++pieces === 2) throw failure; })).toThrow(failure);
    expect(pieces).toBe(2);
    expect(collect(session, 100).file.length).toBeGreaterThan(4096);
  });
});

// x20 = 42; x1 = 0x80000; loop: subs x1, x1, #1; b.ne loop; exit_group(x20).
const COUNT_DOWN = tinyElf([movz(20, 42), 0xd2a00101, 0xf1000421, 0x54ffffe1, 0xaa1403e0, movz(8, 94), 0xd4000001]);
// A core file in memory, read as `start` asks, with the bytes it was asked for.
function inMemory(file: Uint8Array): CoreFile & { asked: number } {
  const core = { size: file.length, asked: 0, read: (offset: bigint, length: number) => {
    core.asked += length;
    return file.slice(Number(offset), Number(offset) + length);
  } };
  return core;
}

test.for([false, true])('monotonicPassthrough = %s across a snapshot and a core restart', async (monotonicPassthrough, { loaded }) => {
  const clock = (seconds: number) => Object.assign(memoryHost(), { clock: () => BigInt(seconds) * 1_000_000_000n });
  const host = clock(5);
  using session = await start({ ...loaded, host, elf: BOOTTIME, argv: ['guest'], monotonicPassthrough });
  host.clock = () => 8_000_000_000n;
  const core = inMemory(collect(session, 100).file);
  using restored = await restore({ ...loaded, snapshot: session.snapshot(), host: clock(42) });
  using resumed = await start({ ...loaded, core, host: clock(42), monotonicPassthrough });
  expect(session.step()).toMatchObject({ kind: 'exit', code: monotonicPassthrough ? 8 : 3 });
  for (const run of [restored, resumed]) expect(run.step()).toMatchObject({ kind: 'exit', code: monotonicPassthrough ? 42 : 3 });
});

describe('start with core', () => {
  replayTest('replays the original core reads even after the backing bytes change', async ({ loaded }) => {
    using source = await start({ ...loaded, elf: COUNT_DOWN, argv: ['guest'], host: memoryHost() });
    expect(source.step(10000)).toEqual({ kind: 'yield' });
    const { file } = collect(source, 100);
    const core = inMemory(file), host = record(memoryHost());
    using session = await start({ ...loaded, host, core });
    expect(session.step()).toEqual({ kind: 'exit', code: 42 });
    const past = replay(host.tape());
    using loadedCore = await past.seekTo({ ...loaded, core }, { step: 0 });
    const branch = record(memoryHost());
    using continued = await restore({ ...loaded, snapshot: past.checkpoint(loadedCore).snapshot, host: branch });
    expect(continued.step()).toEqual({ kind: 'exit', code: 42 });
    const asked = core.asked;
    file.fill(0);
    const reader = replay(host.tape());
    using again = await start({ ...loaded, host: reader, core });
    expect(reader.play(again)).toEqual({ kind: 'exit', code: 42 });
    expect(core.asked).toBe(asked);
  });

  test('starts the last child of a run with 65 live processes', async ({ loaded }) => {
    const memoryBytes = 6 << 20;
    using session = await start({ ...loaded, host: memoryHost(), elf: WAITING_FAMILY, argv: ['guest'], memoryBytes, waitForSignal: true });
    expect(session.step().kind).toBe('wait');
    const core = inMemory(collect(session, 164).file);
    using resumed = await start({ ...loaded, host: memoryHost(), memoryBytes, core, waitForSignal: true });
    expect(resumed.memoryReport().processes.map(p => p.pid)).toEqual([164]);
    expect(resumed.sendSignal('SIGTERM')).toBe(true);
    expect(await drive(resumed)).toMatchObject({ kind: 'signal', signal: 'SIGTERM' });
  });

  test('goes on from the core of a run where it was written', async ({ module }) => {
    let file: Uint8Array;
    {
      using session = await start(options(module, { elf: COUNT_DOWN }));
      expect(await drive(session, { budget: 10000 })).toEqual({ kind: 'yield' });
      file = collect(session, 100).file;
    }
    const core = inMemory(file);
    using resumed = await start({ module, fingerprint: moduleFingerprint, core, host: memoryHost() });
    expect(core.asked).toBeLessThan(65536);   // the headers and the notes: the pages come when the guest touches them
    expect(await drive(resumed)).toEqual({ kind: 'exit', code: 42 });
    expect(core.asked).toBeLessThan(file.length);
  });

  test('refuses a file that is no core, and a core whose reads fail, by name', async ({ module }) => {
    await expect(start({ module, fingerprint: moduleFingerprint, core: inMemory(new Uint8Array(100)), host: memoryHost() })).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
    let file: Uint8Array;
    {
      using session = await start(options(module, { elf: COUNT_DOWN }));
      file = collect(session, 100).file;
    }
    const failing = { size: file.length, read: () => { throw new Error('the disk is gone'); } };
    await expect(start({ module, fingerprint: moduleFingerprint, core: failing, host: memoryHost() })).rejects.toMatchObject({ code: 'ERR_ARMUSER_HOST' });
    await expect(start({ module, fingerprint: moduleFingerprint, core: { size: -1, read: failing.read }, host: memoryHost() })).rejects.toThrow(TypeError);
  });
});
