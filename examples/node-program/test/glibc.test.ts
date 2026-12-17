// Dynamically linked programs of a glibc system: the Debian packages (glibc, coreutils, grep, sed, gawk, dash, a dynamic busybox, xz, tar, gzip, diffutils,
// findutils, perl and the libraries they need) are unpacked into a root, and the guest's own dynamic linker, ld-linux-aarch64.so.1, links them.
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { describe, expect } from 'vitest';
import { programTest as test } from './fixtures.ts';
import { FILE_TEXT } from './roots.ts';

describe('programs on glibc', () => {
  const hex = (algorithm: string, data: string) => createHash(algorithm).update(data).digest('hex');

  test.for<[string, string, string[], string, number, string]>([
    ['echo prints its arguments', 'echo', ['hello', 'world'], 'hello world\n', 0, ''],
    ['cat of a missing file fails with the errno text', 'cat', ['/missing'], '', 1, 'cat: /missing: No such file or directory\n'],
    ['seq counts in fractions', 'seq', ['1', '0.25', '2'], '1.00\n1.25\n1.50\n1.75\n2.00\n', 0, ''],
    ['sha256sum matches the hash Node computes', 'sha256sum', ['/file.txt'], `${hex('sha256', FILE_TEXT)}  /file.txt\n`, 0, ''],
    ['grep prints the matching lines', 'grep', ['o', '/file.txt'], 'one\ntwo\nfour\n', 0, ''],
    ['grep exits with 1 without a match', 'grep', ['zzz', '/file.txt'], '', 1, ''],
    ['sed substitutes', 'sed', ['s/o/0/', '/file.txt'], '0ne\ntw0\nthree\nf0ur\n', 0, ''],
    ['gawk computes in floating point', 'gawk', ['BEGIN { print 1/3, 2^0.5, int(3.9); printf "%.10f\\n", 22/7 }'], '0.333333 1.41421 3\n3.1428571429\n', 0, ''],
    ['diff shows the difference of two files and exits with 1', 'diff', ['/file.txt', '/dir/a.txt'], '1,4c1\n< one\n< two\n< three\n< four\n---\n> a\n\\ No newline at end of file\n', 1, ''],
    // The shells fork, exec the programs of /usr/bin and join them with pipes.
    ['dash runs a pipeline of three commands', 'dash', ['-c', '/usr/bin/seq 1 20000 | /usr/bin/sort -rn | /usr/bin/head -3'], '20000\n19999\n19998\n', 0, ''],
    ['the dynamic busybox runs a shell with a pipe', 'busybox', ['sh', '-c', 'echo $((6*7)) | /usr/bin/tr 4 5'], '52\n', 0, ''],
    // Perl opens the device files of /dev, which the host serves whether the root has a /dev or not.
    ['perl reads and writes the devices', 'perl', ['-e', 'open(my $n, "<", "/dev/null") or die "null: $!"; print read($n, my $b, 10), "\\n"; open(my $o, ">", "/dev/null") or die "out: $!"; print $o "x"; close $o; '
      + 'open(my $z, "<", "/dev/zero") or die "zero: $!"; read($z, $b, 4); print unpack("H*", $b), "\\n"; open(my $f, ">", "/dev/full") or die "full: $!"; print $f "x"; print close($f) ? "closed" : "full: $!", "\\n"'],
    '0\n00000000\nfull: No space left on device\n', 0, ''],
  ])('%s', { timeout: 30000 }, async ([, name, args, stdout, status, stderr], { glibc }) => {
    expect(await glibc(name, args)).toEqual({ status, stdout, stderr });
  });

  test('ls reports the sizes of the files, through statx and the extended attributes', { timeout: 30000 }, async ({ glibc }) => {
    expect(await glibc('ls', ['-n', '/dir/a.txt'])).toEqual({ status: 0, stdout: expect.stringMatching(/^-rw-r--r-- 1 0 0 1 \w{3} [ \d]\d [ \d]\d:\d\d \/dir\/a\.txt\n$/), stderr: '' });
  });

  test('cp copies a file', { timeout: 30000 }, async ({ glibc, glibcRoot: root }) => {
    expect(await glibc('cp', ['/file.txt', '/work/copy'])).toEqual({ status: 0, stdout: '', stderr: '' });
    expect(fs.readFileSync(path.join(root, 'work', 'copy'), 'utf8')).toBe(FILE_TEXT);
  });

  test('find walks a directory', { timeout: 30000 }, async ({ glibc }) => {
    const found = await glibc('find', ['/dir']);
    expect({ ...found, stdout: found.stdout.split('\n').sort() }).toEqual({ status: 0, stdout: ['', '/dir', '/dir/a.txt', '/dir/b.txt', '/dir/sub'], stderr: '' });
  });

  describe('compression and archives, through liblzma, zlib and the library of tar and gzip', () => {
    test('xz compresses and decompresses', { timeout: 30000 }, async ({ dash }) => {
      const numbers = Array.from({ length: 3000 }, (_, i) => `${i + 1}\n`).join('');
      expect(await dash('/usr/bin/seq 1 3000 | /usr/bin/xz -1 -c | /usr/bin/xz -dc | /usr/bin/sha256sum')).toEqual({ status: 0, stdout: `${hex('sha256', numbers)}  -\n`, stderr: '' });
    });

    test('gzip compresses and decompresses', { timeout: 30000 }, async ({ dash }) => {
      expect(await dash('/usr/bin/gzip -c /file.txt | /usr/bin/gzip -dc')).toEqual({ status: 0, stdout: FILE_TEXT, stderr: '' });
    });

    test('tar writes an archive and lists it', { timeout: 30000 }, async ({ dash }) => {
      expect(await dash('/usr/bin/tar -cf /work/t.tar -C / dir && /usr/bin/tar -tf /work/t.tar')).toEqual({ status: 0, stdout: 'dir/\ndir/a.txt\ndir/b.txt\ndir/sub/\n', stderr: '' });
    });
  });

  test('the linker runs as a program with its own library path', { timeout: 30000 }, async ({ armuser, glibcRoot: root }) => {
    const linker = path.join(root, 'usr', 'lib', 'ld-linux-aarch64.so.1');
    expect(await armuser(root, [linker, '--library-path', '/usr/lib/aarch64-linux-gnu', '/usr/bin/echo', 'via the linker'])).toEqual({ status: 0, stdout: 'via the linker\n', stderr: '' });
  });
});
