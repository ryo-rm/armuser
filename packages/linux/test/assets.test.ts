import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect } from 'vitest';
import { pinned } from '../../../tests/support/pinned.ts';
import { linuxTest as base } from './fixtures.ts';
import { readRoot } from '@armuser/linux/assets';
import { spawn } from '@armuser/linux/host-memory';
import { SVC, movz, tinyElf } from '../../../tests/support/guest.ts';

const text = (bytes: Uint8Array) => new TextDecoder().decode(bytes);
const SUB_X1_SP_4096 = 0xd14007e1;
const MOV_X2_X0 = 0xaa0003e2;
// n = read(0, buf, 4096); write(1, buf, n); exit_group(0)
const CAT = tinyElf([SUB_X1_SP_4096, movz(0, 0), movz(2, 4096), movz(8, 63), SVC, MOV_X2_X0, movz(0, 1), movz(8, 64), SVC, movz(0, 0), movz(8, 94), SVC]);
const ODD = '/bin/odd name%#?é.bin';

function directory(dir: string) {
  const asked: string[] = [];
  const fetch = async (url: URL): Promise<Response> => {
    asked.push(decodeURIComponent(url.pathname));
    try { return new Response(fs.readFileSync(path.join(dir, decodeURIComponent(url.pathname)))); } catch { return new Response(null, { status: 404 }); }
  };
  return { fetch, asked };
}

const test = base
  .extend('base', ({ module }) => ({ module }))
  .extend('armuser', ({ runChild }) => {
    const manifestUrl = new URL(import.meta.resolve('@armuser/linux/package.json'));
    const command = fileURLToPath(new URL((JSON.parse(fs.readFileSync(manifestUrl, 'utf8')) as { bin: { armuser: string } }).bin.armuser, manifestUrl));
    return async (args: string[], preload: string[] = []) => {
      const { status, stdout, stderr } = await runChild(process.execPath, [...preload, command, ...args], { env: { ARMUSER_MODULE: undefined }, allowFailure: true, timeout: 60000 });
      return { status, stdout, stderr };
    };
  })
  .extend('written', async ({ tempDir, armuser }) => {
    const root = path.join(tempDir, 'guest'), out = path.join(tempDir, 'out');
    fs.mkdirSync(path.join(root, 'bin'), { recursive: true });
    fs.writeFileSync(path.join(root, 'bin', 'cat'), CAT, { mode: 0o755 });
    fs.writeFileSync(path.join(root, ODD.slice(1)), CAT, { mode: 0o755 });
    fs.symlinkSync('cat', path.join(root, 'bin', 'link'));
    fs.mkdirSync(path.join(root, 'etc'));
    fs.writeFileSync(path.join(root, 'etc', 'motd'), 'hello\n', { mode: 0o600 });
    const result = await armuser(['--root', root, '--write-assets', out]);
    return { root, out, tempDir, armuser, result };
  });

test('spawn loads the dynamic interpreter from the assets without a preload', async ({ hostRoot, tempDir, runChild, musl, armuser, module }) => {
  for (const archive of [musl, pinned('alpine-busybox-1.37.0-r32.apk')]) {
    await runChild('tar', ['-xzf', archive, '-C', hostRoot, '--exclude', '.*']);
  }
  const out = path.join(tempDir, 'assets');
  expect((await armuser(['--root', hostRoot, '--write-assets', out])).status).toBe(0);
  const child = spawn({ ...await readRoot(directory(out)), module, argv: ['/bin/busybox', 'echo', 'loaded'] });
  expect(await new Response(child.stdout).text()).toBe('loaded\n');
  expect(await child.outcome).toEqual({ kind: 'exit', code: 0 });
});

test.for([2, 25 * 1024 * 1024 + 1, 2 ** 31])('rejects inconsistent or excessive file size %i as a format error', async (size) => {
  const source = async (url: URL) => new Response(url.pathname === '/files.json' ? JSON.stringify({ format: 1, files: [['/x', 'file', { mode: 420, size }]] }) : 'x');
  if (size === 2) {
    const root = await readRoot(source);
    await expect(root.fetchFile('/x', new AbortController().signal)).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
  }
  await expect(readRoot(source, { preload: size === 2 ? ['/x'] : [] })).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
});

