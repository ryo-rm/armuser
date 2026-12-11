// The three packages as a consumer outside this workspace gets them: `pnpm pack` writes the tarballs, a new directory with a package.json of its own installs them
// by their file names, and the project there is compiled under node16 and under bundler with the strict settings of a consumer (no skipLibCheck, no ambient types,
// the DOM library), and run on Node: the command through npx, and the code of each README (which names Node, so it is run and not compiled here). What each package packs, and what the build adds to it, is checked on
// what was installed. ARMUSER_COMPILED_MODULES=OFF (CMake, cmake/tests.cmake, for a build without ARMUSER_COMPILED_MODULES) is a build whose packages lack the
// modules with compiled code; with any other value, or none, they ship them (cmake/compiled_modules.cmake), and the modules installed run against the interpreter.
import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { built } from '../../../tests/support/built.ts';

const repo = fileURLToPath(new URL('../../..', import.meta.url));
const PACKAGES = ['core', 'linux', 'node-api'] as const;
// pnpm adds package.json, README.md and LICENSE; every other file is in dist/, the one entry of "files": what the compiler writes for a TypeScript source of src/
// (X.js and X.d.ts), a file of src/ that is JavaScript or hand-written declarations as it is, and what the build writes.
const ALWAYS = ['LICENSE', 'README.md', 'package.json'];
const COMPILED = process.env.ARMUSER_COMPILED_MODULES !== 'OFF';
const compiledFiles = (name: string): string[] => COMPILED ? [`dist/armuser_${name}_aot.wasm`, `dist/armuser_${name}_jit.wasm`] : [];
const BUILT: Record<(typeof PACKAGES)[number], string[]> = {
  core: ['dist/armuser_core.wasm', ...compiledFiles('core'), 'dist/version.js'],
  linux: ['dist/armuser_ffi_musl.elf', 'dist/armuser_linux.wasm', 'dist/armuser_linux_threads.wasm', ...compiledFiles('linux'), 'dist/fingerprint.js', 'dist/version.js'],
  'node-api': ['dist/armuser_ffi_musl.elf.bin', 'dist/ld-musl-aarch64.so.1.COPYRIGHT', 'dist/ld-musl-aarch64.so.1.bin', 'dist/libnode_api.so', 'dist/libnode_api.so.bin'],
};
const manifest = (name: string): { version: string; dependencies?: Record<string, string> } => JSON.parse(fs.readFileSync(path.join(repo, 'packages', name, 'package.json'), 'utf8'));
const listing = (dir: string): string[] => fs.readdirSync(dir, { recursive: true, encoding: 'utf8', withFileTypes: true }).filter((e) => e.isFile()).map((e) => path.relative(dir, path.join(e.parentPath, e.name)).split(path.sep).join('/')).sort();
const compiled = (name: string): string[] => listing(path.join(repo, 'packages', name, 'src')).flatMap((f) => {
  if (f.endsWith('.d.ts') || f.endsWith('.js')) return [`dist/${f}`];
  return f.endsWith('.ts') ? [`dist/${f.slice(0, -3)}.js`, `dist/${f.slice(0, -3)}.d.ts`] : [];
});
/** The lines of the fenced block of a README that begins with the import of node:fs. */
function readmeCode(name: string): string {
  const lines = fs.readFileSync(path.join(consumer, 'node_modules/@armuser', name, 'README.md'), 'utf8').split('\n');
  const first = lines.indexOf('import fs from \'node:fs\';');
  expect(first, `the README of @armuser/${name} has the code`).toBeGreaterThan(-1);
  const code: string[] = [];
  for (let i = first; lines[i] !== undefined && lines[i] !== '```'; i++) code.push(lines[i]);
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
  fs.copyFileSync(new URL('./packed/compiled_core.ts', import.meta.url), path.join(consumer, 'compiled_core.ts'));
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

// The modules with compiled code, by the specifiers a consumer writes, against the interpreter of the default module of the same package.
describe.runIf(COMPILED)('the modules with compiled code as installed', () => {
  type Stats = { pagesCompiled: number; aotMatches: number; aotMismatches: number };
  test('@armuser/core: the compiler gives the interpreter\'s state, and its pages, packed by packAot, run on the installer alone', { timeout: 120000 }, () => {
    const r = JSON.parse(run(process.execPath, ['compiled_core.ts']).trimEnd().split('\n').at(-1) as string) as Record<'interp' | 'jit' | 'aot', { event: unknown; x0: string; state: string; stats: Stats | null }> & { pages: number; bundles: number };
    expect(r.interp.event).toEqual({ kind: 'syscall', imm: 0 });
    expect(r.interp.x0).toBe('500500');
    expect([r.jit.event, r.jit.state], 'the compiler').toEqual([r.interp.event, r.interp.state]);
    expect([r.aot.event, r.aot.state], 'the installer').toEqual([r.interp.event, r.interp.state]);
    expect(r.jit.stats?.pagesCompiled, 'pages were compiled').toBeGreaterThan(0);
    expect(r.pages, 'pages were recorded').toBeGreaterThan(0);
    expect(r.bundles, 'packed into one bundle').toBe(1);
    expect(r.aot.stats?.aotMatches, 'installed code ran').toBeGreaterThan(0);
    expect(r.aot.stats?.aotMismatches, 'every installed page matched').toBe(0);
  });

  // The files of the label jit's modules built with wasm-float (cmake/compiled_modules.cmake), which the comparisons of that label ran on: in the directory
  // ARMUSER_JIT_DIR names (CTest and the release workflow give the one of the build that filled dist), never one this test guesses.
  test.each(['core', 'linux'])('@armuser/%s ships the modules built with wasm-float', (name) => {
    const jitDir = process.env.ARMUSER_JIT_DIR;
    expect(jitDir, 'ARMUSER_JIT_DIR names the directory of the modules of the build that packed these files').toBeTruthy();
    for (const base of ['jit', 'aot']) {
      const shipped = fs.readFileSync(path.join(consumer, 'node_modules/@armuser', name, `dist/armuser_${name}_${base}.wasm`));
      expect(shipped.equals(fs.readFileSync(path.join(jitDir as string, `armuser_${name}_${base}_float.wasm`))), `armuser_${name}_${base}.wasm`).toBe(true);
    }
  });

  // dist/fingerprint.js stands for the bytes of the modules of @armuser/linux, for a worker that is given them compiled.
  test('@armuser/linux exports the fingerprints of the files it ships', async () => {
    const dist = path.join(consumer, 'node_modules/@armuser/linux/dist');
    const names = await import(pathToFileURL(path.join(dist, 'fingerprint.js')).href) as Record<string, string>;
    const sha = (file: string): string => createHash('sha256').update(fs.readFileSync(path.join(dist, file))).digest('hex');
    expect(names.moduleFingerprint).toBe(sha('armuser_linux.wasm'));
    expect(names.threadsModuleFingerprint).toBe(sha('armuser_linux_threads.wasm'));
    expect(names.jitModuleFingerprint).toBe(sha('armuser_linux_jit.wasm'));
    expect(names.aotModuleFingerprint).toBe(sha('armuser_linux_aot.wasm'));
  });

  // The command with --module FILE, the file of the export, as a consumer finds it with import.meta.resolve.
  const resolved = (specifier: string): string => fileURLToPath(execFileSync(process.execPath, ['--input-type=module', '-e', `console.log(import.meta.resolve(${JSON.stringify(specifier)}))`], { cwd: consumer, env, encoding: 'utf8' }).trim());
  const command = (args: string[]): { out: string; stats: Stats } => {
    const r = spawnSync('npx', ['--no-install', '@armuser/linux', ...args, '--jit-stats', '--root', 'DIR', './program'], { cwd: consumer, env, encoding: 'utf8' });
    expect(r.status, r.stderr).toBe(0);
    return { out: r.stdout, stats: JSON.parse(r.stderr.trimEnd().split('\n').at(-1) as string) as Stats };
  };
  test('@armuser/linux: the command runs the program on the compiler and on the installer alone, with the output of the interpreter', { timeout: 240000 }, () => {
    const interp = run('npx', ['--no-install', '@armuser/linux', '--root', 'DIR', './program']);
    const record = path.join(consumer, 'program.aot.wasm');
    const jit = command(['--module', resolved('@armuser/linux/armuser_linux_jit.wasm'), '--jit', '0', '--aot-record', record]);
    expect(jit.out, 'the compiler').toBe(interp);
    expect(jit.stats.pagesCompiled, 'pages were compiled').toBeGreaterThan(0);
    const aot = command(['--module', resolved('@armuser/linux/armuser_linux_aot.wasm'), '--aot', record]);
    expect(aot.out, 'the installer').toBe(interp);
    expect(aot.stats.aotMatches, 'installed code ran').toBeGreaterThan(0);
    expect(aot.stats.pagesCompiled, 'the installer compiles nothing').toBe(0);
  });
});
