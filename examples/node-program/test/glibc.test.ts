// Dynamically linked programs of a glibc system: the Debian packages (glibc, coreutils, grep, sed, gawk, dash, a dynamic busybox, xz, tar, gzip, diffutils,
// findutils, perl and the libraries they need) are unpacked into a root, and the guest's own dynamic linker, ld-linux-aarch64.so.1, links them.
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { armuser, type Result } from './command.ts';
import { FILE_TEXT, unpackDeb, workDir, writeFixtures } from './roots.ts';

const DEBIAN = [
  'debian-libc6-2.41-12_deb13u5.deb', 'debian-libgcc-s1-14.2.0-19.deb', 'debian-coreutils-9.7-3.deb', 'debian-grep-3.11-4_b1.deb',
  'debian-sed-4.9-2_deb13u1.deb', 'debian-busybox-1_1.37.0-6_b9.deb', 'debian-dash-0.5.12-12.deb', 'debian-libacl1-2.3.2-2_b1.deb',
  'debian-libattr1-1_2.5.2-3.deb', 'debian-libselinux1-3.8.1-1.deb', 'debian-libgmp10-2_6.3.0_dfsg-3.deb', 'debian-libpcre2-8-0-10.46-1_deb13u3.deb',
  'debian-libcap2-1_2.75-10_deb13u1_b3.deb', 'debian-xz-utils-5.8.1-1_deb13u2.deb', 'debian-liblzma5-5.8.1-1_deb13u2.deb', 'debian-gawk-1_5.2.1-2_b2.deb',
  'debian-libsigsegv2-2.14-1_b2.deb', 'debian-libmpfr6-4.2.2-1.deb', 'debian-libreadline8t64-8.2-6.deb', 'debian-libtinfo6-6.5_20250216-2.deb',
  'debian-libssl3t64-3.5.9-1_deb13u1.deb', 'debian-zlib1g-1_1.3.dfsg_really1.3.1-1_deb13u1.deb', 'debian-libzstd1-1.5.7_dfsg-1.deb',
  'debian-diffutils-1_3.10-4.deb', 'debian-findutils-4.10.0-3.deb', 'debian-tar-1.35_dfsg-3.1.deb', 'debian-gzip-1.13-1_deb13u1.deb',
  'debian-libcrypt1-4.4.38-1.deb', 'debian-perl-base-5.40.1-6_deb13u1.deb',
];

describe('programs on glibc', () => {
  let work: string, root: string;

  beforeAll(() => {
    work = workDir('glibc');
    root = path.join(work, 'root');
    writeFixtures(root);
    for (const name of DEBIAN) unpackDeb(name, root, work);
    // A merged /usr, as Debian has it: the programs the packages put in /usr/bin are also in /bin, and the libraries are found from /lib.
    fs.rmSync(path.join(root, 'bin'), { recursive: true, force: true });
    fs.symlinkSync('usr/bin', path.join(root, 'bin'));
    fs.symlinkSync('usr/lib', path.join(root, 'lib'));
  }, 120000);
  afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

  // Runs /usr/bin/NAME ARGS, started under that name.
  const glibc = (name: string, args: string[]): Promise<Result> => armuser(root, ['--argv0', `/usr/bin/${name}`, path.join(root, 'usr', 'bin', name), ...args]);
  const hex = (algorithm: string, data: string) => createHash(algorithm).update(data).digest('hex');

  test.each([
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
  ])('%s', { timeout: 30000 }, async (_, name, args, stdout, status, stderr) => {
    expect(await glibc(name, args)).toEqual({ status, stdout, stderr });
  });

  test('ls reports the sizes of the files, through statx and the extended attributes', { timeout: 30000 }, async () => {
    expect(await glibc('ls', ['-n', '/dir/a.txt'])).toEqual({ status: 0, stdout: expect.stringMatching(/^-rw-r--r-- 1 0 0 1 \w{3} [ \d]\d [ \d]\d:\d\d \/dir\/a\.txt\n$/), stderr: '' });
  });

  test('cp copies a file', { timeout: 30000 }, async () => {
    expect(await glibc('cp', ['/file.txt', '/work/copy'])).toEqual({ status: 0, stdout: '', stderr: '' });
    expect(fs.readFileSync(path.join(root, 'work', 'copy'), 'utf8')).toBe(FILE_TEXT);
  });

  test('find walks a directory', { timeout: 30000 }, async () => {
    const found = await glibc('find', ['/dir']);
    expect({ ...found, stdout: found.stdout.split('\n').sort() }).toEqual({ status: 0, stdout: ['', '/dir', '/dir/a.txt', '/dir/b.txt', '/dir/sub'], stderr: '' });
  });

  describe('compression and archives, through liblzma, zlib and the library of tar and gzip', () => {
    const dash = (script: string) => glibc('dash', ['-c', script]);

    test('xz compresses and decompresses', { timeout: 30000 }, async () => {
      const numbers = Array.from({ length: 3000 }, (_, i) => `${i + 1}\n`).join('');
      expect(await dash('/usr/bin/seq 1 3000 | /usr/bin/xz -1 -c | /usr/bin/xz -dc | /usr/bin/sha256sum')).toEqual({ status: 0, stdout: `${hex('sha256', numbers)}  -\n`, stderr: '' });
    });

    test('gzip compresses and decompresses', { timeout: 30000 }, async () => {
      expect(await dash('/usr/bin/gzip -c /file.txt | /usr/bin/gzip -dc')).toEqual({ status: 0, stdout: FILE_TEXT, stderr: '' });
    });

    test('tar writes an archive and lists it', { timeout: 30000 }, async () => {
      expect(await dash('/usr/bin/tar -cf /work/t.tar -C / dir && /usr/bin/tar -tf /work/t.tar')).toEqual({ status: 0, stdout: 'dir/\ndir/a.txt\ndir/b.txt\ndir/sub/\n', stderr: '' });
    });
  });

  test('the linker runs as a program with its own library path', { timeout: 30000 }, async () => {
    const linker = path.join(root, 'usr', 'lib', 'ld-linux-aarch64.so.1');
    expect(await armuser(root, [linker, '--library-path', '/usr/lib/aarch64-linux-gnu', '/usr/bin/echo', 'via the linker'])).toEqual({ status: 0, stdout: 'via the linker\n', stderr: '' });
  });
});
