// Session.writeCore (include/armuser/diagnostics.h, "Core file") through the JavaScript API: the pieces come in order and make an ELF core file with the
// registers of the thread at its fault, a process the call does not know is refused, and what the sink throws is what the call throws.
// tests/unit/linux/core_file.cpp has the rules of the format.
import { beforeAll, describe, expect, test } from 'vitest';
import { run, start, type RunOptions, type Session } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { memoryHost } from '@armuser/linux/host-memory';
import { movz, tinyElf } from '../../../tests/support/guest.ts';
import { shippedModule } from './module.ts';

let module: WebAssembly.Module;
beforeAll(async () => { module = await shippedModule(); });

// x20 = 0x1234; str xzr, [x9] with x9 = 8: SIGSEGV at the third word.
const FAULT = tinyElf([movz(20, 0x1234), movz(9, 8), 0xf900013f]);
const options = (more: Partial<RunOptions> = {}): RunOptions => ({ module, fingerprint: moduleFingerprint, elf: FAULT, argv: ['guest'], host: memoryHost(), ...more });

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
  test('writes the core of a process a signal killed, with its registers at the fault', async () => {
    let core = null as { file: Uint8Array; inOrder: boolean } | null;
    const r = await run(options({ ended: (session, result) => { if (result.kind === 'signal') core = collect(session, result.pid); } }));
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

  test('refuses a process the run does not have, and throws what the sink throws', async () => {
    const session = await start(options());
    try {
      expect(() => session.writeCore(99, () => {})).toThrow(RangeError);
      const failure = new Error('the disk is full');
      let pieces = 0;
      expect(() => session.writeCore(100, () => { if (++pieces === 2) throw failure; })).toThrow(failure);
      expect(pieces).toBe(2);
      // The session goes on as it was.
      expect(collect(session, 100).file.length).toBeGreaterThan(4096);
    } finally {
      session.free();
    }
  });
});
