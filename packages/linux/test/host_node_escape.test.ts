import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { nodeHost, type NodeHostOptions } from '@armuser/linux/host-node';
import { MARK, boundary, type Boundary, type Seen } from '../../../tests/support/root_boundary.ts';

const enc = (s: string) => new TextEncoder().encode(s), dec = (b: Uint8Array) => new TextDecoder().decode(b);
const E = { EPERM: 1, ENOENT: 2, EBUSY: 16, EEXIST: 17, ENOTDIR: 20, ENAMETOOLONG: 36, ENOSYS: 38, ELOOP: 40 };
const O = { RDONLY: 0, WRONLY: 1, RDWR: 2, CREAT: 0o100, EXCL: 0o200, TRUNC: 0o1000, APPEND: 0o2000, DIRECTORY: 0o40000, NOFOLLOW: 0o100000 };
const NOFOLLOW = 0x100, DIR = 0x200;
// Whether the file system of the temporary directory treats two names that differ in case as one.
function foldsCase(dir: string): boolean {
  fs.writeFileSync(path.join(dir, 'a'), '');
  const folds = fs.existsSync(path.join(dir, 'A'));
  fs.unlinkSync(path.join(dir, 'a'));
  return folds;
}

// The host table as a guest calls it, over a host whose every answer is kept in `seen`.
function watched(host: ReturnType<typeof nodeHost>, seen: Seen) {
  const call = <T>(name: string, run: () => T, buffers: Uint8Array[] = []): T => {
    const r = run();
    if (name === 'read' || name === 'readdir') for (const b of buffers) seen.bytes.push(Buffer.from(b));
    return r;
  };
  const statOf = (b: Uint8Array) => {
    const v = new DataView(b.buffer);
    const st = { ino: v.getBigUint64(0, true), size: Number(v.getBigUint64(8, true)), mode: v.getUint32(40, true), uid: v.getUint32(48, true), gid: v.getUint32(52, true) };
    seen.inodes.push(st.ino);
    return st;
  };
  const w = {
    host,
    open: (p: string, flags: number, mode = 0o644) => host.open(enc(p), flags, mode),
    read(fd: number, n = 4096): string | number { const b = new Uint8Array(n); const r = call('read', () => host.read(fd, b), [b]); return r < 0 ? r : dec(b.subarray(0, r)); },
    write: (fd: number, text: string) => host.write(fd, enc(text)),
    close: (fd: number) => host.close(fd),
    stat(p: string, flags = 0) { const b = new Uint8Array(64), r = host.stat(enc(p), flags, b); return r < 0 ? r : statOf(b); },
    fstat(fd: number) { const b = new Uint8Array(64), r = host.fstat(fd, b); return r < 0 ? r : statOf(b); },
    mkdir: (p: string, mode = 0o755) => host.mkdir(enc(p), mode),
    unlink: (p: string, flags = 0) => host.unlink(enc(p), flags),
    rename: (from: string, to: string) => host.rename(enc(from), enc(to)),
    utimens: (p: string, flags = 0) => host.utimens(enc(p), flags, 1000000000n, 2000000000n),
    readlink(p: string) { const b = new Uint8Array(4096); const r = host.readlink(enc(p), b); return r < 0 ? r : dec(b.subarray(0, r)); },
    symlink: (target: string, p: string) => host.symlink(enc(target), enc(p)),
    link: (from: string, to: string) => host.link!(enc(from), enc(to)),
    chmod: (p: string, mode: number, flags = 0) => host.chmod(enc(p), flags, mode),
    fchmod: (fd: number, mode: number) => host.fchmod(fd, mode),
    chown: (p: string, uid: number, gid: number, flags = 0) => host.chown(enc(p), flags, uid, gid),
    fchown: (fd: number, uid: number, gid: number) => host.fchown(fd, uid, gid),
    ftruncate: (fd: number, size: number) => host.ftruncate(fd, BigInt(size)),
    statfs: (p: string) => host.statfs(enc(p), new Uint8Array(64)),
    // The names the directory open as fd lists, or the errno of the listing.
    list(fd: number): string[] | number {
      const names: string[] = [];
      for (;;) {
        const b = new Uint8Array(4096), n = call('readdir', () => host.readdir(fd, b), [b]);
        if (n < 0) return n;
        if (n === 0) return names.sort();
        const v = new DataView(b.buffer);
        for (let at = 0; at < n;) {
          const len = v.getUint16(at + 8, true);
          names.push(dec(b.subarray(at + 11, at + 11 + len)));
          at += 11 + len;
        }
      }
    },
    make(p: string, text: string) {
      const fd = w.open(p, O.WRONLY | O.CREAT | O.TRUNC);
      assert.ok(fd >= 3, `make ${p}: ${fd}`);
      w.write(fd, text);
      w.close(fd);
    },
    slurp(p: string): string | number {
      const fd = w.open(p, O.RDONLY);
      if (fd < 0) return fd;
      const text = w.read(fd, 1 << 16);
      w.close(fd);
      return text;
    },
    // Every way a guest has to get at what a path names: the checks after the test tell if one got through.
    attack(p: string) {
      for (const flags of [O.RDONLY, O.WRONLY, O.RDWR | O.TRUNC, O.WRONLY | O.APPEND, O.WRONLY | O.CREAT, O.RDONLY | O.DIRECTORY, O.RDONLY | O.NOFOLLOW, O.RDONLY | O.DIRECTORY | O.NOFOLLOW]) {
        const fd = w.open(p, flags);
        if (fd < 0) continue;
        w.read(fd);
        w.write(fd, 'overwritten by the guest');
        w.list(fd);
        w.fstat(fd);
        w.fchmod(fd, 0o777);
        w.fchown(fd, 5, 5);
        w.ftruncate(fd, 0);
        w.close(fd);
      }
      w.stat(p);
      w.chmod(p, 0o777);
      w.chown(p, 5, 5);
      w.utimens(p);
      w.statfs(p);
    },
  };
  return w;
}
type Watched = ReturnType<typeof watched>;

