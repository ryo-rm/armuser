// Snapshot and restore of a run (include/armuser/linux.h, "Snapshot and restore"): the guest of guests/snapshot.c prints, reads a file line by line, forks a child
// for each line and prints again. The run is stopped by its budget in the middle, the linear memory is copied, a new instance of the module gets the memory
// back and a new host, and the run goes on. The output of the two halves together must equal an uninterrupted run, on each of the two hosts.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { serialize } from 'node:v8';
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { restore, start } from '@armuser/linux';
import { nodeHost } from '@armuser/linux/host-node';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { dense, sparse } from '@armuser/linux/snapshot';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { CUTS, EXPECTED, FILE, finish, guestOptions, pinnedIdentity, sinks, stepUntil, text } from './snapshot_run.ts';

const bytes = (s: string) => new TextEncoder().encode(s);
const STALE = 'unimplemented restore of a file that was removed, renamed or replaced since the snapshot (the host cannot reopen it by its path)';
const UNVERIFIED = 'unimplemented restore of a regular file without a persistent host file identity';
const O_WRONLY = 1, O_CREAT = 0o100, O_EXCL = 0o200;
const SECOND_LINE = 'got two\n';

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  const hostsTest = test
    .extend('hosts', ({ snapshotRoot: root, resources }) => {
      if (kind !== 'node') return hostFactory(kind, root);
      const anchor = fs.openSync(path.join(root, 'file.txt'), 'r');
      resources.defer(() => fs.closeSync(anchor));
      const fileIdentity = pinnedIdentity(anchor, 1n);
      return (io: Parameters<ReturnType<typeof hostFactory>>[0] = {}) => resources.use(nodeHost({ root, ...io, fileIdentity }));
    })
    .extend('cutAt', ({ loaded, snapshotElf: elf, hosts, resources }) => async function (until: string) {
      const first = sinks();
      const session = resources.use(await start(guestOptions(loaded, elf, hosts(first.io))));
      expect(stepUntil(session, first.out, until).kind).toBe('yield');
      return { session, first, before: text(first.out) };
    })
    .extend('restoreOf', ({ loaded, hosts }) => async function (snapshot: Parameters<typeof restore>[0]['snapshot'], first: { out: Buffer[] }, more: object = {}) {
      const rest = sinks();
      const restored = await restore({ ...loaded, host: hosts(rest.io), snapshot, ...more });
      return { restored, rest, output: () => text(first.out) + text(rest.out) };
    });

  hostsTest('a run without a snapshot exits and writes the output the others must have', async ({ loaded, snapshotElf: elf, hosts }) => {
    const { out, err, io } = sinks();
    using session = await start(guestOptions(loaded, elf, hosts(io)));
    await expect(finish(session)).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(text(out)).toBe(EXPECTED);
    expect(text(err)).toBe('');
  });

  describe.each(Object.entries(CUTS))('a run stopped %s', (_, until) => {
    hostsTest('is cut in the middle of its output', async ({ cutAt }) => {
      const stopped = await cutAt(until);
      using session = stopped.session;
      const { before } = stopped;
      session.free();
      expect(before.length).toBeGreaterThan(0);
      expect(before.length).toBeLessThan(EXPECTED.length);
    });

    hostsTest('restored into a new instance with a new host goes on to the same output', async ({ cutAt, restoreOf }) => {
      const stopped = await cutAt(until);
      using session = stopped.session;
      const { first } = stopped;
      const snapshot = session.snapshot();
      session.free();   // the first instance is gone: nothing of it may be needed
      const resumed = await restoreOf(snapshot, first);
      using restored = resumed.restored;
      const { rest, output } = resumed;
      await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(output()).toBe(EXPECTED);
      expect(text(rest.err)).toBe('');
    });

    hostsTest('has no mutable global of the module', async ({ cutAt }) => {
      const stopped = await cutAt(until);
      using session = stopped.session;
      const snapshot = session.snapshot();
      session.free();
      expect(snapshot.globals).toEqual([]);
    });

    hostsTest('in its sparse form holds less than half of its memory', async ({ cutAt }) => {
      const stopped = await cutAt(until);
      using session = stopped.session;
      const snapshot = session.snapshot();
      session.free();
      expect(sparse(snapshot).bytes).toBeLessThan(snapshot.memory.length / 2);
    });
  });

  describe('a snapshot taken in the pipeline of the second line', () => {
    const stoppedRunTest = hostsTest.extend('stoppedRun', ({ cutAt }) => cutAt(SECOND_LINE));

    stoppedRunTest('in its sparse form restores as it is, with no whole copy of the memory in between', async ({ stoppedRun: { session, first }, restoreOf }) => {
      const thin = sparse(session.snapshot());
      session.free();
      const resumed = await restoreOf(thin, first);
      using restored = resumed.restored;
      const { output } = resumed;
      await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(output()).toBe(EXPECTED);
    });

    stoppedRunTest('in its sparse form with pages that arrive one at a time is written into the memory as they come', async ({ stoppedRun: { session, first }, restoreOf }) => {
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
      const resumed = await restoreOf({ ...thin, pages: arriving() }, first);
      using restored = resumed.restored;
      const { output } = resumed;
      expect(handed).toBe(thin.pages.length);
      await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(output()).toBe(EXPECTED);
    });

    stoppedRunTest('restored twice gives the same output twice', async ({ stoppedRun: { session, first, before }, restoreOf }) => {
      const snapshot = session.snapshot();
      session.free();
      const outputs: string[] = [];
      for (let i = 0; i < 2; i++) {
        const resumed = await restoreOf(snapshot, first);
        using restored = resumed.restored;
        const { rest } = resumed;
        await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
        outputs.push(before + text(rest.out));
      }
      expect(outputs).toEqual([EXPECTED, EXPECTED]);
    });

    stoppedRunTest('taken with dropCodeCache has fewer non-zero bytes than one with the decoded code', ({ stoppedRun: { session } }) => {
      const whole = sparse(session.snapshot()).bytes;   // the first copy: the one that drops the code cache drops it from the session too
      expect(sparse(session.snapshot({ dropCodeCache: true })).bytes).toBeLessThan(whole);
    });

    stoppedRunTest('taken with dropCodeCache restores and goes on to the same output', async ({ stoppedRun: { session, first }, restoreOf }) => {
      const lean = sparse(session.snapshot({ dropCodeCache: true }));
      session.free();
      const resumed = await restoreOf(dense(lean), first);
      using restored = resumed.restored;
      const { output } = resumed;
      await expect(finish(restored)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(output()).toBe(EXPECTED);
    });

    stoppedRunTest('taken with dropCodeCache leaves the session that took it running to the same output', async ({ stoppedRun: { session, first } }) => {
      session.snapshot({ dropCodeCache: true });
      await expect(finish(session)).resolves.toEqual({ kind: 'exit', code: 0 });
      expect(text(first.out)).toBe(EXPECTED);
    });

    // What a restore does with the files the snapshot held open when their names changed between the snapshot and the restore (host.h, "A description follows
    // its file"): reopening must identify the same file. Its contents may have changed.
    describe('restored after a change of the file it held open', () => {
      const restoredAfterTest = stoppedRunTest
        .extend('restoredAfter', ({ hosts, stoppedRun: { session, first }, loaded }) => async function (change: (host: ReturnType<typeof hosts>) => void) {
          const snapshot = session.snapshot();
          session.free();
          const rest = sinks();
          const host = hosts(rest.io);
          change(host);
          using restored = await restore({ ...loaded, host, snapshot });
          const r = await finish(restored);
          return { r, output: text(first.out) + text(rest.out) };
        })
        .extend('inode', ({ hosts }) => function (host: ReturnType<typeof hosts>, path: string): bigint {
          const stat = new Uint8Array(96);
          expect(host.stat(bytes(path), 0, stat)).toBe(0);
          return new DataView(stat.buffer).getBigUint64(0, true);
        })
        .extend('createFile', ({ hosts }) => function (host: ReturnType<typeof hosts>, path: string): void {
          const fd = host.open(bytes(path), O_WRONLY | O_CREAT | O_EXCL, 0o644);
          expect(fd).toBeGreaterThanOrEqual(3);
          expect(host.write(fd, bytes(FILE))).toBe(FILE.length);
          expect(host.close(fd)).toBe(0);
        });

      restoredAfterTest('a file truncated in between is read to its new end, as a kernel does', async ({ restoredAfter }) => {
        const { r, output } = await restoredAfter((host) => {
          const fd = host.open(bytes('/file.txt'), O_WRONLY, 0);
          expect(fd).toBeGreaterThanOrEqual(3);
          expect(host.ftruncate(fd, 8n)).toBe(0);   // "one\ntwo\n": where the loop of the guest is
          host.close(fd);
        });
        expect(r).toEqual({ kind: 'exit', code: 0 });
        expect(output).toBe('start\ngot one\n20000\ngot two\n20000\nend\n');
      });

      restoredAfterTest('a file renamed in between stops the run by name', async ({ restoredAfter }) => {
        const { r } = await restoredAfter((host) => expect(host.rename(bytes('/file.txt'), bytes('/moved.txt'))).toBe(0));
        expect(r).toEqual({ kind: 'stop', reason: 'unimplemented', message: STALE, pid: 100 });
      });

      restoredAfterTest('renaming a different file over the saved path stops the run by name', async ({ restoredAfter, inode, createFile }) => {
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

      restoredAfterTest('unlinking the original name and restoring it from a hard link preserves the open file', async ({ restoredAfter }) => {
        const { r, output } = await restoredAfter((host) => {
          expect(host.link!(bytes('/file.txt'), bytes('/kept'))).toBe(0);
          expect(host.unlink(bytes('/file.txt'), 0)).toBe(0);
          expect(host.rename(bytes('/kept'), bytes('/file.txt'))).toBe(0);
        });
        expect(r).toEqual({ kind: 'exit', code: 0 });
        expect(output).toBe(EXPECTED);
      });

      restoredAfterTest('unlinking the file and creating another with identical contents stops the run', async ({ restoredAfter, createFile }) => {
        const { r } = await restoredAfter((host) => {
          expect(host.unlink(bytes('/file.txt'), 0)).toBe(0);
          createFile(host, '/file.txt');
        });
        expect(r).toEqual({ kind: 'stop', reason: 'unimplemented', message: STALE, pid: 100 });
      });
    });
  });
});

// The guest renames and removes what it holds open, is snapshotted, and goes on with a new host over the same files.
describe.each(HOST_KINDS)('a run that moved what it holds open, restored on the %s host', (kind) => {
  const movedTest = test.extend('runCut', ({ snapshotRoot: root, loaded, snapshotElf: elf, resources }) => async function (held: string, program: string, ...more: string[]) {
    fs.mkdirSync(path.join(root, 'd'));
    for (const name of ['a', 'b', 'c']) fs.writeFileSync(path.join(root, 'd', name), name);
    let hosts: (io: Parameters<ReturnType<typeof hostFactory>>[0]) => Parameters<typeof start>[0]['host'];
    if (kind === 'node') {
      const anchor = fs.openSync(path.join(root, held), 'r');
      resources.defer(() => fs.closeSync(anchor));
      const fileIdentity = pinnedIdentity(anchor, 1n);
      hosts = (io) => resources.use(nodeHost({ root, ...io, fileIdentity }));
    } else {
      const memory = hostFactory(kind, root);
      hosts = (io) => memory(io);
    }
    const first = sinks();
    const session = resources.use(await start({ ...guestOptions(loaded, elf, hosts(first.io), program), argv: ['guest', program, ...more] }));
    expect(stepUntil(session, first.out, 'announced\n').kind).toBe('yield');
    const snapshot = session.snapshot();
    session.free();
    const rest = sinks(first.out);
    const r = await finish(await restore({ ...loaded, host: hosts(rest.io), snapshot }));
    return { r, output: text(rest.out) };
  });

  movedTest('a renamed file is reopened by its new name', async ({ runCut }) => {
    await expect(runCut('file.txt', 'file-moved')).resolves.toEqual({ r: { kind: 'exit', code: 0 }, output: 'rename = 0\nannounced\nnext = two\\0a\n' });
  });

  movedTest('a listing of a renamed directory goes on where it was', async ({ runCut }) => {
    const { r, output } = await runCut('d', 'dir-moved');
    expect(r).toEqual({ kind: 'exit', code: 0 });
    expect(output.split('\n').filter((line) => line.startsWith('entry = ')).sort()).toEqual(['entry = a', 'entry = b', 'entry = c']);
    expect(output).toContain('openat a = 1\n');
  });

  movedTest('a descriptor of a removed directory is used and closed as far as the layer answers alone', async ({ runCut }) => {
    await expect(runCut('d', 'dir-removed')).resolves.toEqual({ r: { kind: 'exit', code: 0 }, output: 'rmdir = 0\nannounced\ngetdents64 = ENOENT\nopenat = ENOENT\nclose = 0\n' });
  });

  movedTest('the first call that needs the host handle of a removed directory stops the run by name', async ({ runCut }) => {
    const { r } = await runCut('d', 'dir-removed', 'fstat');
    expect(r).toEqual({ kind: 'stop', reason: 'unimplemented', message: 'unimplemented restore of a directory that was removed while a descriptor held it', pid: 100 });
  });
});

// This guest snapshots a writable descriptor before its first write. The restored session runs in a separate Node process.
describe('an open regular file restored by another Node process', () => {
  test.for([
    ['original', true, 'exit'],
    ['unverified', true, UNVERIFIED],
    ['original', false, UNVERIFIED],
    ['replacement', true, STALE],
  ] as const)('%s with an identity at snapshot time: %s', async ([file, identifyAtOpen, expected], { runChild, snapshotRoot, loaded, modulePath, snapshotElf: elf }) => {
    const root = snapshotRoot, target = path.join(root, 'file.txt'), saved = path.join(root, 'snapshot');
    const original = fs.openSync(target, 'r');
    try {
      {
        const first = sinks();
        using host = nodeHost({ root, ...first.io, fileIdentity: identifyAtOpen ? pinnedIdentity(original, 1n) : () => undefined });
        using session = await start(guestOptions(loaded, elf, host, 'write'));
        expect(stepUntil(session, first.out, 'opened\n').kind).toBe('yield');
        fs.writeFileSync(saved, serialize(sparse(session.snapshot())));
      }
      expect(fs.readFileSync(target, 'utf8')).toBe(FILE);
      if (file === 'replacement') {
        fs.unlinkSync(target);
        fs.writeFileSync(target, FILE);
      }
      const replacement = file === 'replacement' ? fs.openSync(target, 'r') : undefined;
      try {
        const child = fileURLToPath(new URL('./snapshot_writer_restore.ts', import.meta.url));
        const args = [child, modulePath, root, saved, file, String(fs.fstatSync(original, { bigint: true }).ino)];
        const result = JSON.parse((await runChild(process.execPath, args, { fd3: replacement ?? original })).stdout);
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

  const savedRunTest = test
    .extend('savedRun', async ({ loaded, snapshotElf: elf }) => {
      const first = sinks();
      using session = await start(guestOptions(loaded, elf, memoryHost({ fs: made(names), ...first.io })));
      stepUntil(session, first.out, SECOND_LINE);
      const snapshot = session.snapshot();
      return { snapshot, first };
    })
    .extend('restoredOn', ({ loaded, savedRun: { snapshot, first } }) => async (mem: MemoryFs) => {
      const rest = sinks();
      using restored = await restore({ ...loaded, host: memoryHost({ fs: mem, ...rest.io }), snapshot });
      return { r: await finish(restored), output: text(first.out) + text(rest.out) };
    });

  savedRunTest('in another order, with other inode numbers, stop the run by name', async ({ restoredOn }) => {
    expect((await restoredOn(made(backwards))).r).toEqual({ kind: 'stop', reason: 'unimplemented', message: STALE, pid: 100 });
  });

  savedRunTest('in another order, with the inode numbers they had, are the files the run held', async ({ restoredOn }) => {
    expect(await restoredOn(made(backwards, numbers()))).toEqual({ r: { kind: 'exit', code: 0 }, output: EXPECTED });
  });

  savedRunTest('refuse an inode number that another file has', () => {
    const mem = made(backwards, numbers());
    expect(() => mem.add('/twice', 'file', { ino: numbers()['/file.txt'] })).toThrow(/inode number/);
  });

  savedRunTest('made after are given a number that no file has', () => {
    const taken = numbers(), mem = made(backwards, taken);
    mem.add('/later', 'file');
    expect(Object.values(taken)).not.toContain(inode(mem, '/later'));
  });
});
