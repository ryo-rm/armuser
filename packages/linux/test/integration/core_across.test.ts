import fs from 'node:fs';
import { open } from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect, inject } from 'vitest';
import { drive, start, type RunOutcome } from '@armuser/linux';
import { nodeHost } from '@armuser/linux/host-node';
import { linuxModuleTest as base } from '../../../../tests/support/fixtures.ts';

const programs = fileURLToPath(new URL('../../../../tests/e2e/linux', import.meta.url));
const cut = 50_000;

const test = base
  .extend('across', { scope: 'worker' }, () => inject('across'))
  .extend('root', async ({ across, runChild, tempDir }) => {
    const root = path.join(tempDir, 'root');
    await runChild('cmake', [`-DROOT=${root}`, `-DBUILD=${across.build}`, `-DEXT=${across.ext}`, `-DPROGRAMS=${across.programs}`, '-P', path.join(programs, 'root.cmake')]);
    return root;
  });

function ending(outcome: RunOutcome): string {
  if (outcome.kind === 'exit') return `exit ${outcome.code}\n`;
  if (outcome.kind === 'signal') return `stopped: the program was killed by signal ${outcome.signo}\n`;
  return `stopped: ${outcome.kind === 'stop' ? outcome.message : outcome.kind}\n`;
}

test.for(['mem', 'sigpipe', 'idreg'])('%s resumes in both builds', async (name, { across, tempDir, root, loaded: linux, runChild, signal }) => {
  const expected = path.join(programs, 'expected', `${name}.txt`);
  const nativeCore = path.join(tempDir, 'native.core');
  await runChild(across.run, [root, name, expected, '--stop-at', String(cut), nativeCore]);
  const output: Uint8Array[] = [];
  const put = (bytes: Uint8Array): void => { output.push(bytes.slice()); };
  await using stdin = await open('/dev/null', 'r');
  const options = { root, stdin: stdin.fd, stdout: put, stderr: put };
  {
    await using file = await open(nativeCore, 'r');
    using host = nodeHost(options);
    using resumed = await start({ ...linux, host, core: {
      size: fs.fstatSync(file.fd).size,
      read(offset, length) {
        const bytes = new Uint8Array(length);
        if (fs.readSync(file.fd, bytes, 0, length, offset) !== length) throw new Error('the core file ends early');
        return bytes;
      },
    } });
    const outcome = await drive(resumed, { signal });
    const joined = fs.readFileSync(`${nativeCore}.out`, 'utf8') + Buffer.concat(output).toString() + ending(outcome);
    expect.soft(joined, 'native to wasm32').toBe(fs.readFileSync(expected, 'utf8'));
  }

  output.length = 0;
  const wasmCore = path.join(tempDir, 'wasm32.core');
  {
    using host = nodeHost(options);
    using stopped = await start({ ...linux, host, elf: fs.readFileSync(path.join(root, 'bin', name)), argv: [`/bin/${name}`] });
    expect((await drive(stopped, { budget: cut, signal })).kind).toBe('yield');
    await using file = await open(wasmCore, 'w');
    const size = stopped.writeCore(100, (offset, bytes) => void fs.writeSync(file.fd, bytes, 0, bytes.length, Number(offset)));
    fs.ftruncateSync(file.fd, Number(size));
  }
  fs.writeFileSync(`${wasmCore}.out`, Buffer.concat(output));
  await runChild(across.run, [root, name, expected, '--from-core', wasmCore]);
});