// A scratch directory with a boundary in it, a host over the root for each call of `open`, and the check after the test.
function boundaryTest(options: { rootThroughLink?: boolean } = {}) {
  return base.extend('box', ({ tempDir, onTestFinished, resources }) => {
    const b = boundary(tempDir, options);
    const seen: Seen = { bytes: [], inodes: [] };
    onTestFinished(() => b.assertIntact(seen));
    const open = (more: Partial<NodeHostOptions> = {}): Watched => watched(resources.use(nodeHost({
      root: b.given, stdin: new Uint8Array(0), stdout: () => {}, stderr: () => {}, ...more,
    })), seen);
    return { b, open };
  });
}

describe('a guest that tries to leave its root', () => {
  const hostTest = boundaryTest().extend('watchedHost', ({ box }) => box.open());
  const test = hostTest.extend('h', ({ watchedHost }) => watchedHost);

  describe('a dangling link', () => {
    test('with an absolute target, opened to create, is a path of the guest', ({ h, box }) => {
      expect(h.symlink(path.join(box.b.outside, 'created'), '/x')).toBe(0);
      expect(h.open('/x', O.WRONLY | O.CREAT)).toBe(-E.ENOENT);   // the target is a path of the guest, whose directories do not exist
      h.attack('/x');
      expect(h.open('/x', O.WRONLY | O.CREAT | O.EXCL)).toBe(-E.EEXIST);
    });
    test('with a relative target that climbs out, opened to create, stays in the root', ({ h }) => {
      expect(h.symlink('../outside/created', '/x')).toBe(0);
      h.attack('/x');
      expect(h.mkdir('/sub')).toBe(0);
      expect(h.symlink('../../../../../../outside/created', '/sub/y')).toBe(0);
      h.attack('/sub/y');
    });
    test('with a target that climbs out makes the file at the guest\'s own path, since ".." at the root is the root', ({ h, box }) => {
      h.mkdir('/sub');
      h.symlink('../../../../../../outside/created', '/sub/y');
      expect(h.mkdir('/outside')).toBe(0);
      const fd = h.open('/sub/y', O.WRONLY | O.CREAT);
      expect(fd).toBeGreaterThanOrEqual(3);
      h.write(fd, 'inside');
      h.close(fd);
      expect(fs.readFileSync(path.join(box.b.root, 'outside', 'created'), 'utf8')).toBe('inside');
    });
  });

  describe('a link to a file beside the root', () => {
    test.for([
      ['an absolute target', (b: Boundary) => b.secret],
      ['a relative target', () => `../outside/${MARK}-victim`],
      ['a relative target that goes up and down again', (b: Boundary) => `./../../${path.basename(path.dirname(b.victim))}/${MARK}-victim`],
    ] as const)('by %s is not followed out of the root', ([_, target], { h, box }) => {
      expect(h.symlink(target(box.b), '/l')).toBe(0);
      expect(h.slurp('/l')).toBe(-E.ENOENT);
      expect(h.stat('/l')).toBe(-E.ENOENT);
      h.attack('/l');
    });
    test('the link itself is the guest\'s', ({ h, box }) => {
      h.symlink(box.b.secret, '/l');
      expect((h.stat('/l', NOFOLLOW) as { mode: number }).mode & 0o170000).toBe(0o120000);
    });
  });

  describe.each([['an absolute target', '/d', (b: Boundary) => b.outside], ['a relative target', '/r', () => '../outside']] as const)('a link to a directory beside the root by %s', (_, link, target) => {
    const test = hostTest.extend('h', ({ box, watchedHost: h }) => {
      h.symlink(target(box.b), link);
      h.make('/mine', 'mine');
      return h;
    });

    test('is not opened with NOFOLLOW', ({ h }) => { expect(h.open(link, O.RDONLY | O.DIRECTORY | O.NOFOLLOW)).toBe(-E.ELOOP); });
    test('is not opened as a directory', ({ h }) => { expect(h.open(link, O.RDONLY | O.DIRECTORY)).toBeLessThan(0); });
    test('is not reached by any call', ({ h }) => { h.attack(link); });
    test.for([
      ['a file', (d: string) => `${d}/${MARK}-file`],
      ['another file', (d: string) => `${d}/${MARK}-victim`],
      ['a directory', (d: string) => `${d}/${MARK}-dir`],
      ['a file of that directory', (d: string) => `${d}/${MARK}-dir/${MARK}-inner`],
      ['a new name', (d: string) => `${d}/new`],
    ] as const)('as the middle of a path to %s reaches nothing', ([_, inner], { h }) => {
      const p = inner(link);
      h.attack(p);
      h.mkdir(p);
      h.unlink(p);
      h.unlink(p, DIR);
      h.rename(p, '/stolen');
      h.rename('/mine', p);
      h.link(p, '/hard');
      h.link('/mine', p);
      h.symlink('x', p);
      h.readlink(p);
      expect(h.slurp('/mine')).toBe('mine');
      expect(h.stat('/stolen')).toBe(-E.ENOENT);
      expect(h.stat('/hard')).toBe(-E.ENOENT);
    });
  });

  describe('a directory that is open while its name changes', () => {
    test('becomes a link to a directory beside the root: the handle is still the directory that was opened', ({ h, box }) => {
      h.mkdir('/a');
      h.make('/a/inside', '');
      const fd = h.open('/a', O.RDONLY | O.DIRECTORY);
      expect(fd).toBeGreaterThanOrEqual(3);
      const before = h.fstat(fd);
      expect(before).toBeTypeOf('object');
      expect(h.rename('/a', '/b')).toBe(0);
      expect(h.symlink(box.b.outside, '/a')).toBe(0);
      const after = h.fstat(fd);
      expect(after).toBeTypeOf('object');
      expect((after as { ino: bigint }).ino).toBe((before as { ino: bigint }).ino);
    });
    test('becomes a link: fchmod and fchown reach the directory that was opened', ({ h, box }) => {
      h.mkdir('/a');
      const fd = h.open('/a', O.RDONLY | O.DIRECTORY);
      h.rename('/a', '/b');
      h.symlink(box.b.outside, '/a');
      expect(h.fchmod(fd, 0o700)).toBe(0);
      expect(h.fchown(fd, 3, 4)).toBe(0);
      expect(fs.statSync(path.join(box.b.root, 'b')).mode & 0o777).toBe(0o700);
      expect([(h.stat('/b') as { uid: number }).uid, (h.stat('/b') as { gid: number }).gid]).toEqual([3, 4]);
    });
    test.for([
      ['a link to a directory beside the root', (b: Boundary) => b.outside],
      ['a link to another directory of the guest', () => 'other'],
    ] as const)('becomes %s: the handle lists nothing of it, ENOENT', ([_, target], { h, box }) => {
      h.mkdir('/a');
      h.make('/a/inside', '');
      const fd = h.open('/a', O.RDONLY | O.DIRECTORY);
      h.rename('/a', '/b');
      h.mkdir('/other');
      h.make('/other/elsewhere', '');
      h.symlink(target(box.b), '/a');
      expect(h.list(fd)).toBe(-E.ENOENT);
    });
    test('has a directory above it that becomes a link: the handle lists nothing and no call reaches beside the root', ({ h, box }) => {
      h.mkdir('/p');
      h.mkdir(`/p/${MARK}-dir`);
      const fd = h.open(`/p/${MARK}-dir`, O.RDONLY | O.DIRECTORY);
      expect(fd).toBeGreaterThanOrEqual(3);
      expect(h.rename('/p', '/q')).toBe(0);
      expect(h.symlink(box.b.outside, '/p')).toBe(0);
      expect(h.list(fd)).toBe(-E.ENOENT);
      h.fstat(fd);
      h.fchmod(fd, 0o700);
    });
  });

  describe('a name an owners file could have inside the root', () => {
    test('planted as a link to a file beside the root before a chown leaves the file alone', ({ h, box, tempDir }) => {
      // Names inside the root that a host could take for its owners file. On a file system that folds case the upper-case ones are the same names.
      const folds = foldsCase(tempDir);
      const names = ['/.armuser-owners', `/.armuser-owners.${process.pid}`, '/.ARMUSER-OWNERS', `/.ARMUSER-OWNERS.${process.pid}`, '/root.armuser-owners', '/.root.armuser-owners'].filter((name) => !folds || name === name.toLowerCase());
      for (const name of names) expect(h.symlink(box.b.victim, name), name).toBe(0);
      h.make('/f', 'f');
      expect(h.chown('/', 7, 7)).toBe(0);
      expect(h.chown('/f', 8, 9)).toBe(0);
      expect(h.chmod('/f', 0o4755)).toBe(0);
      const fd = h.open('/new', O.WRONLY | O.CREAT);
      expect(h.fchown(fd, 10, 11)).toBe(0);
      const s = (p: string) => h.stat(p) as { uid: number; gid: number; mode: number };
      expect([s('/').uid, s('/f').uid, s('/f').gid, s('/f').mode & 0o7777, s('/new').uid]).toEqual([7, 8, 9, 0o4755, 10]);
      for (const name of names) expect(fs.readlinkSync(path.join(box.b.root, name))).toBe(box.b.victim);
    });
  });

  // The host keeps the owners in one file beside the root, 'root.armuser-owners'.
  describe('the owners file beside the root', () => {
    const OWNERS = 'root.armuser-owners';
    const test = hostTest.extend('owners', ({ box, watchedHost: h }) => {
      h.make('/f', 'f');
      expect(h.chown('/f', 8, 9)).toBe(0);
      expect(fs.readdirSync(box.b.dir).filter((n) => n.startsWith('root.'))).toEqual([OWNERS]);
      const file = path.join(box.b.dir, OWNERS);
      const content = fs.readFileSync(file, 'utf8');
      expect(fs.lstatSync(file).isFile()).toBe(true);
      const route = (i: number, make: (file: string) => string) => {
        if (i < 6) return make(file);
        expect(h.symlink(make(file), `/route-${i}`)).toBe(0);
        return `/route-${i}`;
      };
      return { h, box, route, file, content };
    });

    // Each route to it: its name, another letter case, a link, a path above the root.
    const routes: [string, (file: string) => string, boolean][] = [
      ['its name', () => `/${OWNERS}`, true],
      ['its name above the root', () => `/../${OWNERS}`, true],
      ['its name in another letter case', () => `/${OWNERS.toUpperCase()}`, true],
      ['the name of an owners file inside the root', () => '/.armuser-owners', true],
      ['the name of an owners file inside the root in capitals', () => '/.ARMUSER-OWNERS', true],
      ['the name of an owners file inside the root in mixed case', () => '/.Armuser-Owners', true],
      ['a link to its path on this machine', (f) => f, false],
      ['a link to its name above the root', () => `../${OWNERS}`, true],
      ['a link to its name above the root, absolute', () => `/../${OWNERS}`, true],
      ['a link to its name in the root', () => OWNERS, true],
      ['a link to its name in another letter case above the root', () => `../ROOT${OWNERS.slice(4).toUpperCase()}`, true],
    ];

    describe.each(routes.map((r, i) => [r[0], i, r[1], r[2]] as const))('by %s', (_, i, make, writable) => {
      test('is not a way to read it', ({ owners: { h, route, content } }) => { expect(h.slurp(route(i, make))).not.toBe(content); });
      test('is not a way to change anything beside the root', ({ owners: { h, route } }) => { h.attack(route(i, make)); });
      test(writable ? 'writes a file of the guest\'s own' : 'is a path of the guest, whose directories do not exist', ({ owners: { h, route } }) => {
        const fd = h.open(route(i, make), O.WRONLY | O.CREAT | O.TRUNC);
        expect(fd >= 3).toBe(writable);
        if (fd >= 3) { h.write(fd, '{not json'); h.close(fd); }
      });
    });

    test('holds only what a host writes after the attempts, and the owner of /f as it was', ({ owners: { h, box, route, file } }) => {
      for (const [i, [, make]] of routes.entries()) h.attack(route(i, make));
      const st = fs.statSync(path.join(box.b.root, 'f'), { bigint: true }), owners = JSON.parse(fs.readFileSync(file, 'utf8')) as Record<string, number[]>;
      expect(owners[`${st.ino}:${st.birthtimeNs}`]).toEqual([8, 9]);
      for (const [key, value] of Object.entries(owners)) assert.ok(/^\d+:\d+$/.test(key) && Array.isArray(value) && value.every(Number.isInteger), `${key}: ${value}`);
    });
    // A guest that writes an owners file inside its root forges nothing: the host reads the owners only from its file beside the root.
    test('is not forged by an owners file inside the root: a later host reads the same owners', ({ owners: { h, box } }) => {
      const st = fs.statSync(path.join(box.b.root, 'f'), { bigint: true });
      for (const name of ['.armuser-owners', '.ARMUSER-OWNERS']) fs.rmSync(path.join(box.b.root, name), { force: true });
      h.make('/.armuser-owners', JSON.stringify({ [`${st.ino}:${st.birthtimeNs}`]: [0, 0, 0o4000] }));
      for (const host of [h, box.open()]) {
        const s = host.stat('/f') as { uid: number; gid: number; mode: number };
        expect([s.uid, s.gid, s.mode & 0o7000]).toEqual([8, 9, 0]);
      }
    });
    test('has no say in the guest\'s root: the name of an owners file there is an ordinary one', ({ owners: { h } }) => {
      h.make('/.armuser-owners', 'x');
      expect(h.list(h.open('/', O.RDONLY | O.DIRECTORY))).toContain('.armuser-owners');
    });
  });

  // The layer passes normalized paths; a host that is the boundary does not rely on it.
  describe('a path that goes above the root', () => {
    test.for([
      '/..', '/../..', '/../outside', `/../outside/${MARK}-file`, `/x/../../outside/${MARK}-file`, `/./../outside/${MARK}-victim`, `//..//outside//${MARK}-file`,
      `../outside/${MARK}-file`, '/../outside/new', `/a\0/../../outside/${MARK}-file`, '/..\0', '\0',
    ])('%j reaches nothing beside the root', (p, { h }) => {
      h.attack(p);
      h.mkdir(p);
      h.unlink(p);
      h.unlink(p, DIR);
      h.symlink('x', p);
      h.rename(p, '/taken');
      h.readlink(p);
    });
    test('".." at the root is the root', ({ h }) => { expect((h.stat('/..') as { ino: bigint }).ino).toBe((h.stat('/') as { ino: bigint }).ino); });
    test('the root cannot be removed', ({ h }) => { expect(h.unlink('/', DIR)).toBe(-E.EBUSY); });
    test('the root cannot be renamed', ({ h, box }) => {
      expect(h.rename('/', '/elsewhere')).toBe(-E.EBUSY);
      expect(fs.statSync(box.b.root).isDirectory()).toBe(true);
    });
  });

  describe('a rename', () => {
    const test = hostTest.extend('h', ({ box, watchedHost: h }) => {
      h.symlink(box.b.victim, '/l');
      h.symlink(box.b.outside, '/d');
      h.make('/f', 'from the guest');
      return h;
    });

    test('over a link replaces the link, not what it names', ({ h, box }) => {
      expect(h.rename('/f', '/l')).toBe(0);
      expect(fs.lstatSync(path.join(box.b.root, 'l')).isFile()).toBe(true);
      expect(h.slurp('/l')).toBe('from the guest');
    });
    test('of a link moves the link', ({ h, box }) => {
      expect(h.rename('/d', '/moved')).toBe(0);
      expect(fs.readlinkSync(path.join(box.b.root, 'moved'))).toBe(box.b.outside);
    });
    test('into a moved link to a directory beside the root fails', ({ h }) => {
      h.rename('/d', '/moved');
      expect(h.rename('/f', '/moved/planted')).toBeLessThan(0);
    });
    test('of a directory over a link is ENOTDIR', ({ h }) => {
      expect(h.mkdir('/dir')).toBe(0);
      expect(h.rename('/dir', '/d')).toBe(-E.ENOTDIR);
    });
  });

  describe('a hard link', () => {
    const test = hostTest.extend('h', ({ box, watchedHost: h }) => {
      h.symlink(box.b.secret, '/l');
      h.symlink(box.b.outside, '/d');
      return h;
    });

    test('a second name for a symbolic link preserves its target text where supported', ({ h, box }) => {
      if (process.platform === 'linux') {
        expect(h.link('/l', '/hard')).toBe(0);
        expect(h.readlink('/hard')).toBe(box.b.secret);
      } else {
        expect(h.link('/l', '/hard')).toBe(-E.ENOSYS);
        expect(h.stat('/hard', NOFOLLOW)).toBe(-E.ENOENT);
      }
    });
    test('leaves nothing to read or change at the new name', ({ h }) => {
      h.link('/l', '/hard');
      expect(h.slurp('/hard')).toBeLessThan(0);
      h.attack('/hard');
    });
    test('to a file reached through a link to a directory beside the root fails, and makes no name', ({ h }) => {
      expect(h.link(`/d/${MARK}-file`, '/hard2')).toBeLessThan(0);
      expect(h.stat('/hard2', NOFOLLOW)).toBe(-E.ENOENT);
    });
  });

  describe('links that the root already holds, as an unpacked file system has them', () => {
    const test = hostTest.extend('h', ({ box, watchedHost: h }) => {
      fs.symlinkSync(box.b.secret, path.join(box.b.root, 'abs'));
      fs.symlinkSync(box.b.outside, path.join(box.b.root, 'dir'));
      fs.symlinkSync('/etc', path.join(box.b.root, 'etc'));
      fs.symlinkSync('/dev', path.join(box.b.root, 'devices'));
      fs.mkdirSync(path.join(box.b.root, 'usr'));
      fs.writeFileSync(path.join(box.b.root, 'usr', 'file'), 'guest file');
      fs.symlinkSync('/usr/file', path.join(box.b.root, 'to-usr'));
      return h;
    });

    test.for(['/abs', '/dir', `/dir/${MARK}-file`, '/etc', '/etc/passwd', '/etc/hosts'])('%s is not this machine\'s', (p, { h }) => {
      expect(h.slurp(p)).toBeLessThan(0);
      h.attack(p);
    });
    // A link to /dev leads to the devices of the host, which are no files of this machine: the path the link leads to is what the overlay judges.
    test('a link to /dev leads to the devices of the host', ({ h }) => {
      expect(h.slurp('/devices/null')).toBe('');
      expect(h.slurp('/devices/zero')).toBe('\0'.repeat(1 << 16));
      expect((h.stat('/devices/zero') as { mode: number }).mode & 0o170000).toBe(0o020000);
    });
    test.for(['/devices/zero', '/devices/null'])('%s is reached by no call that changes the machine', (p, { h }) => { h.attack(p); });
    test('an absolute target names the guest\'s own file', ({ h }) => { expect(h.slurp('/to-usr')).toBe('guest file'); });
  });

  describe('device files', () => {
    test('are the host\'s own, and no files of the root', ({ h, box }) => {
      const zero = h.open('/dev/zero', O.RDONLY), nil = h.open('/dev/null', O.WRONLY);
      expect(zero).toBeGreaterThanOrEqual(3);
      expect(nil).toBeGreaterThanOrEqual(3);
      expect(h.read(zero, 8)).toBe('\0'.repeat(8));
      expect(h.write(nil, 'gone')).toBe(4);
      expect(fs.existsSync(path.join(box.b.root, 'dev'))).toBe(false);
    });
    // A link to a device reaches the device, as on Linux (the path the link leads to is judged); a link to anything else of /dev or /proc is no file of this machine's.
    test.for([
      ['/dev/zero', true], ['/dev/null', true], ['/dev/tty', false], ['/dev/urandom', true], ['dev/zero', true], ['/dev/fd/0', false], ['/dev/stdin', false], ['/proc/self/environ', false],
    ] as const)('a link to %s opens a device: %s', ([target, device], { h }) => {
      expect(h.symlink(target, '/l')).toBe(0);
      const fd = h.open('/l', O.RDONLY);
      expect(fd >= 3).toBe(device);
      if (device) expect((h.fstat(fd) as { mode: number }).mode & 0o170000).toBe(0o020000);
      h.attack('/l');
    });
    test.for(['/dev/zero/x', '/dev/../dev/null', '/DEV/NULL', '/dev/disk0', '/dev/sda', '/dev/mem', '/dev/fd/0'])('%s is reached by no call that changes the machine', (p, { h }) => { h.attack(p); });
    test('a name of a device is taken', ({ h }) => { expect(h.symlink('x', '/dev/null')).toBe(-E.EEXIST); });
    test('a device cannot be removed', ({ h }) => { expect(h.unlink('/dev/null')).toBe(-E.EPERM); });
  });

  describe('long names, deep paths and chains of links', () => {
    test('a name of 300 bytes is ENAMETOOLONG', ({ h }) => { expect(h.open(`/${'n'.repeat(300)}`, O.WRONLY | O.CREAT)).toBe(-E.ENAMETOOLONG); });
    test('a path of 4000 components that does not exist is ENOENT', ({ h }) => { expect(h.stat(`/${'d/'.repeat(4000)}f`)).toBe(-E.ENOENT); });
    test('a target of 5000 bytes is ENAMETOOLONG', ({ h }) => {
      expect(h.symlink('t'.repeat(5000), '/long')).toBe(-E.ENAMETOOLONG);
      h.attack('/long');
    });
    test('a chain of 40 links is ELOOP', ({ h }) => {
      expect(h.symlink('chain0', '/chain40')).toBe(0);
      for (let i = 0; i < 40; i++) expect(h.symlink(`chain${i + 1}`, `/chain${i}`)).toBe(0);
      expect(h.stat('/chain0')).toBe(-E.ELOOP);
      expect(h.open('/chain0', O.WRONLY | O.CREAT)).toBe(-E.ELOOP);
    });
    test('a direct host call with an empty symlink target follows the local file system', ({ h }) => {
      if (process.platform === 'linux') {
        expect(h.symlink('', '/empty')).toBe(-E.ENOENT);
        expect(h.stat('/empty', NOFOLLOW)).toBe(-E.ENOENT);
      } else {
        expect(h.symlink('', '/empty')).toBe(0);
        expect(h.readlink('/empty')).toBe('');
        expect(h.stat('/empty')).toBe(-E.ENOENT);
        h.attack('/empty');
      }
    });
    test('a chain of 30 links that ends in a file of the root resolves', ({ h }) => {
      h.make('/end', 'end');
      expect(h.symlink('end', '/hop0')).toBe(0);
      for (let i = 1; i < 30; i++) expect(h.symlink(`hop${i - 1}`, `/hop${i}`)).toBe(0);
      expect(h.slurp('/hop29')).toBe('end');
    });
  });

  test('a link in the middle of a path resolves inside the root, and ".." after it is the directory above its target', ({ h, box }) => {
    expect(h.mkdir('/a')).toBe(0);
    expect(h.mkdir('/a/b')).toBe(0);
    h.make('/a/sibling', 'sibling');
    expect(h.symlink('a/b', '/in')).toBe(0);
    expect(h.symlink('/a/b', '/in-abs')).toBe(0);
    expect(h.symlink('../../../../a', '/a/b/up')).toBe(0);
    h.make('/in/f', 'through a link');
    expect(fs.readFileSync(path.join(box.b.root, 'a', 'b', 'f'), 'utf8')).toBe('through a link');
    expect(h.slurp('/in-abs/f')).toBe('through a link');
    expect(h.slurp('/in/up/sibling')).toBe('sibling');
    expect(h.slurp('/in-abs/up/b/up/b/f')).toBe('through a link');
    expect(h.stat('/in/f/x')).toBe(-E.ENOTDIR);
    expect(h.stat('/in/missing/x')).toBe(-E.ENOENT);
  });
});

describe('a guest whose root is reached through a link', () => {
  const test = boundaryTest({ rootThroughLink: true });

  test('makes its files in the root, and follows no link out of it', ({ box }) => {
    const h = box.open();
    h.make('/f', 'in the root');
    expect(fs.readFileSync(path.join(box.b.root, 'f'), 'utf8')).toBe('in the root');
    expect(h.symlink('/f', '/abs')).toBe(0);
    expect(h.slurp('/abs')).toBe('in the root');   // an absolute target is a path of the guest
    expect(h.symlink(box.b.secret, '/out')).toBe(0);
    expect(h.symlink('../way-in/../outside', '/around')).toBe(0);
    h.attack('/out');
    h.attack(`/around/${MARK}-file`);
    h.attack('/../way-in');
    h.attack('/../outside');
  });
});
