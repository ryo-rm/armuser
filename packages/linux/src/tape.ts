import type { CoreFile, CoreStartOptions, HostcallState, Outcome, RunOutcome, Session, Snapshot, SparseSnapshot, StartOptions, Termios2 } from './armuser.js';
import type { Terminal } from './devices/terminal.js';
import type { Host, DriveHooks, IoctlCall, KillCall, ProcessExit } from './host.js';
import { ArmuserError, HostError } from './error.js';
import { PAGE, copyPages, isZero, writePages } from './compact.js';
import { fingerprint } from './digest.js';
import { deviceChoices } from './stdio.js';

export const TAPE_FORMAT = 4;
/** Bump when a guest instruction or step boundary counts differently. */
export const TAPE_COUNTING = 1;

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
  | { kind: 'memRead'; pid: number; addr: bigint; length: number; hash: number }
  | { kind: 'memWrite'; args: Parameters<Session['memWrite']> }
  | { kind: 'hostcallHold' | 'hostcallResume'; tid: number }
  | { kind: 'registers'; tid: number; offset: number; before: Uint8Array; after: Uint8Array }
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

type Checks = { kind: 'check'; count: number; hash: number };
type Step = { kind: 'step'; limit?: bigint; count?: number; hash?: number; budget: number; holdsConnection: boolean; outcome: Outcome | null; charged: number };
type Position = { instructions: bigint; pc: bigint };
type End = { kind: 'end'; step: number } & Position;
type Entry = (Call | Checks | Step | { kind: 'drive'; outcome: RunOutcome } | (Action & Position & { result: number | boolean | null; output?: Uint8Array })) & { step: number };
type Config = Omit<StartOptions, 'module' | 'host' | 'fingerprint' | 'elf' | 'path' | 'compile' | 'aotRecord' | 'jit' | 'aot'>;

/** Module and program identities, options with defaults applied, and the host functions present at start. */
export interface TapeHeader {
  counting: typeof TAPE_COUNTING;
  version: number;
  /** The recording module, for provenance. Different engines and widths have different fingerprints. */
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
  entries: (Entry | End)[];
  steps: number;
}

interface Checkpoints {
  /** Save this session between steps. With previous, store only the pages that differ from that checkpoint. */
  checkpoint(session: Session, options?: { previous?: ReplayCheckpoint }): ReplayCheckpoint;
}

export interface Recording extends Host, DriveHooks, Checkpoints {
  /** A copy between steps or after free. Replay repeats the budgets and checks the outcome and charge of each step. */
  tape(): Tape;
  /** Use this handle for input, resize and advance of a device on the recorded host. */
  terminal(device: Terminal): Terminal;
}

/** A completed step count, a zero-based entry to consume, or an executed instruction count. */
export type ReplayTarget = { step: number } | { entry: number } | { instructions: bigint; pc?: bigint };
export type ReplayOptions = Omit<StartOptions, 'host'> | Omit<CoreStartOptions, 'host'>;

/** A cache for this tape prefix and module. Entry is the next tape entry. Keep the snapshot private and unchanged. */
export interface ReplayCheckpoint {
  /** Reading this assembles a full snapshot for an incremental checkpoint. Restore it directly with a fresh recording host to branch here. */
  readonly snapshot: Snapshot;
  /** Linear memory bytes saved here, excluding earlier checkpoints. */
  readonly bytes: number;
  readonly step: number;
  readonly entry: number;
  readonly instructions: bigint;
  readonly pc: bigint;
}

