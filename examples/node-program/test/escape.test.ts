// A shell of the guest that makes links out of its root and uses them with the commands a script would, through the Linux layer and the Node host of the
// command: nothing beside the root is read, created or changed, and nothing of it reaches the output. The host-table half of this is in the tests of
// @armuser/linux (host_node_escape).
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, expect, test } from 'vitest';
import { BUSYBOX_STATIC, pinned } from '../../../tests/support/pinned.ts';
import { MARK, boundary, type Boundary } from '../../../tests/support/root_boundary.ts';
import { armuser } from './command.ts';

let dir: string, work: string, b: Boundary;
beforeEach(() => {
  dir = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-escape-'));
  work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-escape-busybox-'));
  b = boundary(dir);
});
afterEach(() => {
  fs.rmSync(dir, { recursive: true, force: true });
  fs.rmSync(work, { recursive: true, force: true });
});

test('a shell that links out of its root reads and changes nothing there', async () => {
  execFileSync('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', work, 'bin/busybox.static'], { stdio: 'ignore' });
  fs.mkdirSync(path.join(b.root, 'bin'));
  const busybox = path.join(b.root, 'bin', 'busybox');
  fs.renameSync(path.join(work, 'bin', 'busybox.static'), busybox);
  fs.chmodSync(busybox, 0o755);
  for (const applet of ['cat', 'chmod', 'chown', 'cp', 'echo', 'ln', 'ls', 'mkdir', 'mv', 'rm', 'sh', 'touch']) fs.symlinkSync('busybox', path.join(b.root, 'bin', applet));
  const { outside, secret, victim } = b;
  const script = [
    `ln -s ${outside}/created /x; echo guest > /x`,
    'ln -s ../outside/created-rel /y; echo guest > /y',
    `ln -s ${secret} /s; cat /s; cp /s /copy; cat /copy`,
    `ln -s ${victim} /v; echo guest > /v; echo guest >> /v; chmod 777 /v; chown 5:5 /v; touch /v; rm -f /v/x`,
    `ln -s ${outside} /d; ls /d; ls -l /d/; ls /d/*/; echo /d/*/*; cat /d/${MARK}-file; echo guest > /d/planted; mkdir /d/sub; rm -rf /d/${MARK}-dir; mv /d/${MARK}-file /stolen; cat /stolen`,
    `cd /d && ls && cat ${MARK}-file; cd /`,
    `mkdir /a; cd /a; mv /a /b; ln -s ${outside} /a; ls; ls .; cat ${MARK}-file; cd /`,
    `ln -s ${victim} /.armuser-owners; ln -s ${victim} /.armuser-owners.1; ln -s ${victim} /root.armuser-owners; chown 7:7 /; chown 8:8 /bin; touch /new; chown 9:9 /new`,
    `cat /../outside/${MARK}-file; cat ../outside/${MARK}-file; ls /..; ls /../outside`,
    'echo done',
  ].join('\n');
  const { status, stdout, stderr } = await armuser(b.root, [busybox, 'sh', '-c', script]);
  expect(status, stdout + stderr).toBe(0);
  expect(stdout).toMatch(/done\n$/);
  expect(fs.readFileSync(path.join(b.root, 'new'), 'utf8')).toBe('');
  b.assertIntact(undefined, stdout + stderr);
});
