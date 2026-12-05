// Snapshot and restore of a run (include/armuser/linux.h, "Snapshot and restore"): the guest of guests/snapshot.c prints, reads a file line by line, forks a child
// for each line and prints again. The run is stopped by its budget in the middle, the linear memory is copied, a new instance of the module gets the memory
// back and a new host, and the run goes on. The output of the two halves together must equal an uninterrupted run, on each of the two hosts.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { serialize } from 'node:v8';
import { afterEach, beforeAll, beforeEach, describe, expect, test } from 'vitest';
import { restore, start, type Snapshot } from '@armuser/linux';
import { nodeHost } from '@armuser/linux/host-node';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { dense, sparse } from '@armuser/linux/snapshot';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { CUTS, EXPECTED, FILE, buildGuest, finish, guestOptions, loadShipped, makeRoot, pinnedIdentity, sinks, stepUntil, text, type Loaded, type Sinks } from './snapshot_run.ts';

const bytes = (s: string) => new TextEncoder().encode(s);
const STALE = 'unimplemented restore of a file that was removed, renamed or replaced since the snapshot (the host cannot reopen it by its path)';
const UNVERIFIED = 'unimplemented restore of a regular file without a persistent host file identity';
const O_WRONLY = 1, O_CREAT = 0o100, O_EXCL = 0o200;
const SECOND_LINE = 'got two\n';

