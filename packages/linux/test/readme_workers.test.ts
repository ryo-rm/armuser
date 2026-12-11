// The code of "Threads on workers" in README.md of the package: the Node example runs with real worker_threads, and the browser example is type-checked
// (a browser is not run here). Each block starts with a comment line that names its file; the test writes the blocks to a directory under test/, where
// the package resolves by its own name, as it does for a user.
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { built } from '../../../tests/support/built.ts';

const README = new URL('../README.md', import.meta.url);
const BUILT = 3 * 60_000;

/** The code of the fenced block of the README whose first line is `// NAME...`, without the fences. */
function block(name: string): string {
  const lines = fs.readFileSync(README, 'utf8').split('\n');
  const first = lines.findIndex((l, i) => lines[i - 1]?.startsWith('```') && l.startsWith(`// ${name}`));
  expect(first, `the README has the block ${name}`).toBeGreaterThan(0);
  const end = lines.indexOf('```', first);
  return `${lines.slice(first, end).join('\n')}\n`;
}

let dir: string;
let work: string;
beforeAll(() => {
  dir = fs.mkdtempSync(fileURLToPath(new URL('./readme-workers-', import.meta.url)));
  work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-readme-workers-'));
  fs.mkdirSync(path.join(work, 'DIR'));
  fs.copyFileSync(built('threads'), path.join(work, 'program'));
});
afterAll(() => {
  fs.rmSync(dir, { recursive: true, force: true });
  fs.rmSync(work, { recursive: true, force: true });
});

describe('Threads on workers', () => {
  test('the Node example runs a guest on four workers', () => {
    fs.writeFileSync(path.join(dir, 'main.mjs'), `${block('main.mjs')}console.log(JSON.stringify(r));\n`);
    fs.writeFileSync(path.join(dir, 'guest-worker.mjs'), block('guest-worker.mjs'));
    const lines = execFileSync(process.execPath, [path.join(dir, 'main.mjs')], { cwd: work, encoding: 'utf8', timeout: BUILT }).trimEnd().split('\n');
    expect([lines[0], JSON.parse(lines.at(-1) ?? '')]).toEqual(['counter 80000 ids 1 2 3 4', { kind: 'exit', code: 0 }]);
  }, BUILT);

  test('the worker script is one line', () => {
    expect(block('guest-worker.mjs')).toBe("// guest-worker.mjs\nimport '@armuser/linux/worker';\n");
  });

  test('the browser example type-checks in a module worker', () => {
    fs.writeFileSync(path.join(dir, 'steps.ts'), `${block('steps.ts')}export {};\n`);
    fs.writeFileSync(path.join(dir, 'guest-worker.ts'), block('guest-worker.mjs'));
    const tsconfig = path.join(dir, 'tsconfig.json');
    fs.writeFileSync(tsconfig, JSON.stringify({ extends: '../../../tsconfig.base.json', compilerOptions: { composite: false, declaration: false, isolatedDeclarations: false, noEmit: true, types: [] }, files: ['steps.ts', 'guest-worker.ts'] }));
    const tsc = fileURLToPath(new URL('../../../node_modules/typescript/bin/tsc', import.meta.url));
    const { status, stdout, stderr } = spawnSync(process.execPath, [tsc, '-p', tsconfig], { encoding: 'utf8' });
    expect(stdout + stderr).toBe('');
    expect(status).toBe(0);
  }, BUILT);
});
