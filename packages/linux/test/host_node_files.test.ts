// The Node host over a directory of this machine: what it refuses, what it keeps and what it does when the file system answers an error.
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { describe, expect, vi } from 'vitest';
import { kernelOutput, linuxTest as base } from './fixtures.ts';
import { RETIMED_FILE } from './step_guests.ts';
import { transcript } from './transcript.ts';
import { HostError, nodeHost } from '@armuser/linux/host-node';

const O_RDONLY = 0, O_WRONLY = 1, O_RDWR = 2, O_CREAT = 0o100, O_DIRECTORY = 0o40000;
const ENOENT = 2, ENXIO = 6, EFBIG = 27;
const buf = (text: string) => Buffer.from(text);
const modeOf = (h: ReturnType<typeof nodeHost>, p: string) => {
  const b = new Uint8Array(64);
  expect(h.stat(buf(p), 0, b)).toBe(0);
  return new DataView(b.buffer).getUint32(40, true) & 0o7777;
};
// The descriptors of this process, where the system lists them: the check is skipped where it does not.
const descriptors = () => fs.readdirSync('/dev/fd').length;

describe('the Node host', () => {
  const test = base;

  const shared = test.extend('sharedFile', async ({ program, hostRoot }) => {
    const elf = await program('sharedfile');
    fs.mkdirSync(path.join(hostRoot, 'work'));
    fs.mkdirSync(path.join(hostRoot, 'bin'));
    fs.writeFileSync(path.join(hostRoot, 'bin', 'sharedfile'), elf, { mode: 0o755 });
    return elf;
  });

  shared('a guest shares writes with its children through file mappings by default', async ({ module, hostRoot, sharedFile }) => {
    const output = await transcript(module, io => nodeHost({ root: hostRoot, ...io }), sharedFile, ['/bin/sharedfile']);
    expect(output).toBe(kernelOutput('sharedfile'));
  });

  test('shared mappings still alias after utimensat sets a time before birth', async ({ module, hostRoot }) => {
    const file = path.join(hostRoot, 'f');
    fs.writeFileSync(file, 'x');
    const output = await transcript(module, io => nodeHost({ root: hostRoot, ...io }), RETIMED_FILE, ['/guest']);
    expect(output).toBe('ABexit 0\n');
    expect(fs.readFileSync(file, 'utf8')).toBe('B');
  });

  shared('a guest mapping a writable file with an unknown identity stops with its path', async ({ module, hostRoot, sharedFile }) => {
    const output = await transcript(module, io => nodeHost({ root: hostRoot, ...io, fileIdentity: () => undefined }), sharedFile, ['/bin/sharedfile']);
    expect(output).toMatch(/stopped: unimplemented mmap .*\/work\/results/);
  });

  test('a guest can replace a reservation when only the file pages fit', async ({ module, hostRoot, program }) => {
    fs.mkdirSync(path.join(hostRoot, 'work'));
    fs.mkdirSync(path.join(hostRoot, 'dir'));
    fs.writeFileSync(path.join(hostRoot, 'file.txt'), 'one\ntwo\nthree\nfour\n');
    const output = await transcript(module, io => nodeHost({ root: hostRoot, ...io }), await program('filemap'), ['/bin/filemap'], 4);
    expect(output).toBe(kernelOutput('filemap'));
  });

  test('fileIdentity receives the open OS descriptor and leaves the native inode unchanged', ({ hostRoot }) => {
    const file = path.join(hostRoot, 'f');
    fs.writeFileSync(file, 'contents');
    const inode = fs.statSync(file, { bigint: true }).ino;
    const fileIdentity = vi.fn((osfd: number) => {
      expect(fs.fstatSync(osfd, { bigint: true }).ino).toBe(inode);
      return 37n;
    });
    using h = nodeHost({ root: hostRoot, fileIdentity });
    const fd = h.open(buf('/f'), O_RDONLY, 0);
    fs.renameSync(file, path.join(hostRoot, 'moved'));
    const stat = new Uint8Array(96).fill(0xaa);
    expect(h.fstat(fd, stat)).toBe(0);
    const view = new DataView(stat.buffer);
    expect(view.getBigUint64(0, true)).toBe(inode);
    expect(view.getBigUint64(64, true)).toBe(37n);
    expect(stat.subarray(72).every(b => b === 0xaa)).toBe(true);
    expect(fileIdentity).toHaveBeenCalledTimes(1);
  });

  test('an unknown identity is zero and reserved provider values are refused', ({ hostRoot }) => {
    fs.writeFileSync(path.join(hostRoot, 'f'), 'contents');
    for (const value of [undefined, 0n, -1n, 0xffff_ffff_ffff_ffffn, 1n << 64n]) {
      using h = nodeHost({ root: hostRoot, fileIdentity: () => value });
      const fd = h.open(buf('/f'), O_RDONLY, 0), stat = new Uint8Array(96).fill(0xaa);
      if (value === undefined) {
        expect(h.fstat(fd, stat)).toBe(0);
        expect(new DataView(stat.buffer).getBigUint64(64, true)).toBe(0n);
      } else {
        expect(() => h.fstat(fd, stat)).toThrow(/fileIdentity/);
      }
    }
  });

  test('a write at a position Node cannot take is refused, not made at the start of the file', ({ hostRoot }) => {
    fs.writeFileSync(path.join(hostRoot, 'f'), 'abcdef');
    using h = nodeHost({ root: hostRoot });
    const fd = h.open(buf('/f'), O_RDWR, 0o644);
    expect(fd).toBeGreaterThanOrEqual(0);
    expect(h.seek(fd, 1n << 60n, 0)).toBe(1n << 60n);
    expect(h.write(fd, buf('X'))).toBe(-EFBIG);
    expect(fs.readFileSync(path.join(hostRoot, 'f'), 'latin1')).toBe('abcdef');
  });

  // A file of the root that is no regular file or directory is not a file the guest can open: a FIFO would stop the one thread of the process until a writer
  // came, and a device node would be the device of this machine.
  describe('a FIFO or a socket of the root', () => {
    const test = base.extend('h', async ({ runChild, hostRoot, resources }) => {
      await runChild('mkfifo', [path.join(hostRoot, 'fifo')]);
      const server = net.createServer();
      await new Promise<void>((resolve, reject) => {
        server.once('error', reject);
        server.listen(path.join(hostRoot, 'sock'), resolve);
      });
      resources.defer(() => server.close());
      return resources.use(nodeHost({ root: hostRoot }));
    });

    test.for([O_RDONLY, O_WRONLY, O_RDWR])('is refused with ENXIO, not waited for a writer, when opened with flags %d (FIFO)', (flags, { h }) => {
      expect(h.open(buf('/fifo'), flags, 0)).toBe(-ENXIO);
    });
    test('a socket is refused with ENXIO', ({ h }) => { expect(h.open(buf('/sock'), O_RDONLY, 0)).toBe(-ENXIO); });
    test('a directory still opens', ({ h }) => { expect(h.open(buf('/'), O_DIRECTORY, 0)).toBeGreaterThanOrEqual(3); });
  });

  describe('an owners file that cannot be written', () => {
    const test = base.extend('owner', ({ tempDir, skip, resources }) => {
      skip(process.getuid?.() === 0, 'root writes into a directory of mode 0555');
      const root = path.join(tempDir, 'root');
      fs.mkdirSync(root);
      fs.writeFileSync(path.join(root, 'f'), 'f');
      fs.chmodSync(tempDir, 0o555);
      resources.defer(() => fs.chmodSync(tempDir, 0o755));
      const h = resources.use(nodeHost({ root }));
      const fd = h.open(buf('/f'), O_RDONLY, 0);
      return { h, fd, root, tempDir };
    });

    test('fchown ends the run by name, not as an errno of the guest', ({ owner: { h, fd } }) => { expect(() => h.fchown(fd, 1000, 1000)).toThrow(HostError);
      expect(() => h.fchown(fd, 1000, 1000)).toThrow(/owners file/);
    });
    test('chown ends the run by name', ({ owner: { h } }) => { expect(() => h.chown(buf('/f'), 0, 5, 7)).toThrow(HostError);
      expect(() => h.chown(buf('/f'), 0, 5, 7)).toThrow(/owners file/);
    });
    test('chmod ends the run by name, and changes nothing when its bookkeeping fails', ({ owner: { h, root } }) => {
      const before = fs.statSync(path.join(root, 'f')).mode & 0o7777;
      expect(() => h.chmod(buf('/f'), 0, 0o4755)).toThrow(HostError);
      expect(() => h.chmod(buf('/f'), 0, 0o4755)).toThrow(/owners file/);
      expect(fs.statSync(path.join(root, 'f')).mode & 0o7777).toBe(before);
    });
    test('no temporary file is left beside the root', ({ owner: { h, tempDir } }) => {
      expect(() => h.chown(buf('/f'), 0, 5, 7)).toThrow(HostError);
      expect(fs.readdirSync(tempDir)).toEqual(['root']);
    });
  });

  // The platform refuses a chmod to a set-user-id bit only on some file systems, which this machine may not have: the calls that refuse are replaced here.
  describe('a file system that refuses chmod', () => {
    const test = base.extend('h', ({ hostRoot, resources }) => {
      fs.writeFileSync(path.join(hostRoot, 'f'), 'x');
      resources.defer(() => vi.restoreAllMocks());
      return resources.use(nodeHost({ root: hostRoot }));
    });
    const refused = () => { throw Object.assign(new Error('refused'), { code: 'EPERM' }); };

    test('shows no special bit that it did not take', ({ h }) => {
      const before = modeOf(h, '/f');
      vi.spyOn(fs, 'chmodSync').mockImplementation(refused);
      expect(h.chmod(buf('/f'), 0, 0o4755)).toBe(-1);
      vi.restoreAllMocks();
      expect(modeOf(h, '/f')).toBe(before);
    });
    test('a create that fails leaves no file', ({ h, hostRoot }) => {
      vi.spyOn(fs, 'fchmodSync').mockImplementation(refused);
      expect(h.open(buf('/new'), O_WRONLY | O_CREAT, 0o644)).toBe(-1);
      vi.restoreAllMocks();
      expect(fs.existsSync(path.join(hostRoot, 'new'))).toBe(false);
    });
    test('a create that fails leaves no descriptor', ({ h, skip }) => {
      skip(!fs.existsSync('/dev/fd'), 'the system lists no descriptors');
      const before = descriptors();
      vi.spyOn(fs, 'fchmodSync').mockImplementation(refused);
      expect(h.open(buf('/new'), O_WRONLY | O_CREAT, 0o644)).toBe(-1);
      expect(descriptors()).toBe(before);
    });
  });

  // The layer's walk asks the host for each directory of a path in turn (stat of /a, then /a/a, ...): a host stat that walked again from the root would make one
  // lookup at depth d cost d*d/2 lstat calls, and a guest could make a lookup of WALK_MAX host calls hold the run for minutes. The count of the platform calls is
  // what shows it, so the calls are counted.
  test('it stats each directory of a deep path once while the layer walks it name by name', ({ hostRoot }) => {
    const depth = 100;
    fs.mkdirSync(path.join(hostRoot, ...Array(depth).fill('a')), { recursive: true });
    using h = nodeHost({ root: hostRoot });
    const out = new Uint8Array(128);
    const lstat = vi.spyOn(fs, 'lstatSync');
    try {
      for (let d = 1; d <= depth; d++) expect(h.stat(buf('/a'.repeat(d)), 0, out)).toBe(0);
      expect(lstat.mock.calls.length).toBeLessThanOrEqual(3 * depth);
    } finally {
      lstat.mockRestore();
    }
  });

  // What the host remembers of the directories it walked is forgotten by every other host call: a guest that turns one of them into a link reaches through
  // it only the root.
  test('a directory it walked and the guest then replaced by a link leads into the root, not out of it', ({ tempDir }) => {
    const root = path.join(tempDir, 'root'), outside = path.join(tempDir, 'outside');
    fs.mkdirSync(path.join(root, 'a', 'b'), { recursive: true });
    fs.mkdirSync(path.join(outside, 'b'), { recursive: true });
    fs.writeFileSync(path.join(outside, 'b', 'secret'), 'x');
    using h = nodeHost({ root });
    const out = new Uint8Array(128);
    expect(h.stat(buf('/a/b/secret'), 0, out)).toBe(-ENOENT);
    expect(h.rename(buf('/a'), buf('/moved'))).toBe(0);
    expect(h.symlink(buf(outside), buf('/a'))).toBe(0);
    expect(h.stat(buf('/a/b/secret'), 0, out)).toBe(-ENOENT);
  });
});
