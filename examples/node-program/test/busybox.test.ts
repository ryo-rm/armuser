// The static busybox 1.37.0 of the pinned Alpine package, in a root that holds it as /bin/busybox with the applets that a shell starts.
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { armuser } from './command.ts';
import { FILE_TEXT, installStaticBusybox, linkApplets, workDir, writeFixtures } from './roots.ts';

describe('busybox, statically linked', () => {
  let work: string, root: string, busybox: string;

  beforeAll(() => {
    work = workDir('busybox');
    root = path.join(work, 'root');
    busybox = path.join(root, 'bin', 'busybox');
    writeFixtures(root);
    installStaticBusybox(root, work);
    linkApplets(root, ['seq', 'sh', 'sort', 'head']);
  }, 60000);
  afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

  test('reports a command that exceeds its deadline', async () => {
    await expect(armuser(root, [busybox, 'sh', '-c', 'while :; do :; done'], { timeout: 100 })).rejects.toThrow('timed out after 100 ms');
  });

  test.each([
    ['echo prints its arguments', ['echo', 'hello', 'world'], 'hello world\n', 0, ''],
    ['ls lists a directory of the root', ['ls', '/dir'], 'a.txt\nb.txt\nsub\n', 0, ''],
    ['sh computes in a script and exits with the status the script names', ['sh', '-c', 'echo $((6 * 7)); exit 3'], '42\n', 3, ''],
    ['the guest shell signals itself', ['sh', '-c', 'kill -TERM $$'], '', 143, 'armuser: the program was killed by SIGTERM\n'],
    ['hostname prints the name of the layer', ['hostname'], 'armuser\n', 0, ''],
    ['false exits with 1', ['false'], '', 1, ''],
    ['cat of a missing file fails with the errno text', ['cat', '/missing'], '', 1, "cat: can't open '/missing': No such file or directory\n"],
    ['awk computes in floating point', ['awk', 'BEGIN { print 1/3, 2^0.5, 1e308*10, int(3.9), sqrt(2); printf "%.10f %d\\n", 22/7, 7.9 }'],
      '0.333333 1.41421 inf 3 1.41421\n3.1428571429 7\n', 0, ''],
    ['sha256sum matches the hash Node computes', ['sha256sum', '/file.txt'], `${createHash('sha256').update(FILE_TEXT).digest('hex')}  /file.txt\n`, 0, ''],
    ['a pipeline of three commands sorts what the first one counts', ['sh', '-c', 'seq 1 2000 | sort -rn | head -3'], '2000\n1999\n1998\n', 0, ''],
  ])('%s', { timeout: 30000 }, async (_, applet, stdout, status, stderr) => {
    expect(await armuser(root, [busybox, ...applet])).toEqual({ status, stdout, stderr });
  });
});