describe('--write-assets', () => {
  test.for(['remove', 'resize'])('reports an entry changed during the copy (%s)', async (change, { written: { root, out, armuser } }) => {
    const script = `import fs from 'node:fs';
      const copy = fs.copyFileSync;
      fs.copyFileSync = (from, to) => {
        if (from.endsWith('/motd')) fs.${change === 'remove' ? 'unlinkSync' : 'truncateSync'}(from);
        copy(from, to);
      };`;
    const result = await armuser(['--root', root, '--write-assets', out], ['--import', 'data:text/javascript,' + encodeURIComponent(script)]);
    expect(result.stderr).toMatch(change === 'remove' ? /motd.*disappeared/ : /motd.*size/);
    expect(result.status).not.toBe(0);
  });

  test('reports skipped FIFOs separately from the files written', async ({ written: { armuser, root, out }, runChild }) => {
    await runChild('mkfifo', [path.join(root, 'fifo')]);
    const result = await armuser(['--root', root, '--write-assets', out]);
    expect(result.stderr).toMatch(/skip.*FIFO.*fifo/i);
    expect(result.stdout.trim()).toBe(`assets: 6 files of ${root}`);
  });

  test('writes the files of the root as assets named by characters every upload accepts, and says how many', ({ written: { root, out, result } }) => {
    const names = fs.readdirSync(out, { recursive: true, encoding: 'utf8' });
    expect([result.status, result.stdout.trim(), names.filter((n) => /[^A-Za-z0-9_./-]/.test(n)), names.includes('files.json')]).toEqual([0, `assets: 6 files of ${root}`, [], true]);
  });

  test('replaces the directory of an earlier run, and keeps it when the new one fails', async ({ written: { root, out, tempDir, armuser } }) => {
    const before = fs.readdirSync(out).sort();
    const oversized = path.join(tempDir, 'oversized');
    fs.mkdirSync(oversized);
    fs.writeFileSync(path.join(oversized, 'first'), 'copy this before the oversized file');
    fs.closeSync(fs.openSync(path.join(oversized, 'last'), 'w'));
    fs.truncateSync(path.join(oversized, 'last'), 25 * 1024 * 1024 + 1);
    for (const [args, error] of [
      [['--root', path.join(tempDir, 'missing'), '--write-assets', out], /--root .*missing: no such file or directory/],
      [['--root', oversized, '--write-assets', out], /last exceeds the Workers asset limit of 25 MiB/],
      [['--root', root, '--write-assets', path.join(root, 'inside')], /outside the guest root/],
    ] as const) {
      const run = await armuser([...args]);
      expect([run.status, run.stderr]).toEqual([125, expect.stringMatching(error)]);
      expect(fs.readdirSync(out).sort()).toEqual(before);
    }
    expect(fs.existsSync(path.join(root, 'inside'))).toBe(false);
    expect(fs.readdirSync(tempDir).sort()).toEqual(['guest', 'out', 'oversized']);
  });

  describe('never removes or replaces what it did not write', () => {
    const listing = (dir: string) => Object.fromEntries(fs.readdirSync(dir, { recursive: true, encoding: 'utf8' }).sort().map((name) => {
      const full = path.join(dir, name);
      return [name, fs.statSync(full).isDirectory() ? null : fs.readFileSync(full, 'utf8')];
    }));
    const refused = async (armuser: (args: string[]) => Promise<{ status: number | null; stderr: string }>, args: string[], error: RegExp, kept: string) => {
      const before = listing(kept);
      const run = await armuser(args);
      expect([run.status, run.stderr]).toEqual([125, expect.stringMatching(error)]);
      expect(listing(kept)).toEqual(before);
    };

    test('an output directory that contains the root', async ({ written: { root, tempDir, armuser } }) => {
      await refused(armuser, ['--root', root, '--write-assets', tempDir], /contains the guest root/, tempDir);
    });

    test('an output directory in the root that is named with other letters, on a file system that does not tell them apart', async ({ skip, written: { root, tempDir, armuser } }) => {
      const alias = path.join(tempDir, 'GUEST');
      skip(!fs.existsSync(alias), 'the file system is case-sensitive');
      await refused(armuser, ['--root', root, '--write-assets', path.join(alias, 'later')], /outside the guest root/, root);
      await refused(armuser, ['--root', alias, '--write-assets', path.join(root, 'later')], /outside the guest root/, root);
    });

    test('an output directory that the root contains, whether it exists or not', async ({ written: { root, armuser } }) => {
      fs.mkdirSync(path.join(root, 'sub'));
      fs.writeFileSync(path.join(root, 'sub', 'precious'), 'keep');
      await refused(armuser, ['--root', root, '--write-assets', path.join(root, 'sub')], /outside the guest root/, root);
      await refused(armuser, ['--root', root, '--write-assets', path.join(root, 'later')], /outside the guest root/, root);
    });

    test('the project directory, where the root is a subdirectory: --root rootfs --write-assets .', async ({ written: { root, tempDir, armuser } }) => {
      const project = path.join(tempDir, 'project');
      fs.mkdirSync(path.join(project, 'rootfs', 'bin'), { recursive: true });
      fs.cpSync(path.join(root, 'bin'), path.join(project, 'rootfs', 'bin'), { recursive: true });
      fs.writeFileSync(path.join(project, 'important.txt'), 'do not lose');
      const before = listing(project);
      const run = await armuser(['--root', path.join(project, 'rootfs'), '--write-assets', project]);
      expect([run.status, listing(project)]).toEqual([125, before]);
    });

    test('a directory with other contents than the empty one, or the one this command wrote', async ({ written: { root, out, tempDir, armuser } }) => {
      const other = path.join(tempDir, 'other');
      fs.mkdirSync(other);
      fs.writeFileSync(path.join(other, 'notes.txt'), 'mine');
      await refused(armuser, ['--root', root, '--write-assets', other], /not empty/, other);
      fs.writeFileSync(path.join(out, 'extra.txt'), 'added by hand');
      await refused(armuser, ['--root', root, '--write-assets', out], /not empty/, out);
      fs.rmSync(path.join(out, 'extra.txt'));
      fs.writeFileSync(path.join(out, 'root', 'extra'), 'added by hand');
      await refused(armuser, ['--root', root, '--write-assets', out], /not empty/, out);
    });

    test('a file, and a directory whose files.json is of another format or not a list of files', async ({ written: { root, out, tempDir, armuser } }) => {
      const file = path.join(tempDir, 'afile');
      fs.writeFileSync(file, 'x');
      const run = await armuser(['--root', root, '--write-assets', file]);
      expect([run.status, fs.readFileSync(file, 'utf8')]).toEqual([125, 'x']);
      for (const manifest of ['[]', '{"format":7,"files":[]}', 'not json']) {
        fs.writeFileSync(path.join(out, 'files.json'), manifest);
        await refused(armuser, ['--root', root, '--write-assets', out], /not empty/, out);
      }
    });

    test('replaces an empty directory and one that this command wrote', async ({ written: { root, out, tempDir, armuser } }) => {
      const empty = path.join(tempDir, 'empty');
      fs.mkdirSync(empty);
      expect([(await armuser(['--root', root, '--write-assets', empty])).status, (await armuser(['--root', root, '--write-assets', out])).status]).toEqual([0, 0]);
      expect(fs.readdirSync(empty).sort()).toEqual(['files.json', 'root']);
    });
  });

  test('writes a name that holds U+FFFD itself, which is valid UTF-8', async ({ written: { root, out, armuser } }) => {
    fs.writeFileSync(path.join(root, 'etc', 'a\uFFFDb'), 'replacement');
    expect((await armuser(['--root', root, '--write-assets', out])).status).toBe(0);
    const files = await readRoot(directory(out).fetch);
    expect(files.fs.snapshot(() => 'k')).toContain('a\uFFFDb');
  });

  describe('files.json', () => {
    test('is versioned and describes each file by its size, not by the options of a JavaScript call', ({ written: { out } }) => {
      const manifest = JSON.parse(fs.readFileSync(path.join(out, 'files.json'), 'utf8')) as { format: number; files: unknown[][] };
      expect([Object.keys(manifest), manifest.format]).toEqual([['format', 'files'], 1]);
      expect(manifest.files).toContainEqual(['/bin/cat', 'file', { mode: 0o755, size: CAT.length }]);
      expect(manifest.files).toContainEqual(['/bin/link', 'link', { mode: expect.any(Number), target: 'cat' }]);
      expect(JSON.stringify(manifest)).not.toContain('later');
    });
  });

  test('is refused with a program to run, and is a usage error without --root', async ({ written: { armuser, out } }) => {
    expect((await armuser(['--write-assets', out])).status).toBe(125);
    expect((await armuser(['--root', out, '--write-assets', out, './program'])).status).toBe(125);
  });
});

