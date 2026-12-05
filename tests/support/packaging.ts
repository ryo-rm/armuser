// What the packaging tests of the three packages share: the declarations the build wrote, and the projects of the sources as the compiler reads them.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repo: string = fileURLToPath(new URL('../..', import.meta.url));

/**
 * Where in the declarations of a package a parameter is a destructuring pattern, as `file:line: pattern`. The compiler writes the pattern of an implementation
 * into the declaration, with the local names of the body, where the signature should say `options`. The TypeScript of the workspace has no script API: a pattern
 * is a `{` or `[` that follows `(` or `,` and whose closing bracket is followed by `:` or `?:` (a type literal there is followed by `|`, `)`, `,` or `;`).
 * Comments are blanked first, with their line breaks kept.
 */
export function destructuredParameters(packageDir: string): string[] {
  const dist = path.join(packageDir, 'dist');
  const found: string[] = [];
  const declarations = fs.readdirSync(dist, { recursive: true, encoding: 'utf8' }).filter((f) => f.endsWith('.d.ts'));
  assert.ok(declarations.length > 0, `no declaration in ${dist}: the build writes them`);
  for (const file of declarations) {
    const text = fs.readFileSync(path.join(dist, file), 'utf8').replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, (c) => c.replace(/[^\n]/g, ' '));
    for (const open of text.matchAll(/[(,]\s*([{[])/g)) {
      const start = open.index + open[0].length - 1;
      let depth = 0, end = start;
      for (; end < text.length; end++) {
        if ('{['.includes(text[end])) depth++;
        else if ('}]'.includes(text[end]) && --depth === 0) break;
      }
      if (/^\??\s*:/.test(text.slice(end + 1))) found.push(`${file}:${text.slice(0, start).split('\n').length}: ${text.slice(start, end + 1).replace(/\s+/g, ' ')}`);
    }
  }
  return found;
}

/** The `types` and `lib` of the project `file` of a package directory, and the source files it compiles (`./src/...`), as `tsc --showConfig` resolves them. */
export function project(packageDir: string, file: string): { types: string[]; lib: string[]; files: string[] } {
  const config = JSON.parse(execFileSync(path.join(repo, 'node_modules', '.bin', 'tsc'), ['-p', file, '--showConfig'], { cwd: packageDir, encoding: 'utf8' })) as
    { compilerOptions: { types: string[]; lib: string[] }; files: string[] };
  return { types: config.compilerOptions.types, lib: config.compilerOptions.lib, files: config.files };
}
