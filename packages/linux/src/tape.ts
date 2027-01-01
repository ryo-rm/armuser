import type { HostcallState, Outcome, RunOutcome, Session, StartOptions, Termios2 } from './armuser.js';
import type { Terminal } from './devices/terminal.js';
import type { Host, DriveHooks, IoctlCall, KillCall, ProcessExit } from './host.js';
import { ArmuserError, HostError } from './error.js';
import { deviceChoices } from './stdio.js';

export const TAPE_FORMAT = 1;

type Table = Host & DriveHooks;
type Hook = keyof Table;
type Argument = number | bigint | Uint8Array | null | KillCall | ProcessExit | Omit<IoctlCall, 'read' | 'write'> | Parameters<Required<DriveHooks>['supplyFile']>[0];
type Copy = { kind: 'read' | 'write'; addr: bigint; bytes: Uint8Array; result: number };
type Answer = { result: number | bigint | null } | { error: string };
type Call = {
  kind: 'host';
  name: Hook | 'core';
  args: Argument[];
  buffers: Uint8Array[];
  copies?: Copy[];
} & Answer;

type Action =
  | { kind: 'sendSignal'; args: Parameters<Session['sendSignal']> }
  | { kind: 'notify' }
  | { kind: 'installFd'; args: Parameters<Session['installFd']> }
  | { kind: 'memWrite'; args: Parameters<Session['memWrite']> }
  | { kind: 'hostcallHold' | 'hostcallResume'; tid: number }
  | { kind: 'registers'; tid: number; before: Uint8Array; after: Uint8Array }
  | { kind: 'input' | 'ptyWrite'; bytes: Uint8Array }
  | { kind: 'advance'; ms: number }
  | { kind: 'resize' | 'ptyResize'; rows: number; columns: number }
  | { kind: 'ptySetattr'; attributes: Termios2 }
  | { kind: 'ptyClose' }
  | StreamAction;

export type StreamAction =
  | { kind: 'connect'; port: number }
  | { kind: 'connWrite'; handle: number; bytes: Uint8Array }
  | { kind: 'connRead' | 'ptyRead'; handle: number; length: number }
  | { kind: 'shutdown'; handle: number; how: number }
  | { kind: 'connClose'; handle: number };

type Step = { kind: 'step'; budget: number; holdsConnection: boolean; outcome: Outcome | null; charged: number };
type Entry = (Call | Step | { kind: 'drive'; outcome: RunOutcome } | (Action & { result: number | boolean | null; output?: Uint8Array })) & { step: number };
type Config = Omit<StartOptions, 'module' | 'host' | 'fingerprint' | 'elf' | 'path' | 'compile' | 'aotRecord' | 'jit' | 'aot'>;

/** Module and program identities, options with defaults applied, and the host functions present at start. */
export interface TapeHeader {
  engine: 'interpreter';
  fingerprint: string;
  width: 32 | 64;
  budget?: number;
  otherWidthFingerprint?: string;
  program: { elf: string } | { path: string } | { core: bigint };
  config: Config;
  hooks: Hook[];
}

/** A structured-cloneable run. Step zero precedes the first call of step. */
export interface Tape {
  format: typeof TAPE_FORMAT;
  header: TapeHeader;
  entries: Entry[];
  steps: number;
}

export interface Recording extends Host, DriveHooks {
  /** A copy between steps or after free. Replay repeats the budgets and checks the outcome and charge of each step. */
  tape(): Tape;
  /** Use this handle for input, resize and advance of a device on the recorded host. */
  terminal(device: Terminal): Terminal;
}

export interface Replay extends Host, DriveHooks {
  /** Run the recorded steps once with the session started on this host. Return the last step or drive outcome, or null for neither.
   * Repeat any final inspections that call the host, such as writeCore, before freeing the session. A mismatch or an
   * unconsumed tail at free throws an ArmuserError with code ERR_ARMUSER_DIVERGENCE. */
  play(session: Session): Outcome | null;
}

// A buffer in these positions receives bytes. Every other buffer is a request, including the entire attempted write on EAGAIN.
const outputs = {
  read: [1], write: [], seek: [], close: [], open: [], stat: [2], fstat: [1], readdir: [1], clock: [], random: [0],
  mkdir: [], unlink: [], rename: [], utimens: [], readlink: [1], sleep: [], chmod: [], fchmod: [], chown: [], fchown: [],
  symlink: [], link: [], ftruncate: [], statfs: [1], poll: [], connect: [], connectStatus: [], shutdown: [], openDatagram: [],
  sendto: [], recvfrom: [1, 2], ioctl: [], mappable: [], kill: [], jobChange: [], processExit: [], wait: [], supplyFile: [], core: [1],
} satisfies Record<Hook | 'core', number[]>;

