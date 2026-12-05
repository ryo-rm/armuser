// The command and the code of README.md. The repository's README and the package's carry the same command and code, and each test reads both, so
// that neither copy drifts untested. The code is a file of the test directory (readme_code.ts) that the test runs, with `DIR` and `program` made
// a directory and a file of the current directory.
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, test } from 'vitest';
import { built } from '../../../tests/support/built.ts';

const END = '// Above this line is the code of README.md, word for word; the test reads what follows.';
const READMES = [new URL('../../../README.md', import.meta.url), new URL('../README.md', import.meta.url)];

/** The lines of the README block that is indented by a tab and begins with the import of node:fs. */
function codeOf(readme: URL): string[] {
  const lines = fs.readFileSync(readme, 'utf8').split('\n');
  const first = lines.indexOf('\timport fs from \'node:fs\';');
  expect(first, `${readme.pathname} has the code`).toBeGreaterThan(0);
  const code: string[] = [];
  for (let i = first; lines[i]?.startsWith('\t'); i++) code.push(lines[i].slice(1));
  return code;
}

let work: string;
beforeEach(() => {
  work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-readme-'));
  fs.mkdirSync(path.join(work, 'DIR'));
  fs.copyFileSync(built('threads'), path.join(work, 'program'));
});
afterEach(() => fs.rmSync(work, { recursive: true, force: true }));

describe('the command', () => {
  test.each(READMES)('is the same line in %s', (readme) => {
    expect(fs.readFileSync(readme, 'utf8').split('\n').find((l) => l.startsWith('\tnpx '))).toBe('\tnpx @armuser/linux --root DIR ./program args...');
  });

  test('is named armuser once installed', () => {
    const { bin } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { bin: Record<string, string> };
    expect(Object.keys(bin)).toEqual(['armuser']);
  });

  test('runs a static guest with no module path', () => {
    const { bin } = JSON.parse(fs.readFileSync(new URL('../package.json', import.meta.url), 'utf8')) as { bin: { armuser: string } };
    const { status, stdout } = spawnSync(process.execPath, [fileURLToPath(new URL(`../${bin.armuser}`, import.meta.url)), '--root', path.join(work, 'DIR'), path.join(work, 'program')], { encoding: 'utf8', env: { ...process.env, ARMUSER_MODULE: undefined } });
    expect([status, stdout.split('\n')[0]]).toEqual([0, 'counter 80000 ids 1 2 3 4']);
  });
});

describe('the code', () => {
  test('is the code of readme_code.ts in the README of the repository', () => {
    const lines = fs.readFileSync(new URL('./readme_code.ts', import.meta.url), 'utf8').split('\n');
    expect(codeOf(READMES[0])).toEqual(lines.slice(0, lines.indexOf(END)));
  });

  test('is the same in the README of the package', () => {
    expect(codeOf(READMES[1])).toEqual(codeOf(READMES[0]));
  });

  test('runs a static guest with @armuser/linux and its dependency', () => {
    const lines = execFileSync(process.execPath, [fileURLToPath(new URL('./readme_code.ts', import.meta.url))], { cwd: work, encoding: 'utf8' }).trimEnd().split('\n');
    expect([lines[0], JSON.parse(lines.at(-1) ?? '')]).toEqual(['counter 80000 ids 1 2 3 4', { kind: 'exit', code: 0 }]);
  });
});
