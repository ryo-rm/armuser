// The code of README.md is a file of the test directory (readme_code.ts) that the test runs: the README carries its lines, word for word.
import fs from 'node:fs';
import { expect, test } from 'vitest';

const END = '// Above this line is the code of README.md, word for word; the test reads what follows.';

/** The lines of the README block that is indented by a tab and begins with the import of node:fs. */
function readmeCode(): string[] {
  const lines = fs.readFileSync(new URL('../README.md', import.meta.url), 'utf8').split('\n');
  const first = lines.indexOf('\timport fs from \'node:fs\';');
  expect(first, 'README.md has the code').toBeGreaterThan(0);
  const code: string[] = [];
  for (let i = first; lines[i]?.startsWith('\t'); i++) code.push(lines[i].slice(1));
  return code;
}

test('the README carries the code of readme_code.ts', () => {
  const lines = fs.readFileSync(new URL('./readme_code.ts', import.meta.url), 'utf8').split('\n');
  expect(readmeCode()).toEqual(lines.slice(0, lines.indexOf(END)));
});

test('the code of the README runs a guest to its system call', async () => {
  const { cpu, ev } = await import('./readme_code.ts');
  expect([ev, cpu.state.x(0)]).toEqual([{ kind: 'syscall', imm: 0x123 }, 13n]);
});
