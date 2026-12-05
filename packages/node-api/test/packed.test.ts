// The three packages as a consumer outside this workspace gets them: `pnpm pack` writes the tarballs, a new directory with a package.json of its own installs them
// by their file names, and the project there is compiled under node16 and under bundler with the strict settings of a consumer (no skipLibCheck, no ambient types,
// the DOM library), and run on Node: the command through npx, and the code of each README (which names Node, so it is run and not compiled here). What each package packs, and what the build adds to it, is checked on
// what was installed.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { built } from '../../../tests/support/built.ts';

const repo = fileURLToPath(new URL('../../..', import.meta.url));
const PACKAGES = ['core', 'linux', 'node-api'] as const;
// pnpm adds package.json, README.md and LICENSE; every other file is in dist/, the one entry of "files": what the compiler writes for a TypeScript source of src/
// (X.js and X.d.ts), a file of src/ that is JavaScript or hand-written declarations as it is, and what the build writes.
const ALWAYS = ['LICENSE', 'README.md', 'package.json'];
const BUILT: Record<(typeof PACKAGES)[number], string[]> = {
  core: ['dist/armuser_core.wasm', 'dist/version.js'],
  linux: ['dist/armuser_ffi_musl.elf', 'dist/armuser_linux.wasm', 'dist/fingerprint.js', 'dist/version.js'],
  'node-api': ['dist/armuser_ffi_musl.elf.bin', 'dist/ld-musl-aarch64.so.1.COPYRIGHT', 'dist/ld-musl-aarch64.so.1.bin', 'dist/libnode_api.so', 'dist/libnode_api.so.bin'],
};
const manifest = (name: string): { version: string; dependencies?: Record<string, string> } => JSON.parse(fs.readFileSync(path.join(repo, 'packages', name, 'package.json'), 'utf8'));
const listing = (dir: string): string[] => fs.readdirSync(dir, { recursive: true, encoding: 'utf8', withFileTypes: true }).filter((e) => e.isFile()).map((e) => path.relative(dir, path.join(e.parentPath, e.name)).split(path.sep).join('/')).sort();
const compiled = (name: string): string[] => listing(path.join(repo, 'packages', name, 'src')).flatMap((f) => {
  if (f.endsWith('.d.ts') || f.endsWith('.js')) return [`dist/${f}`];
  return f.endsWith('.ts') ? [`dist/${f.slice(0, -3)}.js`, `dist/${f.slice(0, -3)}.d.ts`] : [];
});
/** The first run of lines of a README that is indented by a tab and begins with the import of node:fs, without the tab. */
function readmeCode(name: string): string {
  const lines = fs.readFileSync(path.join(consumer, 'node_modules/@armuser', name, 'README.md'), 'utf8').split('\n');
  const first = lines.indexOf('\timport fs from \'node:fs\';');
  expect(first, `the README of @armuser/${name} has the code`).toBeGreaterThan(-1);
  const code: string[] = [];
  for (let i = first; lines[i]?.startsWith('\t'); i++) code.push(lines[i].slice(1));
  return code.join('\n');
}
// The environment of the runner without ARMUSER_MODULE, so that the command and the code run the module the packages ship.
const { ARMUSER_MODULE: _inherited, ...env } = process.env;
const run = (file: string, args: string[]): string => execFileSync(file, args, { cwd: consumer, env, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });

const work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-packed-'));
const consumer = path.join(work, 'consumer');
// The release publishes these files: the test packs them once, here, and the release job copies them from here.
const packed = path.join(repo, 'build/wasm32/packed-tarballs');
const tarballs: Record<string, string> = {};