function hook(key: string): key is Hook {
  return key !== 'core' && Object.hasOwn(outputs, key);
}

function json(value: unknown): string {
  return JSON.stringify(value, (_, v: unknown) => {
    if (typeof v === 'bigint') return { $bigint: String(v) };
    if (v instanceof Uint8Array) return { $bytes: Array.from(v) };
    return v;
  });
}

/** UTF-8 JSON. Integers wider than a Number and byte strings have distinct tags. */
export function encodeTape(tape: Tape): Uint8Array {
  return new TextEncoder().encode(json(tape));
}

function malformed(): never {
  throw new ArmuserError('ERR_ARMUSER_FORMAT', 'malformed or unsupported Linux tape');
}

function check(tape: Tape): Tape {
  if (tape?.format !== TAPE_FORMAT || !Number.isSafeInteger(tape.steps) || tape.steps < 0 || !Array.isArray(tape.entries) ||
      !Array.isArray(tape.header?.hooks) || !tape.header.hooks.every(hook) || tape.header.engine !== 'interpreter' ||
      ![32, 64].includes(tape.header.width) || !/^[0-9a-f]{64}$/.test(tape.header.fingerprint) ||
      !tape.header.program || !Array.isArray(tape.header.config?.argv)) malformed();
  for (const e of tape.entries) {
    if (!Number.isSafeInteger(e?.step) || e.step < 0 || typeof e.kind !== 'string') malformed();
    if (e.kind === 'step' && (!Number.isInteger(e.budget) || e.budget < 0 || e.budget > 0xffffffff || typeof e.holdsConnection !== 'boolean')) malformed();
    if (e.kind === 'host') {
      if (!Object.hasOwn(outputs, e.name) || !Array.isArray(e.args) || !Array.isArray(e.buffers) || !e.buffers.every((b) => b instanceof Uint8Array)) malformed();
      if ('error' in e) {
        if (typeof e.error !== 'string') malformed();
      } else if (e.name === 'clock' || e.name === 'seek') {
        if (typeof e.result !== 'bigint') malformed();
      } else if (e.result !== null && !Number.isInteger(e.result)) malformed();
      if (e.copies !== undefined && (!Array.isArray(e.copies) || !e.copies.every((c) => typeof c.addr === 'bigint' && c.bytes instanceof Uint8Array))) malformed();
    } else if (e.kind === 'connRead' || e.kind === 'ptyRead') {
      if (!Number.isSafeInteger(e.length) || e.length < 0) malformed();
    } else if (e.kind === 'connWrite' || e.kind === 'ptyWrite' || e.kind === 'input') {
      if (!(e.bytes instanceof Uint8Array)) malformed();
    } else if (e.kind === 'registers') {
      if (!(e.before instanceof Uint8Array) || !(e.after instanceof Uint8Array)) malformed();
    }
  }
  return tape;
}

/** Read a tape made by encodeTape. */
export function decodeTape(bytes: Uint8Array): Tape {
  try {
    return check(JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(bytes), (_, value) => {
      if (value && typeof value === 'object') {
        if ('$bigint' in value) return BigInt(value.$bigint);
        if ('$bytes' in value) {
          if (!Array.isArray(value.$bytes) || !value.$bytes.every((n: number) => Number.isInteger(n) && n >= 0 && n <= 255)) malformed();
          return Uint8Array.from(value.$bytes);
        }
      }
      return value;
    }));
  } catch { return malformed(); }
}

export function unsupported(what: string): never {
  throw new ArmuserError('ERR_ARMUSER_UNIMPL', `Linux tapes cannot reproduce ${what}`);
}

function bytes(state: HostcallState): Uint8Array {
  const v = state.bytes;
  return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
}

function written(name: Call['name'], index: number, buf: Uint8Array, result: number | bigint | null): number {
  if (typeof result === 'number' && result < 0) return 0;
  const partial = name === 'read' || name === 'readdir' || name === 'readlink' || (name === 'recvfrom' && index === 2);
  return partial ? Math.min(buf.length, Number(result)) : buf.length;
}

type Stream = (action: StreamAction) => { result: number; output?: Uint8Array };

export class Log {
  readonly live?: Table;
  private readonly hooks: Hook[];
  private readonly other?: string;
  readonly entries: Entry[];
  private header?: TapeHeader;
  session?: Session;
  stream?: Stream;
  private index = 0;
  private step = 0;
  private count = 0;
  private phase: 'ready' | 'playing' | 'played' | 'closed' | 'failed' = 'ready';
  held = false;
  private readonly states = new Map<number, { state: HostcallState; before: Uint8Array }>();

