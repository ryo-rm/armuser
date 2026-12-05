// The command of the package, `armuser`, as `npx @armuser/linux` and the script `program` of this project run it: the file that "bin" of the package
// names, started by the Node that runs the tests. The file is found through the manifest of the package, so the test does not depend on when the
// installer linked the command.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';

const manifestUrl = new URL(import.meta.resolve('@armuser/linux/package.json'));
const manifest = JSON.parse(fs.readFileSync(manifestUrl, 'utf8')) as { bin: { armuser: string } };
const command: string = fileURLToPath(new URL(manifest.bin.armuser, manifestUrl));

// The environment of the runner without ARMUSER_MODULE, so that the command runs the module the package ships.
const { ARMUSER_MODULE: _inherited, ...env } = process.env;

export interface Result { status: number; stdout: string; stderr: string }

/**
 * What `armuser --root ROOT ...words` printed and its exit status. `words` begin with the options or the program, a file of this machine.
 * `input` is the program's standard input. A signal rejects the promise. If the command exceeds its timeout the error includes the deadline.
 */
export function armuser(root: string, words: string[], { input = '', timeout = 28000 }: { input?: string; timeout?: number } = {}): Promise<Result> {
  return new Promise<Result>((resolve, reject) => {
    const child = spawn(process.execPath, [command, '--root', root, ...words], { stdio: ['pipe', 'pipe', 'pipe'], timeout, killSignal: 'SIGKILL', env });
    child.on('error', reject);
    const stdout: Buffer[] = [], stderr: Buffer[] = [];
    child.stdout.on('data', (chunk: Buffer) => stdout.push(chunk));
    child.stderr.on('data', (chunk: Buffer) => stderr.push(chunk));
    child.on('close', (status, signal) => {
      if (status === null) {
        const reason = child.killed ? `timed out after ${timeout} ms (${signal})` : `terminated by ${signal}`;
        reject(new Error(`armuser ${words.join(' ')}: ${reason}`));
      } else {
        resolve({ status, stdout: Buffer.concat(stdout).toString('utf8'), stderr: Buffer.concat(stderr).toString('utf8') });
      }
    });
    child.stdin?.end(input);
  });
}
