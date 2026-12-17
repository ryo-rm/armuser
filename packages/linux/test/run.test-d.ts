// What an embedder writes against `run`, `start` and a session: the options, the outcomes by kind, the stepping, the waits for the host and the host calls.
import { describe, expectTypeOf, test } from 'vitest';
import {
  HOSTCALL_REGION_LO, start, run, restore,
  type AotPage, type CompiledCodeOptions, type DriveOptions, type Host, type HostcallEvent, type JitStats, type HostcallState, type Outcome, type RunOutcome, type Session, type Snapshot, type StartOptions, type StopReason,
} from '@armuser/linux';
import { moduleOptions } from '@armuser/linux/host-node';
import { memoryHost } from '@armuser/linux/host-memory';
import { aotModuleFingerprint, jitModuleFingerprint } from '@armuser/linux/fingerprint';
import type { CpuState } from '@armuser/core';

declare const bytes: Uint8Array<ArrayBuffer>;
declare const elf: Uint8Array;
declare const host: Host;
declare const session: Session;
declare const snapshot: Snapshot;
declare const outcome: Outcome;
const options: StartOptions = { module: bytes, elf, argv: ['prog'], env: ['A=1'], host, memoryBytes: 16 << 20 };

describe('run', () => {
  test('takes the options of a start and of a drive, and promises a run outcome', () => {
    expectTypeOf(run({ ...options, budget: 1000, signal: new AbortController().signal })).resolves.toEqualTypeOf<RunOutcome>();
  });

  test('narrows an outcome on kind to the members of that kind', () => {
    expectTypeOf<Extract<RunOutcome, { kind: 'exit' }>>().toEqualTypeOf<{ kind: 'exit'; code: number }>();
    expectTypeOf<Extract<RunOutcome, { kind: 'signal' }>>().toHaveProperty('signal').toEqualTypeOf<string>();
    expectTypeOf<Extract<RunOutcome, { kind: 'signal' }>>().toHaveProperty('signo').toEqualTypeOf<number>();
    expectTypeOf<Extract<RunOutcome, { kind: 'signal' }>>().toHaveProperty('pid').toEqualTypeOf<number>();
    expectTypeOf<Extract<RunOutcome, { kind: 'signal' }>>().toHaveProperty('message').toEqualTypeOf<string>();
    expectTypeOf<Extract<RunOutcome, { kind: 'signal' }>>().toHaveProperty('coreDumped').toEqualTypeOf<boolean>();
    expectTypeOf<Extract<RunOutcome, { kind: 'stop' }>>().toHaveProperty('reason').toEqualTypeOf<StopReason>();
    expectTypeOf<Extract<RunOutcome, { kind: 'stop' }>>().toHaveProperty('message').toEqualTypeOf<string>();
    expectTypeOf<Extract<RunOutcome, { kind: 'stop' }>>().toHaveProperty('pid').toEqualTypeOf<number>();
    expectTypeOf<Extract<RunOutcome, { kind: 'yield' }>>().toEqualTypeOf<{ kind: 'yield' }>();
  });
});

describe('start', () => {
  test('promises a session', () => {
    expectTypeOf(start(options)).resolves.toEqualTypeOf<Session>();
  });

  // A build of the package without the modules with compiled code exports their fingerprints as undefined, which the option takes as none.
  test('takes the fingerprint of a module with compiled code, which a build may lack', () => {
    expectTypeOf(jitModuleFingerprint).toEqualTypeOf<string | undefined>();
    expectTypeOf(aotModuleFingerprint).toEqualTypeOf<string | undefined>();
    void start({ ...options, module: new WebAssembly.Module(bytes), fingerprint: jitModuleFingerprint, jit: {} });
  });

  test('takes the module as a URL, a Response or a compiled module with its fingerprint', () => {
    void start({ ...options, module: 'https://example.invalid/armuser_linux.wasm' });
    void start({ ...options, module: new Response(bytes) });
    void start({ ...options, module: new WebAssembly.Module(bytes), fingerprint: '0'.repeat(64) });
  });

  test('takes the URL of a generated Emscripten module for a new run only', () => {
    const glue = moduleOptions('armuser_linux_emscripten.mjs');
    expectTypeOf(glue.glue).toEqualTypeOf<URL>();
    const guest = { elf, host, argv: ['prog'] };
    void start({ ...guest, ...glue });
    void run({ ...guest, ...moduleOptions(new URL('file:///test/module.wasm')) });
    // @ts-expect-error the two module sources are mutually exclusive
    void start({ ...options, ...glue });
    // @ts-expect-error restore requires the plain module
    void restore({ ...glue, host, snapshot });
    // @ts-expect-error an imported factory is not a module URL
    void start({ ...guest, glue: async () => ({}) });
  });

  test('does not take a call without a host', () => {
    // @ts-expect-error a start needs a host
    void start({ module: bytes, elf, argv: [] });
  });
});

