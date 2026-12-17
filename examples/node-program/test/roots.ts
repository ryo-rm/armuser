// The roots that the tests of the programs run in: a directory of this machine that the guest sees as "/", filled from the pinned packages.
import fs from 'node:fs';
import path from 'node:path';
import type { RunChild } from '../../../tests/support/child.ts';


/** The files that the commands of the tests read: /file.txt of four lines, and /dir with a.txt, b.txt and sub. */
export const FILE_TEXT = 'one\ntwo\nthree\nfour\n';
export function writeFixtures(root: string): void {
  fs.mkdirSync(path.join(root, 'dir', 'sub'), { recursive: true });
  fs.mkdirSync(path.join(root, 'work'), { recursive: true });
  fs.writeFileSync(path.join(root, 'file.txt'), FILE_TEXT);
  fs.writeFileSync(path.join(root, 'dir', 'a.txt'), 'a');
  fs.writeFileSync(path.join(root, 'dir', 'b.txt'), 'b');
}

/** Makes root/bin/NAME a link to busybox for each applet, as an installed busybox has them: the shell finds the commands of a pipeline there. */
export function linkApplets(root: string, applets: string[]): void {
  for (const applet of applets) {
    fs.rmSync(path.join(root, 'bin', applet), { force: true });
    fs.symlinkSync('busybox', path.join(root, 'bin', applet));
  }
}

export async function unpackApks(files: string[], root: string, runChild: RunChild): Promise<void> {
  for (const file of files) await runChild('tar', ['-xzf', file, '-C', root, '--exclude', '.*']);
}

export async function installDebian(files: string[], root: string, runChild: RunChild): Promise<void> {
  for (const file of files) {
    const { stdout: data } = await runChild('bsdtar', ['-xOf', file, 'data.tar.*'], { encoding: 'buffer', maxBuffer: 1 << 28 });
    await runChild('bsdtar', ['-xf', '-', '-C', root], { input: data });
  }
  fs.rmSync(path.join(root, 'bin'), { recursive: true, force: true });
  fs.symlinkSync('usr/bin', path.join(root, 'bin'));
  fs.symlinkSync('usr/lib', path.join(root, 'lib'));
}
