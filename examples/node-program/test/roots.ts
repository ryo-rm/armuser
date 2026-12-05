// The roots that the tests of the programs run in: a directory of this machine that the guest sees as "/", filled from the pinned packages.
import { execFileSync } from 'node:child_process';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { BUSYBOX_STATIC, pinned } from '../../../tests/support/pinned.ts';

/** A new empty directory for a test file, under the temporary directory of this machine. Its caller removes it. */
export function workDir(name: string): string {
  return fs.mkdtempSync(path.join(os.tmpdir(), `armuser-${name}-`));
}

/** The files that the commands of the tests read: /file.txt of four lines, and /dir with a.txt, b.txt and sub. */
export const FILE_TEXT = 'one\ntwo\nthree\nfour\n';
export function writeFixtures(root: string): void {
  fs.mkdirSync(path.join(root, 'dir', 'sub'), { recursive: true });
  fs.mkdirSync(path.join(root, 'work'), { recursive: true });
  fs.writeFileSync(path.join(root, 'file.txt'), FILE_TEXT);
  fs.writeFileSync(path.join(root, 'dir', 'a.txt'), 'a');
  fs.writeFileSync(path.join(root, 'dir', 'b.txt'), 'b');
}

/** Unpacks an Alpine package into root: a gzip of a tar, whose control files begin with a dot. */
export function unpackApk(name: string, root: string): void {
  execFileSync('tar', ['-xzf', pinned(name), '-C', root, '--exclude', '.*'], { stdio: 'ignore' });
}

/** Puts the static busybox of the pinned package at root/bin/busybox. */
export function installStaticBusybox(root: string, scratch: string): void {
  fs.mkdirSync(path.join(root, 'bin'), { recursive: true });
  execFileSync('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', scratch, 'bin/busybox.static'], { stdio: 'ignore' });
  fs.copyFileSync(path.join(scratch, 'bin', 'busybox.static'), path.join(root, 'bin', 'busybox'));
  fs.chmodSync(path.join(root, 'bin', 'busybox'), 0o755);
}

/** Makes root/bin/NAME a link to busybox for each applet, as an installed busybox has them: the shell finds the commands of a pipeline there. */
export function linkApplets(root: string, applets: string[]): void {
  for (const applet of applets) {
    fs.rmSync(path.join(root, 'bin', applet), { force: true });
    fs.symlinkSync('busybox', path.join(root, 'bin', applet));
  }
}

/**
 * Unpacks a Debian package into root. A .deb is an ar archive: the magic, then members of a 60-byte header (name, ..., size in decimal at 48) and their
 * bytes, padded to even length. The files are in the member data.tar.*, which tar reads whatever its compression.
 */
export function unpackDeb(name: string, root: string, scratch: string): void {
  const bytes = fs.readFileSync(pinned(name));
  assert.equal(bytes.subarray(0, 8).toString('latin1'), '!<arch>\n');
  for (let at = 8; at + 60 <= bytes.length;) {
    const member = bytes.subarray(at, at + 16).toString('latin1').trim(), size = Number(bytes.subarray(at + 48, at + 58).toString('latin1'));
    if (member.startsWith('data.tar')) {
      const data = path.join(scratch, member);
      fs.writeFileSync(data, bytes.subarray(at + 60, at + 60 + size));
      execFileSync('tar', ['-xf', data, '-C', root], { stdio: 'ignore' });
      return;
    }
    at += 60 + size + (size % 2);
  }
  assert.fail(`no data.tar in ${name}`);
}