  constructor(source: { host: Table; other?: string } | { tape: Tape }) {
    if ('host' in source) {
      this.live = source.host;
      this.other = source.other;
      if (this.other !== undefined && !/^[0-9a-f]{64}$/.test(this.other)) throw new TypeError('otherWidthFingerprint is the SHA-256 of the other interpreter');
      this.hooks = Object.keys(outputs).filter(hook).filter((k) => typeof source.host[k] === 'function');
      this.entries = [];
    } else {
      const { entries, steps, header } = check(structuredClone(source.tape));
      this.header = header;
      this.entries = entries;
      this.hooks = header.hooks;
      this.count = steps;
    }
  }

  private diverged(expected: unknown, actual: unknown): never {
    this.phase = 'failed';
    throw new ArmuserError('ERR_ARMUSER_DIVERGENCE', `step ${this.step}, entry ${this.index}: expected ${json(expected)}, got ${json(actual)}`);
  }

  private match(expected: unknown, actual: unknown): void {
    if (expected === actual) return;
    if (expected instanceof Uint8Array && actual instanceof Uint8Array) {
      if (expected.length !== actual.length) this.diverged(`${expected.length} bytes`, `${actual.length} bytes`);
      for (let i = 0; i < expected.length; i++) {
        if (expected[i] !== actual[i]) this.diverged(`byte ${i} = ${expected[i]}`, `byte ${i} = ${actual[i]}`);
      }
    } else if (Array.isArray(expected) && Array.isArray(actual) && expected.length === actual.length) {
      expected.forEach((v, i) => this.match(v, actual[i]));
    } else if (json(expected) !== json(actual)) this.diverged(expected, actual);
  }

  begin(header: Omit<TapeHeader, 'hooks'>): void {
    if (this.phase !== 'ready' || this.session) throw new ArmuserError('ERR_ARMUSER_STATE', 'a tape host belongs to one run');
    if (this.live) {
      this.header = structuredClone({ ...header, hooks: this.hooks, otherWidthFingerprint: this.other });
    } else {
      const saved = this.header!;
      const print = saved.width === header.width ? saved.fingerprint : saved.otherWidthFingerprint;
      if (print !== header.fingerprint) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', `step 0: tape expects ${print ?? 'no module'} for wasm${header.width}, got ${header.fingerprint}`);
      this.match(saved.program, header.program);
      this.match(saved.config, header.config);
    }
  }

  run(s: Session, budget: number | undefined): RunOutcome | undefined {
    if (this.live) {
      this.header!.budget = budget;
      return;
    }
    this.match(this.header!.budget, budget);
    const outcome = this.play(s);
    if (outcome?.kind === 'exit' || outcome?.kind === 'signal' || outcome?.kind === 'stop' || outcome?.kind === 'yield') return outcome;
    this.diverged('a run outcome', outcome);
  }

  drove(outcome: RunOutcome): void {
    if (this.live) this.entries.push({ kind: 'drive', step: this.step, outcome: structuredClone(outcome) });
  }

  table(): Table {
    const host = Object.fromEntries(this.hooks.map((name) => [name, (...args: Argument[]) => {
      if (name === 'wait' || name === 'supplyFile') {
        const result = this.call(name, [args[0]], () => Reflect.apply(this.live![name]!, this.live, args));
        return Promise.resolve(result);
      }
      return this.call(name, args, () => Reflect.apply(this.live![name]!, this.live, args));
    }])) as unknown as Table;
    logs.set(host, this);
    return host;
  }

  core(read: (offset: bigint, dst: Uint8Array) => number): (offset: bigint, dst: Uint8Array) => number {
    return (offset, dst) => this.call('core', [offset, dst], () => read(offset, dst)) as number;
  }

