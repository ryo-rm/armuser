// The devices of a host win over what the files hold under their names, on both hosts. A root with a /dev of its own, as one made by debootstrap has: the
// devices of the host win, a name that is no device is the files', and a link to either leads to the same answer. The conformance list cannot make such a
// root through the host table.
import fs from 'node:fs';
import path from 'node:path';
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { HOST_KINDS, type hostFactory } from '../../../tests/support/hosts.ts';

const ENOTDIR = 20, ENOENT = 2, S_IFMT = 0o170000, S_IFDIR = 0o040000, S_IFCHR = 0o020000;
const enc = (s: string) => new TextEncoder().encode(s);
const O_DIRECTORY = 0o40000;
// The names of every record readdir gives for the directory open as fd.
function listed(h: ReturnType<ReturnType<typeof hostFactory>>, fd: number): string[] {
  const out: string[] = [], b = new Uint8Array(64);
  for (let n = h.readdir(fd, b); n > 0; n = h.readdir(fd, b)) {
    for (let at = 0; at < n; at += 11 + b[at + 8]!) out.push(new TextDecoder().decode(b.subarray(at + 11, at + 11 + b[at + 8]!)));
  }
  return out;
}
const stat = (h: ReturnType<ReturnType<typeof hostFactory>>) => (p: string) => {
  const b = new Uint8Array(64), r = h.stat(enc(p), 0, b), v = new DataView(b.buffer);
  return r < 0 ? r : { size: Number(v.getBigUint64(8, true)), mode: v.getUint32(40, true), rdev: v.getBigUint64(56, true) };
};

describe.each(HOST_KINDS)('the %s host', (kind) => {
  describe('with a /dev of its own in the files', () => {
    const test = base.extend('answers', ({ hostRoot, hostsFor }) => {
      const at = (...names: string[]) => path.join(hostRoot, ...names);
      fs.mkdirSync(at('dev'));
      fs.writeFileSync(at('dev', 'null'), 'a file of the files');
      fs.writeFileSync(at('dev', 'console'), 'x');
      fs.symlinkSync('/dev/null', at('null'));
      fs.symlinkSync('/dev', at('d'));
      const h = hostsFor(kind, hostRoot)();
      return { h, stat: stat(h) };
    });

    test('/dev/null is the device of the host', ({ answers }) => { expect(answers.stat('/dev/null')).toMatchObject({ rdev: 0x103n }); });
    test('a link to /dev/null is the device', ({ answers }) => { expect(answers.stat('/null')).toMatchObject({ rdev: 0x103n, size: 0 }); });
    test('a device through a link to /dev is the device of the host', ({ answers }) => {
      const st = answers.stat('/d/null') as { mode: number; rdev: bigint };
      expect(st.mode & S_IFMT).toBe(S_IFCHR);
      expect(st.rdev).toBe(0x103n);
    });
    test('a name that is no device is the files\'', ({ answers }) => { expect(answers.stat('/d/console')).toMatchObject({ size: 1 }); });
    test('a listing of /dev names every device once, among the files', ({ answers }) => {
      const { h } = answers, fd = h.open(enc('/dev'), O_DIRECTORY, 0);
      expect(listed(h, fd).sort()).toEqual(['console', 'full', 'null', 'random', 'tty', 'urandom', 'zero']);
    });
    test('a listing of /dev says that a device is one where the files hold a file of its name', ({ answers }) => {
      const { h } = answers, fd = h.open(enc('/dev'), O_DIRECTORY, 0), b = new Uint8Array(512), n = h.readdir(fd, b);
      expect(new TextDecoder().decode(b.subarray(0, n))).toContain('\x02null');
    });
    test('the device opened through a link takes writes and reads nothing', ({ answers }) => {
      const { h } = answers;
      const fd = h.open(enc('/d/null'), 2, 0);
      expect(fd).toBeGreaterThanOrEqual(3);
      expect(h.write(fd, new Uint8Array(3))).toBe(3);
      expect(h.read(fd, new Uint8Array(5))).toBe(0);
      expect(h.close(fd)).toBe(0);
    });
  });

  // A /dev that is a link, to a directory or to nothing, holds the devices as a mount there would.
  describe.each(['realdev', 'dangling'])('with /dev a link to %s', (target) => {
    const test = base.extend('answers', ({ hostRoot, hostsFor }) => {
      const at = (...names: string[]) => path.join(hostRoot, ...names);
      if (target === 'realdev') { fs.mkdirSync(at('realdev')); fs.writeFileSync(at('realdev', 'null'), 'a file'); }
      fs.symlinkSync(target, at('dev'));
      const h = hostsFor(kind, hostRoot)();
      return stat(h);
    });

    test('/dev/null is the device', ({ answers }) => { expect(answers('/dev/null')).toMatchObject({ rdev: 0x103n }); });
    test('/dev itself is a directory', ({ answers }) => { expect((answers('/dev') as { mode: number }).mode & S_IFMT).toBe(S_IFDIR); });
  });

  // With no files at all, a path below a device or a missing name under /dev that ends in ".." names nothing.
  describe('with no files', () => {
    const test = base.extend('answers', ({ hostsFor }) => stat(hostsFor(kind)()));

    test('/dev/null is the device', ({ answers }) => { expect(answers('/dev/null')).toMatchObject({ rdev: 0x103n }); });
    test('a path below a device is ENOTDIR', ({ answers }) => { expect(answers('/dev/null/..')).toBe(-ENOTDIR); });
    test('a missing name under /dev that ends in ".." is ENOENT', ({ answers }) => { expect(answers('/dev/foo/..')).toBe(-ENOENT); });
  });
});
