// Dynamically linked programs of the pinned Alpine packages (busybox linked against musl, musl, xz and its library) in a root that holds them as files:
// the guest's own dynamic linker, ld-musl, links them, as on a kernel.
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { MUSL } from '../../../tests/support/pinned.ts';
import { armuser } from './command.ts';
import { linkApplets, unpackApk, workDir, writeFixtures } from './roots.ts';

describe('busybox and xz, dynamically linked against musl', () => {
  let work: string, root: string, busybox: string;

  beforeAll(() => {
    work = workDir('dynamic');
    root = path.join(work, 'root');
    busybox = path.join(root, 'bin', 'busybox');
    writeFixtures(root);
    for (const name of ['alpine-busybox-1.37.0-r31.apk', MUSL, 'alpine-xz-5.8.4-r0.apk', 'alpine-xz-libs-5.8.4-r0.apk']) unpackApk(name, root);
    linkApplets(root, ['sh', 'seq', 'sort', 'head', 'hexdump', 'sha256sum']);
  }, 60000);
  afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

  test.each([
    ['echo prints its arguments', ['echo', 'hello', 'world'], 'hello world\n', 0, ''],
    ['false exits with 1', ['false'], '', 1, ''],
    ['cat of a missing file fails with the errno text', ['cat', '/missing'], '', 1, "cat: can't open '/missing': No such file or directory\n"],
    ['awk computes in floating point', ['awk', 'BEGIN { print 1/3, 2^0.5, int(3.9); printf "%.10f\\n", 22/7 }'], '0.333333 1.41421 3\n3.1428571429\n', 0, ''],
    // The shell forks and the children exec the applets from /bin, each a dynamic program again.
    ['a pipeline of three commands sorts what the first one counts', ['sh', '-c', 'seq 1 2000 | sort -rn | head -3'], '2000\n1999\n1998\n', 0, ''],
  ])('busybox: %s', { timeout: 30000 }, async (_, applet, stdout, status, stderr) => {
    expect(await armuser(root, [busybox, ...applet])).toEqual({ status, stdout, stderr });
  });

  // A library other than libc: xz loads liblzma.so.5, which the interpreter finds, maps, relocates and initializes.
  describe('xz', () => {
    const numbers = Array.from({ length: 3000 }, (_, i) => `${i + 1}\n`).join('');

    test('compresses and decompresses through liblzma', { timeout: 30000 }, async () => {
      const result = await armuser(root, [busybox, 'sh', '-c', 'seq 1 3000 | /usr/bin/xz -1 -c | /usr/bin/xz -dc | sha256sum']);
      expect(result).toEqual({ status: 0, stdout: `${createHash('sha256').update(numbers).digest('hex')}  -\n`, stderr: '' });
    });

    test('writes the magic number of its format', { timeout: 30000 }, async () => {
      const result = await armuser(root, [busybox, 'sh', '-c', 'seq 1 3000 | /usr/bin/xz -1 -c | head -c 6 | hexdump -C']);
      expect(result).toEqual({ status: 0, stdout: expect.stringMatching(/^00000000  fd 37 7a 58 5a 00 +\|\.7zXZ\.\|\n00000006\n$/), stderr: '' });
    });
  });
});