let loaded: Loaded;
let elf: Buffer;
beforeAll(async () => {
  loaded = await loadShipped();
  elf = buildGuest();
});

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  let root: string;
  let anchor: number | undefined;
  let hosts: ReturnType<typeof hostFactory>;
  beforeEach(() => {
    root = makeRoot();
    if (kind === 'node') {
      anchor = fs.openSync(path.join(root, 'file.txt'), 'r');
      const fileIdentity = pinnedIdentity(anchor, 1n);
      hosts = (io = {}) => nodeHost({ root, ...io, fileIdentity });
    } else {
      hosts = hostFactory(kind, root);
    }
  });
  afterEach(() => {
    if (anchor !== undefined) fs.closeSync(anchor);
    fs.rmSync(root, { recursive: true, force: true });
  });

  // The run of the guest, stopped by its budget once its output holds `until`. What it wrote so far is in `first`.
  async function cutAt(until: string) {
    const first = sinks();
    const session = await start(guestOptions(loaded, elf, hosts(first.io)));
    expect(stepUntil(session, first.out, until).kind).toBe('yield');
    return { session, first, before: text(first.out) };
  }
  // The run that a snapshot restores, over a new host and new sinks that go on after the output of the first run.
  async function restoreOf(snapshot: Parameters<typeof restore>[0]['snapshot'], first: { out: Buffer[] }, more: object = {}) {
    const rest = sinks();
    const restored = await restore({ ...loaded, host: hosts(rest.io), snapshot, ...more });
    return { restored, rest, output: () => text(first.out) + text(rest.out) };
  }

  test('a run without a snapshot exits and writes the output the others must have', async () => {
    const { out, err, io } = sinks();
    const session = await start(guestOptions(loaded, elf, hosts(io)));
    await expect(finish(session)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(out)).toBe(EXPECTED);
    expect(text(err)).toBe('');
  });

  describe.each(Object.entries(CUTS))('a run stopped %s', (_, until) => {
    test('is cut in the middle of its output', async () => {
      const { session, before } = await cutAt(until);
      session.free();
      expect(before.length).toBeGreaterThan(0);
      expect(before.length).toBeLessThan(EXPECTED.length);
    });

    test('restored into a new instance with a new host goes on to the same output', async () => {
      const { session, first } = await cutAt(until);
      const snapshot = session.snapshot();
      session.free();   // the first instance is gone: nothing of it may be needed
      const { restored, rest, output } = await restoreOf(snapshot, first);
      await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(output()).toBe(EXPECTED);
      expect(text(rest.err)).toBe('');
    });

    test('has no mutable global of the module', async () => {
      const { session } = await cutAt(until);
      const snapshot = session.snapshot();
      session.free();
      expect(snapshot.globals).toEqual([]);
    });

    test('in its sparse form holds less than half of its memory', async () => {
      const { session } = await cutAt(until);
      const snapshot = session.snapshot();
      session.free();
      expect(sparse(snapshot).bytes).toBeLessThan(snapshot.memory.length / 2);
    });
  });

  describe('a snapshot taken in the pipeline of the second line', () => {
    let session: Awaited<ReturnType<typeof cutAt>>['session'];
    let first: { out: Buffer[]; err: Buffer[] };
    let before: string;
    beforeEach(async () => { ({ session, first, before } = await cutAt(SECOND_LINE)); });
    afterEach(() => session.free());

    test('in its sparse form restores as it is, with no whole copy of the memory in between', async () => {
      const thin = sparse(session.snapshot());
      session.free();
      const { restored, output } = await restoreOf(thin, first);
      await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(output()).toBe(EXPECTED);
    });

    test('in its sparse form with pages that arrive one at a time is written into the memory as they come', async () => {
      const thin = sparse(session.snapshot());
      session.free();
      let handed = 0;
      async function* arriving() {
        for (const page of thin.pages) {
          await Promise.resolve();
          handed++;
          yield page;
        }
      }
      const { restored, output } = await restoreOf({ ...thin, pages: arriving() }, first);
      expect(handed).toBe(thin.pages.length);
      await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(output()).toBe(EXPECTED);
    });

    test('restored twice gives the same output twice', async () => {
      const snapshot = session.snapshot();
      session.free();
      const outputs: string[] = [];
      for (let i = 0; i < 2; i++) {
        const { restored, rest } = await restoreOf(snapshot, first);
        await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
        outputs.push(before + text(rest.out));
      }
      expect(outputs).toEqual([EXPECTED, EXPECTED]);
    });

    test('taken with dropCodeCache has fewer non-zero bytes than one with the decoded code', () => {
      const whole = sparse(session.snapshot()).bytes;   // the first copy: the one that drops the code cache drops it from the session too
      expect(sparse(session.snapshot({ dropCodeCache: true })).bytes).toBeLessThan(whole);
    });

    test('taken with dropCodeCache restores and goes on to the same output', async () => {
      const lean = sparse(session.snapshot({ dropCodeCache: true }));
      session.free();
      const { restored, output } = await restoreOf(dense(lean), first);
      await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(output()).toBe(EXPECTED);
    });

    test('taken with dropCodeCache leaves the session that took it running to the same output', async () => {
      session.snapshot({ dropCodeCache: true });
      await expect(finish(session)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(text(first.out)).toBe(EXPECTED);
    });

    // What a restore does with the files the snapshot held open when their names changed between the snapshot and the restore (host.h, "A description follows
    // its file"): reopening must identify the same file. Its contents may have changed.
    describe('restored after a change of the file it held open', () => {
      // Takes the snapshot, frees the session, changes the files through the host of the restore, and restores.
      async function restoredAfter(change: (host: ReturnType<typeof hosts>) => void) {
        const snapshot = session.snapshot();
        session.free();
        const rest = sinks();
        const host = hosts(rest.io);
        change(host);
        const restored = await restore({ ...loaded, host, snapshot });
        const r = await finish(restored);
        return { r, output: text(first.out) + text(rest.out) };
      }

      test('a file truncated in between is read to its new end, as a kernel does', async () => {
        const { r, output } = await restoredAfter((host) => {
          const fd = host.open(bytes('/file.txt'), O_WRONLY, 0);
          expect(fd).toBeGreaterThanOrEqual(3);
          expect(host.ftruncate(fd, 8n)).toBe(0);   // "one\ntwo\n": where the loop of the guest is
          host.close(fd);
        });
        expect(r).toEqual({ kind: 'exit', code: 0 });
        expect(output).toBe('start\ngot one\n20000\ngot two\n20000\nend\n');
      });

      test('a file renamed in between stops the run by name', async () => {
        const { r } = await restoredAfter((host) => expect(host.rename(bytes('/file.txt'), bytes('/moved.txt'))).toBe(0));
        expect(r).toEqual({ kind: 'stop', reason: 'unimplemented', message: STALE, pid: 100 });
      });

      function inode(host: ReturnType<typeof hosts>, path: string): bigint {
        const stat = new Uint8Array(96);
        expect(host.stat(bytes(path), 0, stat)).toBe(0);
        return new DataView(stat.buffer).getBigUint64(0, true);
      }

      function createFile(host: ReturnType<typeof hosts>, path: string): void {
        const fd = host.open(bytes(path), O_WRONLY | O_CREAT | O_EXCL, 0o644);
        expect(fd).toBeGreaterThanOrEqual(3);
        expect(host.write(fd, bytes(FILE))).toBe(FILE.length);
        expect(host.close(fd)).toBe(0);
      }

      test('renaming a different file over the saved path stops the run by name', async () => {
        const { r } = await restoredAfter((host) => {
          const original = inode(host, '/file.txt');
          createFile(host, '/replacement');
          const replacement = inode(host, '/replacement');
          expect(replacement).not.toBe(original);
          expect(host.rename(bytes('/replacement'), bytes('/file.txt'))).toBe(0);
          expect(inode(host, '/file.txt')).toBe(replacement);
        });
        expect(r).toEqual({ kind: 'stop', reason: 'unimplemented', message: STALE, pid: 100 });
      });

      test('unlinking the original name and restoring it from a hard link preserves the open file', async () => {
        const { r, output } = await restoredAfter((host) => {
          expect(host.link!(bytes('/file.txt'), bytes('/kept'))).toBe(0);
          expect(host.unlink(bytes('/file.txt'), 0)).toBe(0);
          expect(host.rename(bytes('/kept'), bytes('/file.txt'))).toBe(0);
        });
        expect(r).toEqual({ kind: 'exit', code: 0 });
        expect(output).toBe(EXPECTED);
      });

      test('unlinking the file and creating another with identical contents stops the run', async () => {
        const { r } = await restoredAfter((host) => {
          expect(host.unlink(bytes('/file.txt'), 0)).toBe(0);
          createFile(host, '/file.txt');
        });
        expect(r).toEqual({ kind: 'stop', reason: 'unimplemented', message: STALE, pid: 100 });
      });
    });
  });
});

