// What the snapshot tests share: the guest of guests/snapshot.c, its root of files, the sinks that keep what it writes, and the cuts of its run.
// Each test file compiles the guest once, with the clang and lld that the wasm32 build of CMake left in build/guests (the flags are those of the guests CMake builds).
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import zlib from 'node:zlib';
import { fileURLToPath } from 'node:url';
import { drive, fingerprint, type Outcome, type Session, type StartOptions } from '@armuser/linux';
import { moduleOptions } from '@armuser/linux/host-node';
import { shippedModule } from './module.ts';
import { built } from '../../../tests/support/built.ts';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';
import { hostFactory } from '../../../tests/support/hosts.ts';

/** What the guest writes when its program `lines` runs to its end. */
export const EXPECTED = 'start\ngot one\n20000\ngot two\n20000\ngot three\n20000\ngot four\n20000\nend\n';
/** The contents of /file.txt of the root. */
export const FILE = 'one\ntwo\nthree\nfour\n';
/** The memory of each guest process: the guest needs little, and a forked process has its own. */
const MEMORY = 16 << 20;
export const MiB = 1048576, PAGE = 4096;

/** The two places a run is cut at: while the child of the second line works (processes, a pipe and a half-read file), and after the loop. */
export const CUTS = {
  'in the pipeline of the second line': 'got two\n',
  'after the loop': 'got four\n20000\n',
};