describe('readRoot', () => {
  test('declares the files of the root as the memory host takes them, and spawns a program of it by its path', async ({ base, written: { out } }) => {
    const { fetch } = directory(out), root = await readRoot(fetch);
    const child = spawn({ ...base, ...root, argv: ['/bin/link'], stdin: new TextEncoder().encode('from the assets') });
    expect(text(await new Response(child.stdout).bytes())).toBe('from the assets');
    expect(await child.outcome).toEqual({ kind: 'exit', code: 0 });
  });

  test('keeps a name that an upload would refuse apart from every other', async ({ base, written: { out } }) => {
    const root = await readRoot(directory(out).fetch);
    const child = spawn({ ...base, ...root, argv: [ODD], stdin: new TextEncoder().encode('odd') });
    expect(text(await new Response(child.stdout).bytes())).toBe('odd');
  });

  test('gives the same inode number to a file each time it reads the root', async ({ written: { out } }) => {
    const { fetch } = directory(out), first = await readRoot(fetch), second = await readRoot(fetch);
    expect(first.fs.snapshot(() => 'k')).toBe(second.fs.snapshot(() => 'k'));
  });

  test('fetches the bytes of a file when a guest needs them, and once for all the guests that read the same assets', async ({ base, written: { out } }) => {
    const { fetch, asked } = directory(out);
    const guests = [1, 2].map(async () => new Response(spawn({ ...base, ...await readRoot(fetch), argv: ['/bin/cat'], stdin: new TextEncoder().encode('x') }).stdout).bytes());
    await Promise.all(guests);
    expect(asked.filter((name) => name !== '/files.json').length).toBe(1);
    expect(asked.filter((name) => name === '/files.json').length).toBe(1);
  });

  test('has the contents of the files named by `preload` at hand before anything is fetched', async ({ written: { out } }) => {
    const { fetch, asked } = directory(out);
    const root = await readRoot(fetch, { preload: ['/etc/motd'] });
    expect(asked.filter((name) => name.startsWith('/root/')).length).toBe(1);
    expect(text(await root.fetchFile('/etc/motd', new AbortController().signal))).toBe('hello\n');
    expect(asked.filter((name) => name.startsWith('/root/')).length).toBe(1);
  });

  test('rejects when the list of files is not there, and when a file is not', async ({ written: { out } }) => {
    await expect(readRoot(directory(path.join(out, 'nothing')).fetch)).rejects.toThrow(/files\.json.*404/);
    const root = await readRoot(directory(out).fetch);
    fs.rmSync(path.join(out, 'root'), { recursive: true });
    await expect(root.fetchFile('/bin/cat', new AbortController().signal)).rejects.toThrow(/404/);
  });

  test('refuses a list of another format by name, and one that is not a list of files', async ({ written: { out } }) => {
    const manifest = path.join(out, 'files.json'), asked = (text: string) => { fs.writeFileSync(manifest, text); return readRoot(directory(out).fetch); };
    await expect(asked('{"format":2,"files":[]}')).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT', message: expect.stringMatching(/format 2.*reads format 1/) });
    await expect(asked('[["/a","dir",{"mode":493}]]')).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT', message: expect.stringMatching(/no format/) });
    await expect(asked('{"format":1,"files":[["/a","pipe",{"mode":1}]]}')).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
    await expect(asked('not json')).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
  });

  test('names a format that is a string as a string, and does not say that it reads what it declares', async ({ written: { out } }) => {
    const manifest = path.join(out, 'files.json');
    fs.writeFileSync(manifest, '{"format":"1","files":[]}');
    const message = await readRoot(directory(out).fetch).then(() => '', (e: Error) => e.message);
    expect(message).toMatch(/declares format "1", which this reader does not know/);
  });

  test.for([
    ['a path that is not absolute', '["x","dir",{"mode":493}]'],
    ['a path with a dot-dot component', '["/a/../b","dir",{"mode":493}]'],
    ['a mode with bits above the permissions and the special ones', '["/a","dir",{"mode":99999999}]'],
    ['a file below a file', '["/f","file",{"mode":420,"size":1}],["/f/g","file",{"mode":420,"size":1}]'],
    ['a file below a directory that is not listed', '["/nodir/f","file",{"mode":420,"size":1}]'],
  ] as const)('refuses a list with %s as damaged, by its format code', async ([, entries], { written: { out } }) => {
    fs.writeFileSync(path.join(out, 'files.json'), `{"format":1,"files":[${entries}]}`);
    await expect(readRoot(directory(out).fetch)).rejects.toMatchObject({ code: 'ERR_ARMUSER_FORMAT' });
  });

  test('keeps what it fetched for as long as the source object lives, and shares nothing with another source', async ({ written: { out } }) => {
    const first = directory(out), second = directory(out);
    await readRoot(first.fetch);
    await readRoot(first.fetch);
    await readRoot(second.fetch);
    expect([first.asked, second.asked]).toEqual([['/files.json'], ['/files.json']]);
  });

  test('plain fetch from a URL base, over HTTP', async ({ written: { out } }) => {
    const server = http.createServer((request, response) => {
      const file = path.join(out, decodeURIComponent(request.url!.replace(/^\/guest/, '')));
      if (!request.url!.startsWith('/guest/') || !fs.existsSync(file)) { response.writeHead(404).end(); return; }
      response.end(fs.readFileSync(file));
    });
    await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
    try {
      const base = `http://127.0.0.1:${(server.address() as { port: number }).port}/guest`;
      const root = await readRoot((url) => fetch(base + url.pathname));
      expect(text(await root.fetchFile('/etc/motd', new AbortController().signal))).toBe('hello\n');
    } finally {
      await new Promise((resolve) => server.close(resolve));
    }
  });

  test('reads from an object with a fetch method, which is called as a method', async ({ written: { out } }) => {
    const { fetch } = directory(out), root = await readRoot({ fetch });
    expect(text(await root.fetchFile('/etc/motd', new AbortController().signal))).toBe('hello\n');
  });

  test('is the only name of the entry', async () => {
    expect(Object.keys(await import('@armuser/linux/assets'))).toEqual(['readRoot']);
  });
});
