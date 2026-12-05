// The system-call programs of tests/e2e/linux (C files) as the tests run them: built when the test starts with the clang and lld of build/guests/llvm-bin, by
// the script that CTest and the recording of the kernel's output run too (tests/e2e/linux/build.cmake), and the output a Linux kernel gave for each.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { built } from './built.ts';

const repo: string = fileURLToPath(new URL('../..', import.meta.url));
const linux = path.join(repo, 'tests', 'e2e', 'linux');

/** The bytes of the program NAME of tests/e2e/linux, built (a static AArch64 Linux file) in `outDir`, which the caller removes. */
export function buildProgram(name: string, outDir: string): Buffer {
  const defs = { LLVM_BIN: built('llvm-bin'), EXT: path.join(repo, 'build', 'ext'), SRC: linux, OUT: outDir, NAMES: name };
  const r = spawnSync('cmake', [...Object.entries(defs).map(([k, v]) => `-D${k}=${v}`), '-P', path.join(linux, 'build.cmake')], { encoding: 'utf8' });
  assert.equal(r.status, 0, `building ${name} failed: ${r.error ?? r.stderr}`);
  return fs.readFileSync(path.join(outDir, name));
}

/** What the program NAME printed on a Linux kernel, then its "exit STATUS" line (tests/e2e/linux/expected). */
export function kernelOutput(name: string): string {
  return fs.readFileSync(path.join(linux, 'expected', `${name}.txt`), 'latin1');
}