  private call(name: Call['name'], args: Argument[], invoke: () => unknown): unknown {
    if (this.phase === 'closed' || (this.phase === 'failed' && !this.session)) return this.live ? invoke() : 0;
    if (this.phase === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', 'this tape host has failed');
    const positions: number[] = outputs[name];
    const buffers = positions.map((i) => args[i] as Uint8Array);
    const ioctl = name === 'ioctl' ? args[1] as IoctlCall : undefined;
    const request = args.map((v, i) => {
      if (v instanceof Uint8Array) return positions.includes(i) ? v.length : this.live ? new Uint8Array(v) : v;
      if (ioctl && i === 1) {
        const { pid, tid, request, arg, bits, status } = ioctl;
        return { pid, tid, request, arg, bits, status };
      }
      return this.live && v && typeof v === 'object' ? { ...v } : v;
    });
    if (this.live) {
      const call: Call & { step: number } = { kind: 'host', step: this.step, name, args: request, buffers: [], result: null };
      this.entries.push(call);
      if (ioctl) {
        const copies: Copy[] = call.copies = [];
        const copy = (kind: Copy['kind'], addr: bigint, data: Uint8Array): number => {
          const result = ioctl[kind](addr, data);
          copies.push({ kind, addr, bytes: new Uint8Array(data), result });
          return result;
        };
        args[1] = { ...ioctl, read: (addr, b) => copy('read', addr, b), write: (addr, b) => copy('write', addr, b) } as IoctlCall;
      }
      const failure = (error: unknown): never => {
        if (error instanceof Error && error.name === 'HostError') Object.assign(call, { error: error.message });
        else this.phase = 'failed';
        throw error;
      };
      try {
        const value = invoke();
        if (name === 'wait' || name === 'supplyFile') return Promise.resolve(value).catch(failure);
        call.result = typeof value === 'number' || typeof value === 'bigint' ? value : null;
        call.buffers = buffers.map((b, i) => new Uint8Array(b.subarray(0, written(name, positions[i], b, call.result))));
        return value;
      } catch (error) { return failure(error); }
    }
    const e = this.entries[this.index];
    if (e?.kind !== 'host' || e.name !== name || e.step !== this.step) this.diverged(e ?? 'end of tape', { name, args: request });
    this.match(e.args, request);
    for (const copy of e.copies ?? []) {
      if (!ioctl || (copy.kind !== 'read' && copy.kind !== 'write')) malformed();
      const b = copy.kind === 'read' ? new Uint8Array(copy.bytes.length) : copy.bytes;
      this.match(copy.result, ioctl[copy.kind](copy.addr, b));
      if (copy.kind === 'read' && !copy.result) this.match(copy.bytes, b);
    }
    this.index++;
    if ('error' in e) throw new HostError(e.error);
    if (buffers.length !== e.buffers.length) this.diverged(e.buffers.length, buffers.length);
    for (const [i, buf] of buffers.entries()) {
      const data = e.buffers[i];
      if (data.length !== written(name, positions[i], buf, e.result)) malformed();
      buf.set(data);
    }
    return e.result ?? undefined;
  }

  remember(tid: number, state: HostcallState | null): void {
    if (this.live && state && !this.states.has(tid)) this.states.set(tid, { state, before: bytes(state).slice() });
  }

  registers(resuming?: number): void {
    for (const [tid, { state, before }] of this.states) {
      if (resuming !== undefined && tid !== resuming) continue;
      const after = bytes(state).slice();
      if (before.some((b, i) => b !== after[i])) {
        this.action({ kind: 'registers', tid, before, after });
        before.set(after);
      }
    }
    if (resuming !== undefined) this.states.delete(resuming);
  }

  // Some actions read the clock. Place the action before any host calls it made.
  action(action: Action, result: number | boolean | null = null, output?: Uint8Array, at: number = this.entries.length): void {
    if (!this.live || this.phase !== 'ready') return;
    const entry = { ...action, step: this.step, result, output };
    // A view can cover a small part of a large backing store, including the module's memory.
    if ('bytes' in entry) entry.bytes = new Uint8Array(entry.bytes);
    if (entry.kind === 'memWrite') entry.args[2] = new Uint8Array(entry.args[2]);
    this.entries.splice(at, 0, structuredClone(entry));
  }

  startStep(budget: number, held: boolean): void {
    this.registers();
    this.states.clear();
    if (this.live) {
      this.index = this.entries.length;
      this.entries.push({ kind: 'step', step: this.step, budget, holdsConnection: held, charged: 0, outcome: null });
    } else if (this.phase !== 'playing') this.diverged('play(session)', 'step');
  }

  endStep(outcome: Outcome, charged: number): void {
    if (outcome.kind === 'stop' && outcome.reason === 'memory') {
      this.phase = 'failed';
      unsupported('allocation failures');
    }
    if (this.live) {
      const entry = this.entries[this.index];
      if (entry.kind !== 'step') malformed();
      entry.outcome = structuredClone(outcome);
      entry.charged = charged;
    }
    this.step++;
  }

  private inject(s: Session, a: Action & { output?: Uint8Array }): number | boolean | void {
    switch (a.kind) {
      case 'notify': return s.notify();
      case 'installFd': return s.installFd(...a.args);
      case 'sendSignal': return s.sendSignal(...a.args);
      case 'memWrite': return s.memWrite(...a.args);
      case 'hostcallHold': return s.hostcallHold(a.tid);
      case 'hostcallResume': return s.hostcallResume(a.tid);
      case 'registers': {
        const state = s.hostcallState(a.tid);
        if (!state) this.diverged(`parked thread ${a.tid}`, null);
        this.match(a.before, bytes(state));
        if (a.after.length !== a.before.length) malformed();
        bytes(state).set(a.after);
        return;
      }
      // A device outside the session already gave the guest these inputs through read, ioctl, poll and signals.
      case 'input': case 'resize': case 'advance': return;
      case 'ptyWrite': return s.ptyMaster!.write(a.bytes);
      case 'ptyResize': return s.ptyMaster!.resize(a.rows, a.columns);
      case 'ptySetattr': return s.ptyMaster!.setattr(a.attributes);
      case 'ptyClose': return s.ptyMaster!.close();
      case 'connect': case 'connWrite': case 'connRead': case 'shutdown': case 'connClose': case 'ptyRead': {
        const { result, output } = this.stream!(a);
        this.match(a.output, output);
        return result;
      }
      default: return malformed();
    }
  }

  play(s: Session): Outcome | null {
    if (this.session !== s || this.phase !== 'ready') throw new ArmuserError('ERR_ARMUSER_STATE', 'play needs the session started with this host');
    let last: Outcome | null = null;
    this.phase = 'playing';
    try {
      while (this.index < this.entries.length) {
        const e = this.entries[this.index];
        if (e.step !== this.step) this.diverged(e.step, this.step);
        if (e.kind === 'host') {
          // Completions between steps change only the answers of the next step. Final diagnostics are called by the reader.
          if (e.name !== 'wait' && e.name !== 'supplyFile') {
            if (this.step === this.count) break;
            this.diverged(e.name, 'step');
          }
          this.index++;
          if ('error' in e) throw new HostError(e.error);
        } else if (e.kind === 'drive') {
          // The driver can stop on a wait without a handler, or yield before the first step.
          if (e.outcome.kind !== 'yield' && e.outcome.kind !== 'stop') this.match(e.outcome, last);
          last = e.outcome;
          this.index++;
        } else if (e.kind === 'step') {
          this.held = e.holdsConnection;
          this.index++;
          last = s.step(e.budget);
          this.match(e.outcome, last);
          this.match(e.charged, s.charged());
        } else {
          this.index++;
          try {
            this.match(e.result, this.inject(s, e) ?? null);
          } catch (error) {
            if (error instanceof ArmuserError && (error.code === 'ERR_ARMUSER_DIVERGENCE' || error.code === 'ERR_ARMUSER_FORMAT')) throw error;
            this.diverged(e, String(error));
          }
        }
      }
      this.match(this.count, this.step);
      this.phase = 'played';
      return last;
    } catch (error) {
      this.phase = 'failed';
      throw error;
    }
  }

  close(): void {
    if (this.live && this.phase === 'ready') this.registers();
    this.session = undefined;
    this.stream = undefined;
    this.states.clear();
    if (this.phase === 'failed') return;
    this.phase = 'closed';
    if (!this.live && this.index !== this.entries.length) this.diverged(this.entries[this.index], 'end of run');
  }

  tape(): Tape {
    if ((!this.session && this.phase !== 'closed') || !this.header || this.phase === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', 'no reproducible run on this host');
    this.registers();
    return structuredClone({ format: TAPE_FORMAT, header: this.header, entries: this.entries, steps: this.step });
  }
}

export const logs: WeakMap<Host, Log> = new WeakMap();

/** Wrap a host for one start. Pin the companion interpreter build to allow replay on the other pointer width. */
export function record(host: Host & DriveHooks, options: { otherWidthFingerprint?: string } = {}): Recording {
  const log = new Log({ host, other: options.otherWidthFingerprint });
  return Object.assign(log.table(), deviceChoices(host, {}), {
    tape: () => log.tape(),
    terminal: (device: Terminal): Terminal => ({
      ...device,
      input(bytes) { log.action({ kind: 'input', bytes }); device.input(bytes); },
      resize(columns, rows) { log.action({ kind: 'resize', rows, columns }); device.resize(columns, rows); },
      advance(ms) { log.action({ kind: 'advance', ms }); device.advance(ms); },
    }),
  });
}

/** A host for one start, with no live inputs or external effects. */
export function replay(tape: Tape): Replay {
  const log = new Log({ tape });
  return Object.assign(log.table(), { play: (session: Session) => log.play(session) });
}