export interface Replay extends Host, DriveHooks, Checkpoints {
  /** Open an independent session at the target, using the nearest preceding checkpoint supplied. */
  seekTo(options: ReplayOptions, target: ReplayTarget, checkpoints?: readonly ReplayCheckpoint[]): Promise<Session>;
  /** Advance to a target or the end, returning the last step or drive outcome, or null for neither.
   * For one recorded step at a time, call session.step() and inspect session.hostcall() on a hostcall outcome.
   * Repeat final inspections that call the host, such as writeCore, before freeing a completed session. */
  play(session: Session, target?: ReplayTarget): Outcome | null;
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

function json(value: unknown, reference?: { bytes: Uint8Array; hash: string }): string {
  return JSON.stringify(value, (_, v: unknown) => {
    if (typeof v === 'bigint') return { $bigint: String(v) };
    if (v instanceof Uint8Array) {
      return reference?.bytes === v ? { $sha256: reference.hash } : { $bytes: Array.from(v) };
    }
    return v;
  });
}

/** UTF-8 JSON lines, one for the header and step count, then one per entry. */
export function encodeTape(tape: Tape): ReadableStream<Uint8Array<ArrayBuffer>> {
  return encode(tape);
}

function encode({ format, header, steps, entries }: Tape, inputs?: Map<string, Uint8Array>): ReadableStream<Uint8Array<ArrayBuffer>> {
  let index = 0;
  return new ReadableStream<string>({
    start(controller) { controller.enqueue(json({ format, header, steps }) + '\n'); },
    async pull(controller) {
      let chunk = '';
      while (index < entries.length && chunk.length < 65536) {
        const e = entries[index++];
        let reference;
        if (inputs && e.kind === 'host' && (e.name === 'read' || e.name === 'core') && e.buffers[0]?.length) {
          const bytes = e.buffers[0], hash = await fingerprint(bytes);
          inputs.set(hash, bytes.slice());
          reference = { bytes, hash };
        }
        chunk += json(e, reference) + '\n';
      }
      if (chunk) controller.enqueue(chunk);
      if (index === entries.length) controller.close();
    },
  }).pipeThrough(new TextEncoderStream());
}

function malformed(): never {
  throw new ArmuserError('ERR_ARMUSER_FORMAT', 'malformed or unsupported Linux tape');
}

function check(tape: Tape): Tape {
  if (tape?.format !== TAPE_FORMAT || !Number.isSafeInteger(tape.steps) || tape.steps < 0 || !Array.isArray(tape.entries) ||
      !Array.isArray(tape.header?.hooks) || !tape.header.hooks.every(hook) || tape.header.counting !== TAPE_COUNTING || !Number.isInteger(tape.header.version) ||
      ![32, 64].includes(tape.header.width) || !/^[0-9a-f]{64}$/.test(tape.header.fingerprint) ||
      !tape.header.program || !Array.isArray(tape.header.config?.argv)) malformed();
  const end = tape.entries.at(-1);
  if (end?.kind !== 'end' || end.step !== tape.steps) malformed();
  for (const [i, e] of tape.entries.entries()) {
    if (!Number.isSafeInteger(e?.step) || e.step < 0 || typeof e.kind !== 'string') malformed();
    if (e.kind === 'end' && i !== tape.entries.length - 1) malformed();
    if ((e.kind === 'check' || (e.kind === 'step' && e.count !== undefined)) &&
        (!Number.isSafeInteger(e.count) || e.count! < 1 || !Number.isInteger(e.hash))) malformed();
    if (e.kind !== 'host' && e.kind !== 'check' && e.kind !== 'step' && e.kind !== 'drive' && (typeof e.instructions !== 'bigint' || typeof e.pc !== 'bigint')) malformed();
    if (e.kind === 'step' && ((e.limit !== undefined && typeof e.limit !== 'bigint') || !Number.isInteger(e.budget) || e.budget < 0 || e.budget > 0xffffffff || typeof e.holdsConnection !== 'boolean')) malformed();
    if (e.kind === 'host') {
      if (!Object.hasOwn(outputs, e.name) || !Array.isArray(e.args) || !Array.isArray(e.buffers) || !e.buffers.every((b) => b instanceof Uint8Array)) malformed();
      if ('error' in e) {
        if (typeof e.error !== 'string') malformed();
      } else if (e.name === 'clock' || e.name === 'seek') {
        if (typeof e.result !== 'bigint') malformed();
      } else if (e.result !== null && !Number.isInteger(e.result)) malformed();
      if (e.copies !== undefined && (!Array.isArray(e.copies) || !e.copies.every((c) => typeof c.addr === 'bigint' && c.bytes instanceof Uint8Array))) malformed();
    } else if (e.kind === 'memRead' || e.kind === 'connRead' || e.kind === 'ptyRead') {
      if (!Number.isSafeInteger(e.length) || e.length < 0) malformed();
      if (e.kind === 'memRead' && (typeof e.addr !== 'bigint' || !Number.isInteger(e.hash))) malformed();
    } else if (e.kind === 'connWrite' || e.kind === 'ptyWrite' || e.kind === 'input') {
      if (!(e.bytes instanceof Uint8Array)) malformed();
    } else if (e.kind === 'registers') {
      if (!Number.isInteger(e.offset) || e.offset < 0 || !(e.before instanceof Uint8Array) || !(e.after instanceof Uint8Array)) malformed();
    }
  }
  return tape;
}

/** Read a tape made by encodeTape. */
export function decodeTape(stream: ReadableStream<Uint8Array<ArrayBuffer>>): Promise<Tape> {
  return decode(stream);
}

async function decode(stream: ReadableStream<Uint8Array<ArrayBuffer>>, inputs?: ReadonlyMap<string, Uint8Array>): Promise<Tape> {
  const used = new Map<string, Uint8Array>();
  const parse = (line: string) => JSON.parse(line, (_, value) => {
    if (value && typeof value === 'object') {
      if ('$sha256' in value) {
        const hash = value.$sha256;
        const bytes = used.get(hash) ?? inputs?.get(hash)?.slice() ?? malformed();
        used.set(hash, bytes);
        return bytes;
      }
      if ('$bigint' in value) return BigInt(value.$bigint);
      if ('$bytes' in value) {
        if (!Array.isArray(value.$bytes) || !value.$bytes.every((n: number) => Number.isInteger(n) && n >= 0 && n <= 255)) malformed();
        return Uint8Array.from(value.$bytes);
      }
    }
    return value;
  });
  let tape: Tape | undefined, pending = '';
  try {
    await stream.pipeThrough(new TextDecoderStream('utf-8', { fatal: true })).pipeTo(new WritableStream<string>({
      write(chunk) {
        const lines = (pending + chunk).split('\n');
        pending = lines.pop()!;
        for (const line of lines) {
          if (!tape) tape = { ...parse(line), entries: [] };
          else tape.entries.push(parse(line));
        }
      },
    }));
  } catch { return malformed(); }
  if (pending || !tape) malformed();
  for (const [hash, bytes] of used) if (await fingerprint(bytes) !== hash) malformed();
  return check(tape);
}

/** A gzip stream. An optional store receives each nonempty file or core read by SHA-256. */
export function packTape(tape: Tape, inputs?: Map<string, Uint8Array>): ReadableStream<Uint8Array<ArrayBuffer>> {
  if (typeof CompressionStream === 'undefined') unsupported('gzip compression in this runtime');
  return encode(tape, inputs).pipeThrough(new CompressionStream('gzip'));
}

/** Verify and restore any external input ranges before making a tape available for replay. */
export function unpackTape(stream: ReadableStream<Uint8Array<ArrayBuffer>>, inputs?: ReadonlyMap<string, Uint8Array>): Promise<Tape> {
  if (typeof DecompressionStream === 'undefined') unsupported('gzip decompression in this runtime');
  return decode(stream.pipeThrough(new DecompressionStream('gzip')), inputs);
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

// The xxHash32 round mixes high bits back into the next word. Lengths delimit variable-size inputs.
const SEED = 0x165667b1;
function mix(hash: number, word: number): number {
  const value = hash + Math.imul(word, 0x85ebca77);
  return Math.imul((value << 13) | (value >>> 19), 0x9e3779b1);
}

type Registers = HostcallState & { registerWords(): Uint32Array };
type Parked = { tid: number; state: Registers; before: Uint32Array };

// Independent accumulators keep a long register block off a single multiply dependency chain.
function registerHash(words: Uint32Array): number {
  let a = SEED, b = SEED, c = SEED, d = SEED;
  for (let i = 0; i < words.length; i += 4) {
    a = mix(a, words[i]);
    b = mix(b, words[i + 1]);
    c = mix(c, words[i + 2]);
    d = mix(d, words[i + 3]);
  }
  return mix(mix(mix(a, (b << 7) | (b >>> 25)), (c << 13) | (c >>> 19)), (d << 19) | (d >>> 13));
}

function hashBytes(hash: number, data: Uint8Array, length = data.length): number {
  hash = mix(hash, length);
  for (let i = 0; i < length; i++) hash = mix(hash, data[i]);
  return hash;
}

const success = new Set<Hook>(['close', 'mkdir', 'unlink', 'rename', 'utimens', 'sleep', 'chmod', 'fchmod', 'chown', 'fchown',
  'symlink', 'link', 'ftruncate', 'connectStatus', 'shutdown', 'ioctl', 'mappable', 'kill', 'jobChange', 'processExit']);

function hashString(hash: number, value: string): number {
  for (let i = 0; i < value.length; i++) hash = mix(hash, value.charCodeAt(i));
  return hash;
}

function requestHash(hash: number, name: string, args: Argument[]): number {
  hash = hashString(hash, name);
  for (const v of args) {
    if (v instanceof Uint8Array) hash = hashBytes(hash, v);
    else if (typeof v === 'number' && (v | 0) === v) hash = mix(hash, v);
    else {
      const str = json(v);
      hash = hashString(mix(hash, str.length), str);
    }
  }
  return hash;
}

// The recorder owns short reads and writes until tape() hands the caller an independent copy.
class Transfers {
  readonly kind = 'transfers';
  readonly step: number;
  private bytes = new Uint8Array(0);
  private readonly records: number[] = [];
  private used = 0;

  constructor(step: number) {
    this.step = step;
  }

  fits(length: number): boolean {
    return this.used + length <= 65536;
  }

  store(data: Uint8Array, n: number): void {
    if (this.used + n > this.bytes.length) {
      const grown = new Uint8Array(Math.min(65536, Math.max(256, this.bytes.length * 4, this.used + n)));
      grown.set(this.bytes);
      this.bytes = grown;
    }
    this.bytes.set(n === data.length ? data : data.subarray(0, n), this.used);
    this.used += n;
  }

  append(name: 'read' | 'write', fd: number, data: Uint8Array, result: number): void {
    if (name === 'read') this.store(data, Math.min(data.length, Math.max(0, result)));
    this.records.push(fd, data.length, result, Number(name === 'write'));
  }

  lastWrite(length: number): Uint8Array {
    const data = this.bytes.slice(this.used - length, this.used);
    this.used -= length;
    return data;
  }

  publish(entries: (Entry | Transfers)[]): void {
    const data = this.bytes.slice(0, this.used);
    let at = 0;
    for (let i = 0; i < this.records.length; i += 4) {
      const fd = this.records[i], length = this.records[i + 1], result = this.records[i + 2];
      const write = this.records[i + 3], n = write ? length : Math.min(length, Math.max(0, result));
      const bytes = data.subarray(at, at + n);
      at += n;
      if (write) entries.push({ kind: 'host', step: this.step, name: 'write', args: [fd, bytes], buffers: [], result });
      else entries.push({ kind: 'host', step: this.step, name: 'read', args: [fd, length], buffers: [bytes], result });
    }
  }
}

function copyEntry(e: Entry): Entry {
  switch (e.kind) {
    case 'host': {
      if (e.name === 'read' && !('error' in e) && e.buffers.length === 1 && !e.copies) {
        return { kind: 'host', step: e.step, name: e.name, args: e.args.slice(), buffers: [new Uint8Array(e.buffers[0])], result: e.result };
      }
      if (e.name === 'write' && !('error' in e) && !e.buffers.length && !e.copies && e.args.length === 2 && e.args[1] instanceof Uint8Array) {
        return { kind: 'host', step: e.step, name: e.name, args: [e.args[0], new Uint8Array(e.args[1])], buffers: [], result: e.result };
      }
      const args = e.args.map(v => v instanceof Uint8Array ? new Uint8Array(v) : v && typeof v === 'object' ? { ...v } : v);
      const copy = { ...e, args, buffers: e.buffers.map(b => new Uint8Array(b)) };
      if (e.copies) copy.copies = e.copies.map(c => ({ ...c, bytes: new Uint8Array(c.bytes) }));
      return copy;
    }
    case 'check': return { ...e };
    case 'step': return { ...e, outcome: e.outcome && { ...e.outcome } };
    case 'drive': return { ...e, outcome: { ...e.outcome } };
    case 'registers': return { ...e, before: new Uint8Array(e.before), after: new Uint8Array(e.after) };
    case 'memWrite': return { ...e, args: [e.args[0], e.args[1], new Uint8Array(e.args[2])] };
    case 'sendSignal': return { ...e, args: e.args[1] ? [e.args[0], { ...e.args[1] }] : [e.args[0]] };
    case 'installFd': return { ...e, args: [...e.args] };
    case 'ptySetattr': return { ...e, attributes: { ...e.attributes, c_cc: new Uint8Array(e.attributes.c_cc) } };
    default: {
      const copy = { ...e };
      if ('bytes' in copy) copy.bytes = new Uint8Array(copy.bytes);
      if (e.output) copy.output = new Uint8Array(e.output);
      return copy;
    }
  }
}

type Cursor = {
  step: number;
  entry: number;
  partial?: { index: number; charged: number };
  hash: number;
  last: Outcome | null;
  calls: number;
  checkHash: number;
  hostIndex: number;
  target?: ReplayTarget;
} & Position;

type Stream = (action: StreamAction) => { result: number; output?: Uint8Array };

export class Log {
  readonly live?: Table;
  private readonly hooks: Hook[];
  private readonly other?: string;
  readonly entries: (Entry | Transfers)[];
  private header?: TapeHeader;
  session?: Session & { snapshotView(): Snapshot; stepModule(budget: number): Outcome };
  private readonly prefixes: Prefix[] = [];
  private sealed = 0;
  private boundaryIndex = 0;
  stream?: Stream;
  private index = 0;
  private step = 0;
  private end?: End;
  private position?: Position;
  private phase: 'ready' | 'stepping' | 'playing' | 'played' | 'closed' | 'failed' = 'ready';
  held = false;
  private partial?: Cursor['partial'];
  private hash = SEED;
  private calls = 0;
  private checkHash = SEED;
  private hostIndex = 0;
  private last: Outcome | null = null;
  private target?: ReplayTarget;
  private paused = false;
  private parked?: Parked;
  private argsHash = SEED;
  private budget = 0;
  private connection = false;
  limit?: (instructions: bigint) => void;
  snapshot?: Snapshot | Overlay;
  coreFile?: CoreFile;
  private readonly states = new Map<number, Parked>();

  constructor(source: { host: Table; other?: string } | { tape: Tape } | { parent: Log }) {
    if ('parent' in source) {
      const { entries, end, header, hooks } = source.parent;
      this.entries = entries;
      this.prefixes = source.parent.prefixes;
      this.end = end;
      this.header = header;
      this.hooks = hooks;
    } else if ('host' in source) {
      this.live = source.host;
      this.other = source.other;
      if (this.other !== undefined && !/^[0-9a-f]{64}$/.test(this.other)) throw new TypeError('otherWidthFingerprint is the SHA-256 of the other module');
      this.hooks = Object.keys(outputs).filter(hook).filter((k) => typeof source.host[k] === 'function');
      this.entries = [];
    } else {
      const { entries, header } = check(source.tape);
      const end = entries.at(-1);
      if (end?.kind !== 'end') malformed();
      this.end = { ...end };
      this.header = structuredClone(header);
      this.entries = (entries.slice(0, -1) as Entry[]).map(copyEntry);
      this.hooks = this.header.hooks;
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

  begin(header: Omit<TapeHeader, 'hooks' | 'counting'>): void {
    if (this.phase !== 'ready' || this.session) throw new ArmuserError('ERR_ARMUSER_STATE', 'a tape host belongs to one run');
    if (this.live) {
      this.header = structuredClone({ ...header, counting: TAPE_COUNTING, hooks: this.hooks, otherWidthFingerprint: this.other });
    } else {
      const saved = this.header!;
      this.match(saved.version, header.version);
      const print = saved.otherWidthFingerprint;
      if (saved.width !== header.width && print !== undefined && print !== header.fingerprint) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', `step 0: tape expects ${print} for wasm${header.width}, got ${header.fingerprint}`);
      this.match(saved.program, header.program);
      this.match(saved.config, header.config);
    }
  }

  boundary(instructions: bigint, pc: bigint): void {
    this.boundaryIndex = this.entries.length;
    this.position = { instructions: BigInt.asUintN(64, instructions), pc: BigInt.asUintN(64, pc) };
  }

  checkPosition({ instructions, pc }: Position): void {
    if (this.position?.instructions !== instructions || this.position.pc !== pc) this.diverged({ instructions, pc }, this.position);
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
    if (this.live) this.entries.push({ kind: 'drive', step: this.step, outcome: { ...outcome } });
  }

  table(): Table {
    const host = Object.fromEntries(this.hooks.map((name) => [name, (...args: Argument[]) => {
      if (name === 'wait' || name === 'supplyFile') {
        const result = this.call(name, [args[0]], () => Reflect.apply(this.live![name]!, this.live, args));
        return Promise.resolve(result);
      }
      return this.call(name, args, () => Reflect.apply(this.live![name]!, this.live, args));
    }])) as unknown as Table;
    if (this.live) {
      host.read = (fd, data) => this.transfer('read', fd, data);
      host.write = (fd, data) => this.transfer('write', fd, data);
    }
    logs.set(host, this);
    return host;
  }

  core(read: (offset: bigint, dst: Uint8Array) => number): (offset: bigint, dst: Uint8Array) => number {
    return (offset, dst) => this.call('core', [offset, dst], () => read(offset, dst)) as number;
  }

  private consumed(): void {
    if (this.target && 'entry' in this.target && this.index === this.target.entry) this.limit?.(0n);
    this.index++;
  }

  private transfer(name: 'read' | 'write', fd: number, data: Uint8Array): number {
    if (this.phase === 'closed' || this.phase === 'failed' || data.length > 65536) return this.call(name, [fd, data], () => this.live![name](fd, data)) as number;
    const prev = this.entries.at(-1);
    let block: Transfers;
    if (prev?.kind === 'transfers' && prev.step === this.step && this.entries.length > this.index && this.entries.length > this.sealed && prev.fits(data.length)) block = prev;
    else {
      block = new Transfers(this.step);
      this.entries.push(block);
    }
    if (name === 'write') block.store(data, data.length);
    try {
      const result = this.live![name](fd, data);
      block.append(name, fd, data, result);
      return result;
    } catch (error) {
      const call: Call & { step: number } = { kind: 'host', step: this.step, name, args: [fd, name === 'write' ? block.lastWrite(data.length) : data.length], buffers: [], result: null };
      this.entries.push(call);
      return this.failure(call, error);
    }
  }

  private failure(call: Call, error: unknown): never {
    if (error instanceof Error && error.name === 'HostError') {
      Object.assign(call, { error: error.message });
      if (this.phase === 'stepping') {
        this.entries.splice(this.index, 0, { kind: 'step', step: this.step, budget: this.budget, holdsConnection: this.connection, outcome: null, charged: 0 });
        this.phase = 'ready';
      }
    } else this.phase = 'failed';
    throw error;
  }

  private call(name: Call['name'], args: Argument[], invoke: () => unknown): unknown {
    if (this.phase === 'closed' || (this.phase === 'failed' && !this.session)) return this.live ? invoke() : 0;
    if (this.phase === 'failed') throw new ArmuserError('ERR_ARMUSER_STATE', 'this tape host has failed');
    const positions: number[] = outputs[name];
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
      try {
        const value = invoke();
        if (name === 'wait' || name === 'supplyFile') return Promise.resolve(value).catch(error => this.failure(call, error));
        call.result = typeof value === 'number' || typeof value === 'bigint' ? value : null;
        if (name !== 'core' && success.has(name) && !call.copies?.length && (value === 0 || value === undefined)) {
          this.entries.pop();
          const prev = this.entries.at(-1);
          if (prev?.kind === 'check' && prev.step === this.step && this.entries.length > this.index && this.entries.length > this.sealed) {
            prev.hash = requestHash(prev.hash, name, request);
            prev.count++;
          } else this.entries.push({ kind: 'check', step: this.step, count: 1, hash: requestHash(SEED, name, request) });
        }
        for (const i of positions) {
          const b = args[i] as Uint8Array;
          const length = written(name, i, b, call.result);
          call.buffers.push(new Uint8Array(length === b.length ? b : b.subarray(0, length)));
        }
        return value;
      } catch (error) { return this.failure(call, error); }
    }
    const e = this.entries[this.index];
    if (e?.kind === 'check') {
      const range = [this.hostIndex, this.hostIndex + e.count - 1];
      if (name === 'core' || !success.has(name) || e.step !== this.step) this.diverged({ calls: range, hash: e.hash }, { name, request });
      this.checkHash = requestHash(this.checkHash, name, request);
      this.calls++;
      if (this.calls === e.count) {
        if (this.checkHash !== e.hash) this.diverged({ calls: range, hash: e.hash }, this.checkHash);
        this.hostIndex += this.calls;
        this.calls = 0;
        this.checkHash = SEED;
        this.consumed();
      }
      return name === 'processExit' || name === 'jobChange' ? undefined : 0;
    }
    if (e?.kind !== 'host' || e.name !== name || e.step !== this.step) this.diverged(e ?? 'end of tape', { name, args: request });
    this.match(e.args, request);
    for (const copy of e.copies ?? []) {
      if (!ioctl || (copy.kind !== 'read' && copy.kind !== 'write')) malformed();
      const b = copy.kind === 'read' ? new Uint8Array(copy.bytes.length) : copy.bytes;
      this.match(copy.result, ioctl[copy.kind](copy.addr, b));
      if (copy.kind === 'read' && !copy.result) this.match(copy.bytes, b);
    }
    this.hostIndex++;
    this.consumed();
    if ('error' in e) throw new HostError(e.error);
    if (positions.length !== e.buffers.length) this.diverged(e.buffers.length, positions.length);
    for (let i = 0; i < positions.length; i++) {
      const buf = args[positions[i]] as Uint8Array;
      const data = e.buffers[i];
      if (data.length !== written(name, positions[i], buf, e.result)) malformed();
      buf.set(data);
    }
    return e.result ?? undefined;
  }

  remember(tid: number, state: Registers | null): void {
    if (!state) return;
    if (this.phase === 'stepping') this.argsHash = registerHash(state.registerWords());
    if (!this.live || this.parked?.tid === tid || this.states.has(tid)) return;
    const data = state.registerWords();
    if (!this.parked) this.parked = { tid, state, before: data.slice() };
    else if (!this.parked.tid) {
      this.parked.tid = tid;
      this.parked.state = state;
      this.parked.before.set(data);
    } else this.states.set(tid, { tid, state, before: data.slice() });
  }

  private changes({ tid, state, before }: Parked): void {
    const after = state.registerWords();
    let i = 0;
    while (i < before.length && (before[i] === after[i] && before[i + 1] === after[i + 1] &&
        before[i + 2] === after[i + 2] && before[i + 3] === after[i + 3])) i += 4;
    if (i === before.length) return;
    const a = new Uint8Array(before.buffer), b = bytes(state);
    let offset = i * 4, end = a.length;
    while (a[offset] === b[offset]) offset++;
    while (a[end - 1] === b[end - 1]) end--;
    this.action({ kind: 'registers', tid, offset, before: a.slice(offset, end), after: b.slice(offset, end) });
    before.set(after);
  }

  registers(resuming?: number): void {
    if (this.parked?.tid && (resuming === undefined || resuming === this.parked.tid)) {
      this.changes(this.parked);
      if (resuming !== undefined) this.parked.tid = 0;
    }
    if (this.states.size) {
      for (const parked of this.states.values()) {
        if (resuming === undefined || parked.tid === resuming) this.changes(parked);
      }
      if (resuming !== undefined) this.states.delete(resuming);
    }
  }

  read(pid: number, addr: bigint, data: Uint8Array, count: number, at: number): void {
    this.action({ kind: 'memRead', pid, addr, length: data.length, hash: hashBytes(SEED, data, count) }, count, undefined, at);
  }

  // Some actions read the clock. Place the action before any host calls it made.
  action(action: Action, result: number | boolean | null = null, output?: Uint8Array, at: number = this.entries.length): void {
    if (!this.live || this.phase !== 'ready') return;
    if (!this.position) unsupported('actions outside a step boundary');
    const entry = { ...action, ...this.position, step: this.step, result, output };
    if ('bytes' in entry) entry.bytes = new Uint8Array(entry.bytes);
    if (entry.kind === 'memWrite') entry.args[2] = new Uint8Array(entry.args[2].subarray(0, Number(result)));
    if (entry.kind === 'ptySetattr' || entry.kind === 'sendSignal') this.entries.splice(at, 0, copyEntry(entry));
    else this.entries.splice(at, 0, entry);
  }

  advance(s: Session, budget: number): Outcome {
    if (this.step >= this.end!.step) {
      if (this.last?.kind === 'exit' || this.last?.kind === 'signal' || this.last?.kind === 'stop') return this.last;
      throw new ArmuserError('ERR_ARMUSER_STATE', 'no recorded step remains');
    }
    return this.play(s, { step: this.step + 1 }, budget)!;
  }

  startStep(budget: number, held: boolean): void {
    if (this.parked) {
      this.registers();
      this.parked.tid = 0;
      if (this.states.size) this.states.clear();
    }
    if (this.live) {
      this.index = this.entries.length;
      this.budget = budget;
      this.connection = held;
    }
    this.phase = 'stepping';
  }

  private hostHash(h: number, event: Extract<Outcome, { kind: 'hostcall' }>, charged: number): number {
    h = mix(mix(h, event.pid), event.tid);
    h = mix(mix(h, event.addr), event.addr / 4294967296);
    return mix(mix(mix(h, charged), charged / 4294967296), this.argsHash);
  }

  endStep(outcome: Outcome, charged: number): void {
    if (outcome.kind === 'stop' && outcome.reason === 'memory') {
      this.phase = 'failed';
      unsupported('allocation failures');
    }
    this.phase = 'ready';
    const budget = this.budget, holdsConnection = this.connection;
    const prev = this.entries[this.index - 1];
    if (outcome.kind === 'hostcall' && this.index === this.entries.length) {
      if (this.index > this.sealed && prev?.kind === 'step' && prev.count && prev.budget === budget && prev.holdsConnection === holdsConnection) {
        prev.hash = this.hostHash(prev.hash!, outcome, charged);
        prev.count++;
      } else {
        this.entries.push({ kind: 'step', step: this.step, budget, holdsConnection, charged, outcome: { ...outcome }, count: 1, hash: this.hostHash(SEED, outcome, charged) });
      }
    } else {
      const entry: Step & { step: number } = { kind: 'step', step: this.step, budget, holdsConnection, charged, outcome: { ...outcome } };
      if (outcome.kind === 'hostcall') entry.hash = this.argsHash;
      this.entries.splice(this.index, 0, entry);
    }
    this.step++;
    this.last = outcome;
  }

  private inject(s: Session, a: Action & { output?: Uint8Array }): number | boolean | void {
    switch (a.kind) {
      case 'notify': return s.notify();
      case 'installFd': return s.installFd(...a.args);
      case 'sendSignal': return s.sendSignal(...a.args);
      case 'memWrite': return s.memWrite(...a.args);
      case 'memRead': {
        const data = new Uint8Array(a.length);
        const count = s.memRead(a.pid, a.addr, data);
        this.match(a.hash, hashBytes(SEED, data, count));
        return count;
      }
      case 'hostcallHold': return s.hostcallHold(a.tid);
      case 'hostcallResume': return s.hostcallResume(a.tid);
      case 'registers': {
        const state = s.hostcallState(a.tid);
        if (!state) this.diverged(`parked thread ${a.tid}`, null);
        this.match(a.before, bytes(state).subarray(a.offset, a.offset + a.before.length));
        if (a.after.length !== a.before.length) malformed();
        bytes(state).set(a.after, a.offset);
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

  // A checkpoint uses published entry numbers. Expand only transfers added since the last checkpoint.
  private publish(): void {
    let first = this.prefixes.length;
    while (first < this.entries.length && this.entries[first].kind !== 'transfers') first++;
    if (first < this.entries.length) {
      const boundary = this.boundaryIndex === this.entries.length;
      for (const e of this.entries.splice(first)) {
        if (e.kind === 'transfers') e.publish(this.entries);
        else this.entries.push(e);
      }
      if (boundary) this.boundaryIndex = this.entries.length;
    }
    this.sealed = this.entries.length;
  }

  // Each link points backwards so a saved prefix cannot retain a discarded future.
  private prefix(length: number): Prefix | undefined {
    while (this.prefixes.length < length) {
      const entry = this.entries[this.prefixes.length], previous = this.prefixes.at(-1);
      if (entry.kind === 'transfers') malformed();
      this.prefixes.push({ entry, previous, digest: hashString(previous?.digest ?? SEED, json(entry)) });
    }
    return this.prefixes[length - 1];
  }

  lookup(checkpoint: ReplayCheckpoint): Saved {
    const c = saved.get(checkpoint);
    if (!c || c.length > this.entries.length || json(c.header) !== json(this.header) || c.prefix?.digest !== this.prefix(c.length)?.digest) {
      throw new ArmuserError('ERR_ARMUSER_STATE', 'checkpoint does not match the tape header or entry prefix');
    }
    return c;
  }

  checkpoint(s: Session, { previous }: { previous?: ReplayCheckpoint } = {}): ReplayCheckpoint {
    if (!this.session || this.session !== s || !this.position || (this.phase !== 'ready' && this.phase !== 'played')) {
      throw new ArmuserError('ERR_ARMUSER_STATE', 'checkpoint needs a session on this host between steps');
    }
    const step = this.step, { instructions, pc } = this.position;
    let target = this.target;
    if (this.live) {
      this.registers();
      if (this.entries.length === this.boundaryIndex) target = { step };
      this.publish();
    }
    const entry = this.live ? this.entries.length : this.index;
    const next = this.entries[entry];
    // An unfinished checksum depends on the folded entry still under the cursor.
    const length = entry + Number(this.calls > 0 || (next?.kind === 'step' && next.step < step));
    const image = previous ? incremental(this.session.snapshotView(), this.lookup(previous).image) : s.snapshot();
    const item: Saved = {
      step, entry, instructions, pc, image, target, partial: this.partial, last: this.last, hash: this.hash,
      hostIndex: this.hostIndex, calls: this.calls, checkHash: this.checkHash,
      length, prefix: this.prefix(length), header: this.header!, coreFile: this.coreFile,
    };
    const checkpoint = {
      step, entry, instructions, pc, bytes: 'memory' in image ? image.memory.length : image.bytes,
      get snapshot(): Snapshot {
        const snapshot = full(image);
        saved.set(snapshot, item);
        return snapshot;
      },
    };
    saved.set(checkpoint, item);
    return checkpoint;
  }

  branch(snapshot: Snapshot): void {
    const c = saved.get(snapshot);
    if (!this.live || !c) unsupported('a snapshot without a recording checkpoint and its tape prefix');
    if (this.header || this.phase !== 'ready') throw new ArmuserError('ERR_ARMUSER_STATE', 'a tape host belongs to one run');
    this.match(c.header.hooks, this.hooks);
    this.header = structuredClone(c.header);
    this.coreFile = c.coreFile;
    this.step = c.step;
    this.last = c.last;
    for (let link = c.prefix; link; link = link.previous) this.entries.push(link.entry);
    this.entries.reverse();
    const next = this.entries[c.entry];
    if (next?.kind === 'step') this.entries[c.entry] = { ...next, count: c.step - next.step, hash: c.hash };
    if (next?.kind === 'check') this.entries[c.entry] = { ...next, count: c.calls, hash: c.checkHash };
    if (c.partial) {
      // Keep the same scheduler continuation when the branch starts inside a recorded step.
      const e = this.entries[c.partial.index];
      if (e.kind !== 'step') malformed();
      const split: Entry = {
        kind: 'step', step: this.step++, budget: e.budget, holdsConnection: e.holdsConnection,
        outcome: { kind: 'yield' }, charged: c.partial.charged, limit: c.instructions,
      };
      if (e.step < c.step) this.entries.splice(c.partial.index, 1, { ...e, count: c.step - e.step, hash: c.hash }, split);
      else this.entries[c.partial.index] = split;
    }
    this.sealed = this.entries.length;
  }

  resume(c: Saved): void {
    this.snapshot = 'memory' in c.image ? c.image : overlay(c.image);
    this.step = c.step;
    this.index = c.entry;
    this.partial = c.partial;
    this.hash = c.hash;
    this.calls = c.calls;
    this.checkHash = c.checkHash;
    this.hostIndex = c.hostIndex;
    this.last = c.last;
  }

  private at(target: ReplayTarget): boolean {
    if ('step' in target) return this.step === target.step && !this.partial;
    if ('entry' in target) return this.index > target.entry;
    if (this.position!.instructions > target.instructions) this.diverged(target, this.position);
    if (this.position!.instructions < target.instructions) return false;
    if (target.pc === undefined || target.pc === this.position!.pc) return true;
    // A branch into the hostcall region and parking the thread share an instruction count.
    this.limit!(target.instructions + 1n);
    return false;
  }

  private replayStep(e: Step & { step: number }, index: number, budget: number): void {
    this.held = e.holdsConnection;
    const used = this.partial?.charged ?? 0;
    if (!this.partial) this.index++;
    const target = this.target;
    const limit = target && 'instructions' in target ? target.instructions : 0xffffffffffffffffn;
    if (e.limit !== undefined && e.limit < limit) this.limit!(e.limit);
    const remaining = e.budget ? e.budget - used : 0;
    const outcome = this.session!.stepModule(budget && (!remaining || budget < remaining) ? budget : remaining);
    if (e.limit !== undefined) this.limit!(limit);
    this.phase = 'playing';
    if (outcome.kind === 'stop' && outcome.reason === 'memory') unsupported('allocation failures');
    const charged = used + this.session!.charged();
    if (outcome.kind === 'yield' && this.position!.instructions !== e.limit && (!e.budget || charged < e.budget) && target &&
        (budget || 'instructions' in target || ('entry' in target && this.index > target.entry))) {
      this.partial = { index, charged };
      this.last = outcome;
      return;
    }
    this.partial = undefined;
    if (e.count) {
      if (outcome.kind !== 'hostcall') this.diverged({ steps: [e.step, e.step + e.count - 1], kind: 'hostcall' }, outcome);
      if (this.step === e.step) {
        const first = e.outcome;
        if (first?.kind !== 'hostcall' || first.addr !== outcome.addr || first.pid !== outcome.pid || first.tid !== outcome.tid || e.charged !== charged) {
          this.diverged({ steps: [e.step, e.step + e.count - 1], first, charged: e.charged }, { outcome, charged });
        }
      }
      this.hash = this.hostHash(this.hash, outcome, charged);
      if (this.step + 1 < e.step + e.count) this.index = index;
      else {
        if (this.hash !== e.hash) this.diverged({ steps: [e.step, this.step], hash: e.hash }, this.hash);
        this.hash = SEED;
      }
    } else {
      this.match(e.outcome, outcome);
      this.match(e.charged, charged);
      if (e.hash !== undefined) this.match(e.hash, this.argsHash);
    }
    this.step++;
    this.last = outcome;
  }

  validate(target: ReplayTarget): void {
    if ('instructions' in target ? typeof target.instructions !== 'bigint' || target.instructions < 0n || target.instructions > 0xffffffffffffffffn :
        'step' in target ? !Number.isSafeInteger(target.step) || target.step < 0 || target.step > this.end!.step :
        !Number.isSafeInteger(target.entry) || target.entry < 0 || target.entry > this.entries.length) throw new RangeError('invalid replay target');
  }

  play(s: Session, target?: ReplayTarget, budget = 0): Outcome | null {
    if (this.session !== s || s.state !== 'running' || this.phase !== 'ready') throw new ArmuserError('ERR_ARMUSER_STATE', 'play needs the session started with this host');
    if (target) {
      this.validate(target);
      target = { ...target };
      if ('step' in target ? target.step < this.step || (target.step === this.step && this.partial) :
          'instructions' in target && target.instructions < this.position!.instructions) {
        throw new RangeError('use seekTo to replay an earlier target');
      }
    }
    this.target = target;
    this.paused = false;
    this.phase = 'playing';
    try {
      if (target && 'instructions' in target) this.limit!(target.instructions);
      while (true) {
        if (target && this.at(target)) {
          this.phase = 'ready';
          this.paused = true;
          return this.last;
        }
        const index = this.partial?.index ?? this.index;
        if (index === this.entries.length) break;
        const e = this.entries[index];
        if (e.kind === 'step') {
          if (this.step < e.step || this.step >= e.step + (e.count ?? 1)) this.diverged(e.step, this.step);
          this.replayStep(e, index, budget);
          if (budget && this.partial) {
            this.phase = 'ready';
            this.paused = true;
            return this.last;
          }
          continue;
        }
        if (e.step !== this.step) this.diverged(e.step, this.step);
        if (e.kind === 'transfers') malformed();
        if (e.kind === 'check') this.diverged({ calls: [this.hostIndex, this.hostIndex + e.count - 1], hash: e.hash }, 'step');
        if (e.kind === 'host') {
          // Completions between steps change only the answers of the next step. Final diagnostics are called by the reader.
          if (e.name !== 'wait' && e.name !== 'supplyFile') {
            if (this.step === this.end!.step) break;
            this.diverged(e.name, 'step');
          }
          this.index++;
          this.hostIndex++;
          if ('error' in e) throw new HostError(e.error);
        } else if (e.kind === 'drive') {
          if (e.outcome.kind !== 'yield' && e.outcome.kind !== 'stop') this.match(e.outcome, this.last);
          this.last = e.outcome;
          this.index++;
        } else {
          this.checkPosition(e);
          this.index++;
          try {
            this.match(e.result, this.inject(s, e) ?? null);
          } catch (error) {
            if (error instanceof ArmuserError && (error.code === 'ERR_ARMUSER_DIVERGENCE' || error.code === 'ERR_ARMUSER_FORMAT')) throw error;
            this.diverged(e, String(error));
          }
        }
      }
      this.match(this.end!.step, this.step);
      this.checkPosition(this.end!);
      if (target && !('entry' in target && target.entry === this.entries.length && this.index === target.entry)) this.diverged(target, this.position);
      this.phase = 'played';
      return this.last;
    } catch (error) {
      this.phase = 'failed';
      throw error;
    } finally {
      if (target && !('step' in target)) this.limit?.(0xffffffffffffffffn);
    }
  }

  close(): void {
    if (this.live && this.phase === 'ready') this.registers();
    this.session = undefined;
    this.stream = undefined;
    this.limit = undefined;
    this.parked = undefined;
    this.states.clear();
    if (this.phase === 'failed' || this.phase === 'stepping') return;
    this.phase = 'closed';
    if (!this.live && !this.paused && this.index !== this.entries.length) this.diverged(this.entries[this.index], 'end of run');
  }

  tape(): Tape {
    if (!this.position || !this.header || (this.phase !== 'ready' && this.phase !== 'closed')) throw new ArmuserError('ERR_ARMUSER_STATE', 'no reproducible run on this host');
    this.registers();
    this.sealed = this.entries.length;
    const end: End = { kind: 'end', step: this.step, ...this.position };
    const entries: Entry[] = [];
    for (const e of this.entries) {
      if (e.kind === 'transfers') e.publish(entries);
      else entries.push(copyEntry(e));
    }
    return { format: TAPE_FORMAT, header: structuredClone(this.header), entries: [...entries, end], steps: this.step };
  }
}

export const logs: WeakMap<Host, Log> = new WeakMap();

/** Wrap a host for one start. Optionally pin a specific module for replay on the other pointer width. */
export function record(host: Host & DriveHooks, options: { otherWidthFingerprint?: string } = {}): Recording {
  const log = new Log({ host, other: options.otherWidthFingerprint });
  return Object.assign(log.table(), deviceChoices(host, {}), {
    tape: () => log.tape(),
    checkpoint: (session: Session, options?: { previous?: ReplayCheckpoint }) => log.checkpoint(session, options),
    terminal: (device: Terminal): Terminal => ({
      ...device,
      input(bytes) { log.action({ kind: 'input', bytes }); device.input(bytes); },
      resize(columns, rows) { log.action({ kind: 'resize', rows, columns }); device.resize(columns, rows); },
      advance(ms) { log.action({ kind: 'advance', ms }); device.advance(ms); },
    }),
  });
}

function precedes(c: Cursor, target: ReplayTarget): boolean {
  if ('step' in target) return c.step < target.step || (c.step === target.step && !c.partial && !!c.target && 'step' in c.target);
  if ('entry' in target) return c.entry <= target.entry || (!!c.target && 'entry' in c.target && c.target.entry === target.entry);
  return c.instructions < target.instructions || (c.instructions === target.instructions && !!c.target && 'instructions' in c.target && c.target.pc === target.pc);
}

type Delta = SparseSnapshot & { previous: Snapshot | Delta };
type Prefix = { entry: Entry; digest: number; previous?: Prefix };
type Saved = Cursor & { image: Snapshot | Delta; header: TapeHeader; coreFile?: CoreFile; length: number; prefix?: Prefix };
const saved = new WeakMap<ReplayCheckpoint | Snapshot, Saved>();
type Overlay = SparseSnapshot & { base: Uint8Array };

// Only the last copy of a page matters, even when the same page changed at every checkpoint.
function changes(image: Snapshot | Delta) {
  const pages = new Map<number, Uint8Array>();
  while ('previous' in image) {
    for (const [n, page] of image.pages) if (!pages.has(n)) pages.set(n, page);
    image = image.previous;
  }
  return { base: image.memory, pages };
}

function overlay(image: Delta): Overlay {
  const { previous: _, ...state } = image;
  const { base, pages } = changes(image);
  const kept = [...pages].filter(([n]) => n * PAGE < image.size);
  return { ...state, base, pages: kept, bytes: kept.length * PAGE };
}

function full(image: Snapshot | Delta): Snapshot {
  if ('memory' in image) return image;
  const { base, pages, size, bytes: _, ...state } = overlay(image);
  const memory = new Uint8Array(size);
  writePages(memory, pages, base);
  return { ...state, memory };
}

function samePage(a: Uint32Array, at: number, b: Uint32Array, from: number): boolean {
  for (let i = 0; i < PAGE / 4; i++) if (a[at + i] !== b[from + i]) return false;
  return true;
}

function incremental({ memory, ...state }: Snapshot, previous: Snapshot | Delta): Delta {
  if (previous.fingerprint !== state.fingerprint) throw new ArmuserError('ERR_ARMUSER_FINGERPRINT', 'checkpoint belongs to another module build');
  const { base, pages: changed } = changes(previous);
  const words = new Uint32Array(memory.buffer), original = new Uint32Array(base.buffer);
  const pages = copyPages(memory, at => {
    const old = changed.get(at / PAGE);
    if (old) return samePage(words, at / 4, new Uint32Array(old.buffer), 0);
    return at < base.length ? samePage(words, at / 4, original, at / 4) : isZero(memory, at, PAGE);
  });
  return { ...state, previous, size: memory.length, pages, bytes: pages.length * PAGE };
}

export function reader(tape: Tape, start: (options: ReplayOptions & { host: Host }) => Promise<Session>): Replay {
  const log = new Log({ tape });
  const sessions = new WeakMap<Session, Log>();
  const owner = (s: Session): Log => sessions.get(s) ?? log;
  return Object.assign(log.table(), {
    play: (session: Session, target?: ReplayTarget) => owner(session).play(session, target),
    checkpoint: (session: Session, options?: { previous?: ReplayCheckpoint }) => owner(session).checkpoint(session, options),
    async seekTo(options: ReplayOptions, target: ReplayTarget, checkpoints: readonly ReplayCheckpoint[] = []): Promise<Session> {
      log.validate(target);
      const next = new Log({ parent: log });
      let best: Saved | undefined;
      for (const checkpoint of checkpoints) {
        const c = log.lookup(checkpoint);
        if (!precedes(c, target)) continue;
        if (!best || c.instructions > best.instructions || (c.instructions === best.instructions && (c.step > best.step || c.entry > best.entry))) {
          best = c;
        }
      }
      if (best) next.resume(best);
      const session = await start({ ...options, host: next.table() });
      try {
        if (best) next.checkPosition(best);
        next.play(session, target);
        sessions.set(session, next);
        return session;
      } catch (error) {
        session.free();
        throw error;
      }
    },
  });
}