// This guest snapshots a writable descriptor before its first write. The restored session runs in a separate Node process.
describe('an open regular file restored by another Node process', () => {
  test.each([
    ['original', true, 'exit'],
    ['unverified', true, UNVERIFIED],
    ['original', false, UNVERIFIED],
    ['replacement', true, STALE],
  ] as const)('%s with an identity at snapshot time: %s', async (file, identifyAtOpen, expected) => {
    const root = makeRoot(), target = path.join(root, 'file.txt'), saved = path.join(root, 'snapshot');
    const original = fs.openSync(target, 'r');
    try {
      const first = sinks();
      const host = nodeHost({ root, ...first.io, fileIdentity: identifyAtOpen ? pinnedIdentity(original, 1n) : undefined });
      const session = await start(guestOptions(loaded, elf, host, 'write'));
      try {
        expect(stepUntil(session, first.out, 'opened\n').kind).toBe('yield');
        fs.writeFileSync(saved, serialize(sparse(session.snapshot())));
      } finally {
        session.free();
        host.dispose();
      }
      expect(fs.readFileSync(target, 'utf8')).toBe(FILE);
      if (file === 'replacement') {
        fs.unlinkSync(target);
        fs.writeFileSync(target, FILE);
      }
      const replacement = file === 'replacement' ? fs.openSync(target, 'r') : undefined;
      try {
        const child = fileURLToPath(new URL('./snapshot_writer_restore.ts', import.meta.url));
        const args = [child, root, saved, file, String(fs.fstatSync(original, { bigint: true }).ino)];
        const result = JSON.parse(execFileSync(process.execPath, args, { stdio: ['ignore', 'pipe', 'pipe', replacement ?? original], encoding: 'utf8' }));
        if (expected === 'exit') {
          expect(result).toEqual({ kind: 'exit', code: 0 });
          expect(fs.readFileSync(target, 'utf8')).toBe('OK' + FILE.slice(2));
        } else {
          expect(fs.readFileSync(target, 'utf8')).toBe(FILE);
          expect(result).toEqual({ kind: 'stop', reason: 'unimplemented', message: expected, pid: 100 });
        }
      } finally { if (replacement !== undefined) fs.closeSync(replacement); }
    } finally {
      fs.closeSync(original);
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});

// The memory host numbers its files in the order they were made. A restored run finds the files it held by their inode numbers (host.h, "A description
// follows its file"), so files made again for it, in whatever order, are given the numbers they had.
describe('on the memory host, files made again for a restore', () => {
  const names = ['/file.txt', '/other.txt'];
  const made = (order: string[], numbered?: Record<string, bigint>) => {
    const mem = new MemoryFs();
    for (const name of order) mem.add(name, 'file', { bytes: bytes(FILE), mode: 0o644, ...(numbered ? { ino: numbered[name] } : {}) });
    return mem;
  };
  const inode = (mem: MemoryFs, name: string): bigint => {
    const out = new Uint8Array(64);
    expect(memoryHost({ fs: mem }).stat(bytes(name), 0, out)).toBe(0);
    return new DataView(out.buffer).getBigUint64(0, true);
  };
  const numbers = (): Record<string, bigint> => Object.fromEntries(names.map((name) => [name, inode(made(names), name)]));
  const backwards = [...names].reverse();

  let snapshot: Snapshot;
  let first: Sinks;
  beforeEach(async () => {
    first = sinks();
    const session = await start(guestOptions(loaded, elf, memoryHost({ fs: made(names), ...first.io })));
    stepUntil(session, first.out, SECOND_LINE);
    snapshot = session.snapshot();
    session.free();
  });
  const restoredOn = async (mem: MemoryFs) => {
    const rest = sinks();
    const restored = await restore({ ...loaded, host: memoryHost({ fs: mem, ...rest.io }), snapshot });
    return { r: await finish(restored), output: text(first.out) + text(rest.out) };
  };

  test('in another order, with other inode numbers, stop the run by name', async () => {
    expect((await restoredOn(made(backwards))).r).toEqual({ kind: 'stop', reason: 'unimplemented', message: STALE, pid: 100 });
  });

  test('in another order, with the inode numbers they had, are the files the run held', async () => {
    expect(await restoredOn(made(backwards, numbers()))).toEqual({ r: { kind: 'exit', code: 0 }, output: EXPECTED });
  });

  test('refuse an inode number that another file has', () => {
    const mem = made(backwards, numbers());
    expect(() => mem.add('/twice', 'file', { ino: numbers()['/file.txt'] })).toThrow(/inode number/);
  });

  test('made after are given a number that no file has', () => {
    const taken = numbers(), mem = made(backwards, taken);
    mem.add('/later', 'file');
    expect(Object.values(taken)).not.toContain(inode(mem, '/later'));
  });
});
