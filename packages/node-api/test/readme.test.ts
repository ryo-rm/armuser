// The code of README.md of the package is what a reader copies: it is the entry loadAddon, not the lower entry, and it runs as a file with the add-on of @node-rs/argon2.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, describe, expect, test } from 'vitest';
import { ARGON2_OPTIONS, argon2Expected, remove, work } from './addons.ts';
import { createRequire } from 'node:module';

const packageDir = fileURLToPath(new URL('..', import.meta.url));
afterAll(remove);

// The first run of lines that begin with a tab: the code of the page, without the tab.
function firstCode(readme: string): string[] {
  const lines = readme.split('\n'), first = lines.findIndex((l) => l.startsWith('\t'));
  expect(first, 'README.md has code').toBeGreaterThan(-1);
  const code: string[] = [];
  for (let i = first; lines[i]?.startsWith('\t'); i++) code.push(lines[i].slice(1));
  return code;
}

describe('the code of README.md', () => {
  const code = firstCode(fs.readFileSync(path.join(packageDir, 'README.md'), 'utf8')).join('\n');

  test('imports loadAddon and calls it on the bytes of the add-on', () => {
    expect(code).toContain('import { loadAddon } from \'@armuser/node-api\';');
    expect(code).toContain('await loadAddon(');
  });

  test.each(['nodeHost', 'moduleOptions', 'node.close', 'start('])('does not show %s of the lower entry', (name) => {
    expect(code).not.toContain(name);
  });

  test('runs as a file with the add-on of @node-rs/argon2, whose exports then hash', { timeout: 120000 }, () => {
    const add = createRequire(import.meta.url).resolve('@node-rs/argon2-linux-arm64-musl');
    // The packages are imported by name, as an installer links them.
    const dir = path.join(work, 'readme');
    fs.mkdirSync(path.join(dir, 'node_modules/@armuser'), { recursive: true });
    for (const name of ['node-api', 'linux', 'core']) fs.symlinkSync(path.join(packageDir, '..', name), path.join(dir, 'node_modules/@armuser', name));
    const file = path.join(dir, 'readme.mjs');
    const options = { ...ARGON2_OPTIONS, salt: [...ARGON2_OPTIONS.salt] };
    fs.writeFileSync(file, `${code.replace(/'[^']*\.node'/, JSON.stringify(add))}\nconsole.log(argon2.hashSync('correct horse', { ...${JSON.stringify(options)}, salt: new Uint8Array(${JSON.stringify(options.salt)}) }));\n`);
    expect(execFileSync(process.execPath, [file], { cwd: dir, encoding: 'utf8' }).trim()).toBe(argon2Expected('correct horse'));
  });
});
