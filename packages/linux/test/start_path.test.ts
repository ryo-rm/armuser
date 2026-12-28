// Starting a program by its path, and the user, the groups and the working directory it starts with (StartOptions).

import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { MemoryFs, memoryHost, spawn } from '@armuser/linux/host-memory';
import { run, start } from '@armuser/linux';
import { WHO, whoSaid as said } from './who_guest.ts';

function root(): MemoryFs {
  const fs = new MemoryFs();
  fs.add('/work', 'dir', { mode: 0o755 });
  fs.add('/who', 'file', { bytes: WHO, mode: 0o755 });
  fs.add('/work/script', 'file', { bytes: new TextEncoder().encode('#!/who\n'), mode: 0o755 });
  return fs;
}

describe('start', () => {
  test('runs the file at path as the user, with the groups and in the directory it is given', async ({ module }) => {
    const out: Uint8Array[] = [];
    const host = memoryHost({ fs: root(), stdout: (bytes) => void out.push(bytes.slice()) });
    await expect(run({ module, host, path: 'script', argv: ['script'], cwd: '/work', uid: 1000, gid: 1001, groups: [5, 4] })).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(said(out)).toEqual({ cwd: '/work', uid: 1000, gid: 1001, groups: [4, 5] });
  });

  test('brings the files that are not at hand before it resolves', async ({ module }) => {
    const out: Uint8Array[] = [];
    const host = memoryHost({ fs: root(), stdout: (bytes) => void out.push(bytes.slice()) });
    const asked: string[] = [];
    let late = true;
    const lazy = { ...host, read: (fd: number, into: Uint8Array) => (late && fd > 2 ? -0x10000 : host.read(fd, into)), supplyFile: async (want: { path: string }) => { asked.push(want.path); late = false; } };
    await expect(run({ module, host: lazy, path: '/who', argv: ['who'] })).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(asked).toEqual(['/who']);
    expect(said(out).cwd).toBe('/');
  });

  test('rejects with the name of a file that cannot be run', async ({ module }) => {
    await expect(start({ module, host: memoryHost({ fs: root() }), path: '/none', argv: ['none'] })).rejects.toMatchObject({ code: 'ERR_ARMUSER_HOST', message: expect.stringContaining('/none cannot be run: errno 2') });
  });

  test('takes elf or path, not both and not neither', async ({ module }) => {
    const host = memoryHost({ fs: root() });
    await expect(start({ module, host, argv: ['x'] })).rejects.toThrow(TypeError);
    await expect(start({ module, host, argv: ['x'], elf: WHO, path: '/who' })).rejects.toThrow(TypeError);
  });

  test.each([{ uid: -1 }, { gid: 2 ** 32 }, { uid: 2 ** 32 - 1 }, { gid: 2 ** 32 - 1 }, { groups: [2 ** 32 - 1] }, { groups: [1.5] }, { cwd: 'work' }])('refuses %o', async (bad) => {
    await expect(start({ module: new URL('file:///unused'), host: memoryHost(), path: '/who', argv: ['who'], ...bad })).rejects.toThrow(RangeError);
  });
});

describe('spawn', () => {
  test('runs a script as the user, with the groups, the directory and the memory it is given', async ({ module }) => {
    const child = spawn({ module, fs: root(), path: '/work/script', argv: ['script'], cwd: '/work', uid: 1000, gid: 1001, groups: [4], memoryBytes: 16 << 20 });
    const out = new Uint8Array(await new Response(child.stdout).arrayBuffer());
    await expect(child.outcome).resolves.toEqual({ kind: 'exit', code: 0 });
    expect(said([out])).toEqual({ cwd: '/work', uid: 1000, gid: 1001, groups: [4] });
  });

  test('ends a script by a kill while its interpreter is being fetched', async ({ module }) => {
    const fs = new MemoryFs();
    fs.add('/who', 'file', { later: WHO.length, mode: 0o755 });
    fs.add('/script', 'file', { bytes: new TextEncoder().encode('#!/who\n'), mode: 0o755 });
    const asked = Promise.withResolvers<void>();
    const child = spawn({ module, fs, argv: ['/script'], stderr: 'ignore', fetchFile: () => { asked.resolve(); return new Promise<never>(() => {}); } });
    await asked.promise;
    expect(child.kill('SIGKILL')).toBe(true);
    await expect(child.outcome).resolves.toMatchObject({ kind: 'signal', signal: 'SIGKILL', pid: 0 });
  });

  test('refuses a memory size as start does', async ({ module }) => {
    const child = spawn({ module, fs: root(), argv: ['/who'], memoryBytes: 1 });
    await expect(child.outcome).rejects.toThrow(RangeError);
    await child.stdout.cancel().catch(() => {});
  });
});
