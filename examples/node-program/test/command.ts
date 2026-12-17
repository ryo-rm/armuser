// The command of the package, `armuser`, as `npx @armuser/linux` and the script `program` of this project run it: the file that "bin" of the package
// names, started by the Node that runs the tests. The file is found through the manifest of the package, so the test does not depend on when the
// installer linked the command.
import type { RunChild } from '../../../tests/support/child.ts';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';

export function commandPath(): string {
  const manifestUrl = new URL(import.meta.resolve('@armuser/linux/package.json'));
  const manifest = JSON.parse(fs.readFileSync(manifestUrl, 'utf8')) as { bin: { armuser: string } };
  return fileURLToPath(new URL(manifest.bin.armuser, manifestUrl));
}

interface Result { status: number; stdout: string; stderr: string }

/**
 * What `armuser --root ROOT ...words` printed and its exit status. `words` begin with the options or the program, a file of this machine.
 * `input` is the program's standard input. A signal rejects the promise. If the command exceeds its timeout the error includes the deadline.
 */
export async function armuser(runChild: RunChild, command: string, root: string, words: string[], { input = '', timeout = 28000 }: { input?: string; timeout?: number } = {}): Promise<Result> {
  const { status, signal, timedOut, stdout, stderr } = await runChild(process.execPath, [command, '--root', root, ...words], {
    env: { ARMUSER_MODULE: undefined }, input, timeout, allowFailure: true,
  });
  if (timedOut) throw new Error(`armuser ${words.join(' ')} timed out after ${timeout} ms (${signal})`);
  if (status === null) throw new Error(`armuser ${words.join(' ')} terminated by ${signal}`);
  return { status, stdout, stderr };
}