/** The guest built from guests/snapshot.c: an AArch64 static ELF file. */
export function buildGuest(): Buffer {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-snapshot-guest-'));
  try {
    const bin = built('llvm-bin');
    const source = fileURLToPath(new URL('guests/snapshot.c', import.meta.url));
    execFileSync(path.join(bin, 'clang'), ['--target=aarch64-linux-gnu', '-march=armv8-a', '-O2', '-ffreestanding', '-fno-builtin', '-fno-stack-protector', '-mno-outline-atomics', '-nostdlib',
      '-Wall', '-Wextra', '-Werror', '-Wno-unused-function', '-Wno-unused-parameter', '-c', source, '-o', path.join(dir, 'guest.o')], { stdio: 'pipe' });
    execFileSync(path.join(bin, 'lld'), ['-flavor', 'gnu', '-static', '-o', path.join(dir, 'guest'), path.join(dir, 'guest.o')], { stdio: 'pipe' });
    return fs.readFileSync(path.join(dir, 'guest'));
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}

/** A directory that holds /file.txt, for the host of a run to serve. */
export function makeRoot(): string {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-snapshot-root-'));
  fs.writeFileSync(path.join(root, 'file.txt'), FILE);
  return root;
}

/** Identify the one regular file this test keeps open across its snapshots. Holding it prevents reuse of its device/inode pair. */
export function pinnedIdentity(anchor: number, id: bigint): (fd: number) => bigint | undefined {
  const original = fs.fstatSync(anchor, { bigint: true });
  return (fd) => {
    const current = fs.fstatSync(fd, { bigint: true });
    return current.dev === original.dev && current.ino === original.ino ? id : undefined;
  };
}

export interface Sinks {
  out: Buffer[];
  err: Buffer[];
  io: { stdin: Uint8Array; stdout: (chunk: Uint8Array) => void; stderr: (chunk: Uint8Array) => void };
}
/** Output sinks that keep what the guest wrote. Given `before`, the chunks of an earlier run, the output goes on after them. */
export function sinks(before: Buffer[] = []): Sinks {
  const out = [...before], err: Buffer[] = [];
  return { out, err, io: { stdin: new Uint8Array(0), stdout: (b) => out.push(Buffer.from(b)), stderr: (b) => err.push(Buffer.from(b)) } };
}
export const text = (chunks: Buffer[]): string => Buffer.concat(chunks).toString('latin1');

/** The bytes of armuser_linux.wasm of the package. */
export const moduleBytes = (): Uint8Array => moduleOptions().module as Uint8Array;

/** The module the package ships, compiled, with its fingerprint: what a snapshot is taken from and restored into. */
export interface Loaded { module: WebAssembly.Module; fingerprint: string }
export async function loadShipped(): Promise<Loaded> {
  return { module: await shippedModule(), fingerprint: await fingerprint(moduleBytes()) };
}

/** The options of a run of the guest's program `program`. */
export function guestOptions({ module, fingerprint }: Loaded, elf: Buffer, host: StartOptions['host'], program = 'lines', more: Partial<StartOptions> = {}): StartOptions {
  return { module, fingerprint, elf, argv: ['guest', program], host, memoryBytes: MEMORY, ...more };
}

/** Steps a session by small budgets until the output holds `until`, and returns the outcome of the last step. */
export function stepUntil(session: Session, output: Buffer[], until: string, budget = 500): Outcome {
  for (let steps = 0; steps < 100000; steps++) {
    const r = session.step(budget);
    if (r.kind !== 'yield' || text(output).includes(until)) return r;
  }
  throw new Error('the cut was not reached');
}

/** Drives the session to its outcome and frees it. */
export async function finish(session: Session): Promise<Outcome> {
  const r = await drive(session);
  session.free();
  return r;
}

/** The outcome of the guest of `tinyRun`. */
export const TINY_OUTCOME: Outcome = { kind: 'exit', code: 3 };
/** The options of a run of a guest of three instructions that exits with status 3, on the memory host: a run with a small snapshot, for the tests that need no output. */
export function tinyRun(loaded: Loaded, more: Partial<StartOptions> = {}): StartOptions {
  const elf = tinyElf([movz(0, 3), movz(8, 94), SVC]);
  return { module: loaded.module, fingerprint: loaded.fingerprint, elf, argv: ['tiny'], host: hostFactory('memory')(), memoryBytes: MEMORY, ...more };
}

/** The options of the compact snapshots of the tests: groups of four pages, deflated by zlib. */
export const compactOptions = { groupPages: 4 as const, deflate: (b: Uint8Array) => zlib.deflateRawSync(b), inflate: (b: Uint8Array, size: number) => zlib.inflateRawSync(b, { maxOutputLength: size }) };
/** The bytes of a snapshot of `bytes`, a hexadecimal string. */
export const hex = (bytes: Uint8Array): string => Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
/** The bytes of a compact head before its block sizes. */
export const HEADER = 96;
// The fields of a head, in the order of its documentation: the counts at 80, the block sizes, the kept page numbers, then the index of 24 bytes an entry.
export function fields({ head }: { head: Uint8Array }) {
  const v = new DataView(head.buffer, head.byteOffset, head.length);
  const groupPages = v.getUint32(80, true), blocks = v.getUint32(84, true), kept = v.getUint32(88, true), entries = v.getUint32(92, true);
  const at = HEADER + 4 * blocks + 4 * kept;
  return {
    v, groupPages, blocks, kept, entries, at,
    handle: v.getBigUint64(48, true), keptBytes: v.getBigUint64(56, true), headBytes: v.getBigUint64(64, true), groupsBytes: v.getBigUint64(72, true),
    blockPages: Array.from({ length: blocks }, (_, i) => v.getUint32(HEADER + 4 * i, true)),
    keptPages: Array.from({ length: kept }, (_, i) => v.getUint32(HEADER + 4 * blocks + 4 * i, true)),
    entry: (i: number) => ({ block: v.getUint32(at + 24 * i, true), group: v.getUint32(at + 24 * i + 4, true), offset: Number(v.getBigUint64(at + 24 * i + 8, true)), length: v.getUint32(at + 24 * i + 16, true), coding: v.getUint32(at + 24 * i + 20, true) }),
  };
}
export const indexOf = (snapshot: { head: Uint8Array }) => { const f = fields(snapshot); return Array.from({ length: f.entries }, (_, i) => f.entry(i)); };

/** The memory a compact run reserves for the layer's own state. */
export const RESERVE = 64 << 20;

/** A function that makes memory hosts over /file.txt: the memory host copies the directory when it is made, so nothing of it is left on the disk. */
export function memoryHosts(): ReturnType<typeof hostFactory> {
  const root = makeRoot();
  try {
    return hostFactory('memory', root);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
}
