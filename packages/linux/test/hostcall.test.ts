// Host calls through the JavaScript API (include/armuser/linux.h, "Host calls"): the guest calls the embedder, the embedder calls a function of the guest and
// copies its memory by address, and a snapshot taken while a thread is parked goes on in a new instance to the same result. The guests are a few instructions
// each, assembled here: what is tested is the API, and tests/unit/linux/hostcall.cpp has the rules of the layer.
import { afterEach, beforeAll, beforeEach, describe, expect, test } from 'vitest';
import { HOSTCALL_REGION_LO, drive, restore, run, start, type HostcallEvent, type RunOptions, type Session } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { compactPageSource, sparse } from '@armuser/linux/snapshot';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { shippedModule } from './module.ts';

let module: WebAssembly.Module;
beforeAll(async () => { module = await shippedModule(); });

const REGION = HOSTCALL_REGION_LO;
const CALL = 16, RETURN = 32;   // what two addresses of the region mean here
const ENTRY = 0x400078;
const hostcall = (slot: number): number[] => [movz(16, slot), 0xf2d00010, 0xd63f0200];   // mov x16, #slot; movk x16, #0x8000, lsl #32; blr x16
const exit = [movz(8, 94), SVC];   // exit_group with x0 as the status
// main: exit(host(40, 2)); then load(p), which returns the word at p
const program = tinyElf([movz(0, 40), movz(1, 2), ...hostcall(CALL), ...exit, 0xf9400000, 0xd65f03c0]);
const LOAD = ENTRY + 4 * 7;
const refuses = (code: string, message: RegExp) => expect.objectContaining({ name: 'ArmuserError', code, message: expect.stringMatching(message) });

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const hosts = hostFactory(kind);
  const options = (more: Partial<RunOptions> = {}): RunOptions => ({ module, fingerprint: moduleFingerprint, elf: program, argv: ['guest'], host: hosts(), hostcallRegionSize: 4096, ...more });
  const sessions: Session[] = [];
  const begin = async (more: Partial<RunOptions> = {}): Promise<Session> => { const s = await start(options(more)); sessions.push(s); return s; };
  afterEach(() => { for (const s of sessions.splice(0)) s.free(); });

  describe('drive', () => {
    test('hands each host call to the function that answers it', async () => {
      const seen: number[][] = [];
      const r = await run(options({
        hostcall: (event) => {
          seen.push([event.pid, event.tid, event.addr - REGION]);
          event.state!.setX(0, event.state!.x(0) + event.state!.x(1));
        },
      }));
      expect(r).toEqual({ kind: 'exit', code: 42 });
      expect(seen).toEqual([[100, 100, CALL]]);
    });

    // A guest that maps 64 MiB, which get memory at their first touch, and passes the address to the host. The host writes them all: the module gives
    // them memory, which grows the memory of the module, and the registers of the event are still the thread's afterwards.
    test('leaves the registers of a host call usable after a copy that grows the memory of the module', async () => {
      const mapping = [movz(0, 0), 0xd2a08001, movz(2, 3), movz(3, 0x22), 0x92800004, movz(5, 0), movz(8, 222), SVC];   // mmap(0, 64 MiB, RW, private anonymous, -1, 0)
      let grew: boolean | null = null;
      const r = await run(options({
        elf: tinyElf([...mapping, ...hostcall(CALL), ...exit]),
        hostcall: (event, session) => {
          const before = event.state!.bytes.buffer;
          session.memWrite(event.pid, event.state!.x(0), new Uint8Array(64 << 20).fill(1));
          grew = event.state!.bytes.buffer !== before;
          event.state!.setX(0, event.state!.x(0) === 0n ? 1 : 7);
        },
      }));
      expect(grew).toBe(true);
      expect(r).toEqual({ kind: 'exit', code: 7 });
    });

    // A guest that computes 2^21 instructions between two host calls, until the host answers 1: each step that ends in a host call ran the guest first, so
    // the budget of drive, 2^24, ends the run after a few calls, not after 2^24 / 1024 of them.
    test('counts what the guest ran before each host call in its budget', async () => {
      const words = [0xd2a00209, 0xf1000529, 0x54ffffe1, ...hostcall(CALL), 0xb4ffff40, ...exit];   // movz x9, #0x10, lsl #16; subs x9, x9, #1; b.ne; call; cbz x0, back to the movz
      let calls = 0;
      const r = await run(options({ elf: tinyElf(words), budget: 1 << 24, hostcall: (event) => { calls++; event.state!.setX(0, calls >= 100 ? 1 : 0); } }));
      expect(r).toEqual({ kind: 'yield' });
      expect(calls).toBeGreaterThanOrEqual(4);
      expect(calls).toBeLessThanOrEqual(8);
    });
  });

  test('a guest that calls the host stops a run that has no function for it', async () => {
    await expect(run(options())).resolves.toEqual({ kind: 'stop', reason: 'host', message: 'the guest called the host at 0x800000000010 and the run has no hostcall function', pid: 100 });
  });

  test('a guest that calls the host in a run without a region faults there', async () => {
    await expect(run(options({ hostcallRegionSize: 0 }))).resolves.toMatchObject({ kind: 'signal', signo: 11 });
  });

  describe('a session started with a region', () => {
    test('has no host call event before the first one', async () => {
      expect((await begin()).hostcall()).toBeNull();
    });
  });

  describe('a session parked at its first host call', () => {
    let session: Session;
    beforeEach(async () => { session = await begin(); });
    const park = () => session.step(0);
    const sp = () => session.hostcallState(100)!.sp;

    test('ends the step with the thread and the address', () => {
      expect(park()).toEqual({ kind: 'hostcall', pid: 100, tid: 100, addr: REGION + CALL });
    });

    test('has the event, and the registers of the thread as the call left them', () => {
      park();
      const event = session.hostcall() as HostcallEvent;
      expect([event.pid, event.tid, event.addr]).toEqual([100, 100, REGION + CALL]);
      expect(session.hostcallState(100)!.x(0)).toBe(40n);
    });

    test('has no registers for a thread that is not parked', () => {
      park();
      expect(session.hostcallState(101)).toBeNull();
    });

    test('writes guest memory by address and reads it back', () => {
      park();
      const at = sp() - 16n, back = new Uint8Array(8);
      expect(session.memWrite(100, at, Uint8Array.of(1, 2, 3, 4, 5, 6, 7, 8))).toBe(8);
      expect(session.memRead(100, at, back)).toBe(8);
      expect([...back]).toEqual([1, 2, 3, 4, 5, 6, 7, 8]);
    });

    test('reads nothing below the first guest address', () => {
      park();
      expect(session.memRead(100, 0x1000, new Uint8Array(8))).toBe(0);
    });

    test('refuses a read of a process that is not alive with a RangeError', () => {
      park();
      expect(() => session.memRead(999, sp() - 16n, new Uint8Array(8))).toThrow(expect.objectContaining({ name: 'RangeError', message: expect.stringMatching(/no live process/) }));
    });

    test('calls a function of the guest on the parked thread, which returns to the region, and goes on with the result', () => {
      park();
      let st = session.hostcallState(100)!;
      const pc = st.pc, lr = st.x(30), top = st.sp, at = top - 16n;
      session.memWrite(100, at, Uint8Array.of(1, 2, 3, 4, 5, 6, 7, 8));
      st.sp = at;
      st.setX(0, at);
      st.pc = BigInt(LOAD);
      st.setX(30, REGION + RETURN);
      expect(session.step(0)).toEqual({ kind: 'hostcall', pid: 100, tid: 100, addr: REGION + RETURN });
      expect(session.hostcall()!.addr).toBe(REGION + RETURN);
      st = session.hostcallState(100)!;
      expect(st.x(0)).toBe(0x0807060504030201n);
      st.sp = top;
      st.pc = pc;
      st.setX(30, lr);
      st.setX(0, 7);
      expect(session.step(0)).toEqual({ kind: 'exit', code: 7 });
    });

    test('has no parked thread once the run has ended', () => {
      park();
      session.hostcallState(100)!.setX(0, 3);
      expect(session.step(0)).toEqual({ kind: 'exit', code: 3 });
      expect(session.hostcallState(100)).toBeNull();
    });

    test('leaves a held thread parked while the run waits for the embedder', () => {
      park();
      expect(session.hostcallHold(100)).toBe(true);
      expect(session.step(0)).toEqual({ kind: 'wait', timeoutNs: null });
    });

    test('lets a resumed thread go on from its registers, and a second resume finds it not parked', () => {
      park();
      session.hostcallHold(100);
      session.step(0);
      session.hostcallState(100)!.setX(0, 9);
      expect(session.hostcallResume(100)).toBe(true);
      expect(session.hostcallResume(100)).toBe(false);
      expect(session.step(0)).toEqual({ kind: 'exit', code: 9 });
    });
  });

  // A snapshot taken at the first host call: both the session and its restore hold the same event, and answer it to the same result.
  describe('a snapshot taken while a thread is parked', () => {
    let session: Session, restored: Session;
    beforeEach(async () => {
      session = await begin();
      session.step(0);
      restored = await restore({ module, fingerprint: moduleFingerprint, host: hosts(), snapshot: sparse(session.snapshot()) });
      sessions.push(restored);
    });

    test.each([['the session that took it', () => session], ['the restored session', () => restored]])('goes on in %s to the same result', (_, of) => {
      const s = of();
      const event = s.hostcall() as HostcallEvent;
      expect([event.pid, event.tid, event.addr, event.state!.x(0), event.state!.x(1)]).toEqual([100, 100, REGION + CALL, 40n, 2n]);
      event.state!.setX(0, 11);
      expect(s.step(0)).toEqual({ kind: 'exit', code: 11 });
    });
  });

  // A compact snapshot keeps the region and the parked thread (linux.h, "Host calls"). A copy reaches the pages of the source as a system call does: a
  // page source that gives a page at once answers it, and a restore that fetches its pages (fetchPages) refuses it by name, since a copy fetches nothing.
  // The guest itself fetches what it touches, and its return to the region is one more host call of the restored run.
  describe('a compact snapshot taken while a thread is parked', () => {
    let session: Session, given: Session, fetched: Session;
    let at: bigint, pc: bigint, lr: bigint, top: bigint;
    beforeEach(async () => {
      session = await begin({ compactReserveBytes: 64 << 20 });
      session.step(0);
      const st = session.hostcallState(100)!;
      at = st.sp - 16n; pc = st.pc; lr = st.x(30); top = st.sp;
      session.memWrite(100, at, Uint8Array.of(42, 0, 0, 0, 0, 0, 0, 0));
      const compact = session.compactSnapshot();
      const source = compactPageSource(compact);
      const head = { format: compact.format, head: compact.head };
      fetched = await restore({ module, fingerprint: moduleFingerprint, host: hosts(), snapshot: head, fetchPages: async (block, page, count) => source(block, page, count) as Uint8Array });
      given = await restore({ module, fingerprint: moduleFingerprint, host: hosts(), snapshot: head, pageSource: source });
      sessions.push(fetched, given);
    });

    // The guest loads the word at its own sp - 16, returns to the region, and exits with what it loaded.
    const answer = (event: HostcallEvent) => {
      const s = event.state!;
      if (event.addr === REGION + CALL) {
        s.sp = at;
        s.setX(0, at);
        s.pc = BigInt(LOAD);
        s.setX(30, REGION + RETURN);
        return;
      }
      expect(event.addr).toBe(REGION + RETURN);
      s.sp = top;
      s.pc = pc;
      s.setX(30, lr);
    };

    test.each([
      ['memRead', (word: Uint8Array) => fetched.memRead(100, at, word)],
      ['memWrite', (word: Uint8Array) => fetched.memWrite(100, at, word)],
    ])('%s is refused by name where the pages are fetched, since a copy fetches nothing', (_, copy) => {
      expect(() => copy(new Uint8Array(8))).toThrow(refuses('ERR_ARMUSER_UNIMPL', /the page source did not give a page at 0x[0-9a-f]+ at once: a copy fetches nothing/));
    });

    test.each([['the session that took it', () => session], ['the restore with a page source', () => given]])('copies guest memory in %s', (_, of) => {
      const word = new Uint8Array(8);
      expect(of().memRead(100, at, word)).toBe(8);
      expect(word[0]).toBe(42);
    });

    test.each([
      ['the session that took it', () => session],
      ['the restore with a page source', () => given],
      ['the restore that fetches its pages', () => fetched],
    ])('goes on in %s: drive answers the event the snapshot was taken at', async (_, of) => {
      const s = of();
      const event = s.hostcall() as HostcallEvent;
      expect([event.pid, event.tid, event.addr]).toEqual([100, 100, REGION + CALL]);
      answer(event);
      await expect(drive(s, { hostcall: answer })).resolves.toEqual({ kind: 'exit', code: 42 });
    });
  });
});