describe('a session', () => {
  test('steps by a number of instructions, and by the default', () => {
    expectTypeOf(session.step(1000)).toEqualTypeOf<Outcome>();
    expectTypeOf(session.step()).toEqualTypeOf<Outcome>();
  });

  test('does not step by a string', () => {
    // @ts-expect-error step takes a number of instructions
    session.step('1000');
  });

  test('says for how long a guest waits for the host, and waits as the host does', async () => {
    const fed = memoryHost({ sleep: false });
    if (outcome.kind === 'wait') {
      expectTypeOf(outcome.timeoutNs).toEqualTypeOf<number | null>();
      session.notify();
      await fed.wait(outcome.timeoutNs, new AbortController().signal);
      await session.wait(new AbortController().signal);
    }
  });

  test('supplies what a fetch outcome wants', async () => {
    if (outcome.kind === 'fetch') await session.supply();
  });
});

describe('a host call', () => {
  test('names the thread, and its registers have the members of the core\'s CpuState', () => {
    if (outcome.kind !== 'hostcall') return;
    expectTypeOf(outcome).toMatchObjectType<{ pid: number; tid: number; addr: number }>();
    const event = session.hostcall();
    expectTypeOf(event).toEqualTypeOf<HostcallEvent | null>();
    expectTypeOf(session.hostcallState(0)).toEqualTypeOf<HostcallState | null>();
    expectTypeOf<HostcallState>().toExtend<CpuState>();
    expectTypeOf<HostcallState['bytes']>().toEqualTypeOf<DataView>();
    expectTypeOf(HOSTCALL_REGION_LO).toBeNumber();
  });

  test('copies memory by address, and holds and resumes a thread', () => {
    const word = new Uint8Array(8);
    expectTypeOf(session.memRead(1, 0n, word)).toBeNumber();
    expectTypeOf(session.memWrite(1, 0n, word)).toBeNumber();
    expectTypeOf(session.hostcallHold(1)).toBeBoolean();
    expectTypeOf(session.hostcallResume(1)).toBeBoolean();
  });

  test('is answered by the function of a drive, which sets a register of the event', () => {
    expectTypeOf<NonNullable<DriveOptions['hostcall']>>().parameters.toEqualTypeOf<[HostcallEvent, Session]>();
    void run({ ...options, hostcallRegionSize: 4096, hostcall: (event, s) => { event.state?.setX(0, s.hostcall()?.tid ?? 0); } });
  });
});

describe('compiled code', () => {
  test('is options of a start and of a restore, and a session reads its counters', () => {
    expectTypeOf<StartOptions>().toMatchTypeOf<CompiledCodeOptions>();
    expectTypeOf<CompiledCodeOptions['jit']>().toEqualTypeOf<{ threshold?: number; maxCodeBytes?: number; groupPages?: boolean } | undefined>();
    expectTypeOf<CompiledCodeOptions['aot']>().toEqualTypeOf<WebAssembly.Module[] | undefined>();
    expectTypeOf<NonNullable<CompiledCodeOptions['aotRecord']>>().parameters.toEqualTypeOf<[AotPage]>();
    expectTypeOf<NonNullable<CompiledCodeOptions['compile']>>().returns.toEqualTypeOf<WebAssembly.Module>();
    const pages: string[] = [];
    void start({ ...options, jit: { threshold: 64 }, aotRecord: (page) => { pages.push(page.key); }, compile: (b) => new WebAssembly.Module(b as Uint8Array<ArrayBuffer>) });
    void restore({ module: bytes, host, snapshot, jit: { maxCodeBytes: 1 << 20 }, aot: [] });
    expectTypeOf(session.jitStats()).toEqualTypeOf<JitStats>();
    expectTypeOf<JitStats>().toHaveProperty('pagesCompiled').toBeNumber();
  });
});

test('supports synchronous disposal', () => {
  expectTypeOf<Session>().toExtend<Disposable>();
});
