// The devices of a host win over what the files hold under their names, on both hosts. A root with a /dev of its own, as one made by debootstrap has: the
// devices of the host win, a name that is no device is the files', and a link to either leads to the same answer. The conformance list cannot make such a
// root through the host table.
import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, test } from 'vitest';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { useScratch } from './scratch.ts';

const ENOTDIR = 20, ENOENT = 2, S_IFMT = 0o170000, S_IFDIR = 0o040000, S_IFCHR = 0o020000;
const enc = (s: string) => new TextEncoder().encode(s);
const stat = (h: ReturnType<ReturnType<typeof hostFactory>>) => (p: string) => {
  const b = new Uint8Array(64), r = h.stat(enc(p), 0, b), v = new DataView(b.buffer);
  return r < 0 ? r : { size: Number(v.getBigUint64(8, true)), mode: v.getUint32(40, true), rdev: v.getBigUint64(56, true) };
};

describe.each(HOST_KINDS)('the %s host', (kind) => {
  const scratch = useScratch('armuser-overlay-');
  const at = (...names: string[]) => path.join(scratch.dir, ...names);
  const made: ReturnType<ReturnType<typeof hostFactory>>[] = [];
  afterEach(() => { for (const h of made.splice(0)) (h as { dispose?: () => void }).dispose?.(); });

  describe('with a /dev of its own in the files', () => {
    const answers = () => {
      fs.mkdirSync(at('dev'));
      fs.writeFileSync(at('dev', 'null'), 'a file of the files');
      fs.writeFileSync(at('dev', 'console'), 'x');
      fs.symlinkSync('/dev/null', at('null'));
      fs.symlinkSync('/dev', at('d'));
      const h = hostFactory(kind, scratch.dir)();
      made.push(h);
      return { h, stat: stat(h) };
    };

    test('/dev/null is the device of the host', () => { expect(answers().stat('/dev/null')).toMatchObject({ rdev: 0x103n }); });
    test('a link to /dev/null is the device', () => { expect(answers().stat('/null')).toMatchObject({ rdev: 0x103n, size: 0 }); });
    test('a device through a link to /dev is the device of the host', () => {
      const st = answers().stat('/d/null') as { mode: number; rdev: bigint };
      expect(st.mode & S_IFMT).toBe(S_IFCHR);
      expect(st.rdev).toBe(0x103n);
    });
    test('a name that is no device is the files\'', () => { expect(answers().stat('/d/console')).toMatchObject({ size: 1 }); });
    test('the device opened through a link takes writes and reads nothing', () => {
      const { h } = answers();
      const fd = h.open(enc('/d/null'), 2, 0);
      expect(fd).toBeGreaterThanOrEqual(3);
      expect(h.write(fd, new Uint8Array(3))).toBe(3);
      expect(h.read(fd, new Uint8Array(5))).toBe(0);
      expect(h.close(fd)).toBe(0);
    });
  });

  // A /dev that is a link, to a directory or to nothing, holds the devices as a mount there would.
  describe.each(['realdev', 'dangling'])('with /dev a link to %s', (target) => {
    const answers = () => {
      if (target === 'realdev') { fs.mkdirSync(at('realdev')); fs.writeFileSync(at('realdev', 'null'), 'a file'); }
      fs.symlinkSync(target, at('dev'));
      const h = hostFactory(kind, scratch.dir)();
      made.push(h);
      return stat(h);
    };

    test('/dev/null is the device', () => { expect(answers()('/dev/null')).toMatchObject({ rdev: 0x103n }); });
    test('/dev itself is a directory', () => { expect((answers()('/dev') as { mode: number }).mode & S_IFMT).toBe(S_IFDIR); });
  });

  // With no files at all, a path below a device or a missing name under /dev that ends in ".." names nothing.
  describe('with no files', () => {
    const answers = () => { const h = hostFactory(kind)(); made.push(h); return stat(h); };

    test('/dev/null is the device', () => { expect(answers()('/dev/null')).toMatchObject({ rdev: 0x103n }); });
    test('a path below a device is ENOTDIR', () => { expect(answers()('/dev/null/..')).toBe(-ENOTDIR); });
    test('a missing name under /dev that ends in ".." is ENOENT', () => { expect(answers()('/dev/foo/..')).toBe(-ENOENT); });
  });
});