beforeAll(() => {
  fs.rmSync(packed, { recursive: true, force: true });
  for (const name of PACKAGES) tarballs[name] = (JSON.parse(execFileSync('pnpm', ['pack', '--json', '--pack-destination', packed], { cwd: path.join(repo, 'packages', name), encoding: 'utf8' })) as { filename: string }).filename;
  fs.mkdirSync(consumer);
  fs.writeFileSync(path.join(consumer, 'package.json'), JSON.stringify({ private: true, type: 'module', dependencies: Object.fromEntries(PACKAGES.map((name) => [`@armuser/${name}`, `file:${tarballs[name]}`])) }));
  fs.copyFileSync(new URL('./packed/consumer.ts', import.meta.url), path.join(consumer, 'consumer.ts'));
  // Nothing is fetched: the three tarballs hold every package that one of them names.
  execFileSync('npm', ['install', '--offline', '--ignore-scripts', '--no-audit', '--no-fund', '--cache', path.join(work, 'npm-cache')], { cwd: consumer, stdio: 'pipe' });
  // The code of each README, as the installed package carries it, with a line that prints what it made.
  const argon2 = createRequire(import.meta.url).resolve('@node-rs/argon2-linux-arm64-musl');
  fs.copyFileSync(argon2, path.join(consumer, 'argon2.linux-arm64-musl.node'));
  fs.mkdirSync(path.join(consumer, 'DIR'));
  fs.copyFileSync(built('threads'), path.join(consumer, 'program'));
  fs.writeFileSync(path.join(consumer, 'readme_core.ts'), `${readmeCode('core')}\nconsole.log(JSON.stringify([ev, String(cpu.state.x(0))]));\n`);
  fs.writeFileSync(path.join(consumer, 'readme_linux.ts'), `${readmeCode('linux')}\nconsole.log(JSON.stringify(r));\n`);
  fs.writeFileSync(path.join(consumer, 'readme_node_api.ts'), `${readmeCode('node-api')}\nconsole.log(argon2.hashSync('x', { memoryCost: 1024, timeCost: 2, parallelism: 1, salt: new Uint8Array(16) }));\n`);
}, 300000);
afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

describe.each(PACKAGES)('@armuser/%s as installed from its tarball', (name) => {
  const { version, dependencies } = manifest(name);

  test('is the tarball of the version of the repository, with the files its sources and the build give', () => {
    const installed = path.join(consumer, 'node_modules/@armuser', name);
    expect(path.basename(tarballs[name])).toBe(`armuser-${name}-${version}.tgz`);
    expect(listing(installed)).toEqual([...ALWAYS, ...BUILT[name], ...compiled(name)].sort());
    expect(fs.readFileSync(path.join(installed, 'LICENSE'), 'utf8')).toBe(fs.readFileSync(path.join(repo, 'LICENSE'), 'utf8'));
  });

  // The sources say "workspace:^": the version is written once, in the "version" of each package, and pnpm pack writes it into the tarball.
  test('names the package it depends on by the version of the repository', () => {
    const packed = JSON.parse(fs.readFileSync(path.join(consumer, 'node_modules/@armuser', name, 'package.json'), 'utf8')) as { version: string; dependencies?: Record<string, string> };
    expect([packed.version, packed.dependencies]).toEqual([version, dependencies && Object.fromEntries(Object.keys(dependencies).map((d) => [d, `^${version}`]))]);
  });
});

describe('the project of the consumer', () => {
  test.each([['node16', 'node16'], ['esnext', 'bundler']])('compiles under module %s and moduleResolution %s', { timeout: 120000 }, (module, moduleResolution) => {
    const config = path.join(consumer, `tsconfig.${moduleResolution}.json`);
    fs.writeFileSync(config, JSON.stringify({ compilerOptions: { target: 'es2022', module, moduleResolution, lib: ['es2022', 'dom'], types: [], strict: true, noEmit: true, skipLibCheck: false }, files: ['consumer.ts'] }));
    let output = '';
    try {
      run(path.join(repo, 'node_modules/.bin/tsc'), ['-p', config]);
    } catch (e) {
      output = String((e as { stdout: unknown }).stdout);
    }
    expect(output).toBe('');
  });

  test('runs a static guest with the command of the README', { timeout: 120000 }, () => {
    expect(run('npx', ['--no-install', '@armuser/linux', '--root', 'DIR', './program']).split('\n')[0]).toBe('counter 80000 ids 1 2 3 4');
  });

  test.each([
    ['readme_core.ts', /^\[\{"kind":"syscall","imm":291\},"13"\]$/],
    ['readme_linux.ts', /^\{"kind":"exit","code":0\}$/],
    ['readme_node_api.ts', /^\$argon2id\$v=19\$m=1024,t=2,p=1\$/],
  ])('runs the code of the README in %s', { timeout: 120000 }, (file, expected) => {
    expect(run(process.execPath, [file]).trimEnd().split('\n').at(-1)).toMatch(expected);
  });
});
