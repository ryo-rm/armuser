import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { inject, describe, expect } from 'vitest';
import { PACKAGES, packedTest } from './fixtures.ts';

const repo = fileURLToPath(new URL('../../..', import.meta.url));
const manifest = (name: string): { version: string; dependencies?: Record<string, string> } => JSON.parse(fs.readFileSync(path.join(repo, 'packages', name, 'package.json'), 'utf8'));
const test = packedTest.extend('run', ({ runChild, consumer }) => async (file: string, args: string[], allowFailure = false) =>
  runChild(file, args, { cwd: consumer, env: { ARMUSER_MODULE: undefined }, allowFailure }));

describe.each(PACKAGES)('@armuser/%s as installed from its tarball', (name) => {
  const { version, dependencies } = manifest(name);

  test('is the tarball of the version of the repository, with the repository license and third-party notices', ({ consumer, tarballs }) => {
    const installed = path.join(consumer, 'node_modules/@armuser', name);
    expect(path.basename(tarballs[name])).toBe(`armuser-${name}-${version}.tgz`);
    for (const file of ['LICENSE', 'THIRD-PARTY-NOTICES']) {
      expect(fs.readFileSync(path.join(installed, file), 'utf8')).toBe(fs.readFileSync(path.join(repo, file), 'utf8'));
    }
  });

  // The sources say "workspace:^": the version is written once, in the "version" of each package, and pnpm pack writes it into the tarball.
  test('names the package it depends on by the version of the repository', ({ consumer }) => {
    const packed = JSON.parse(fs.readFileSync(path.join(consumer, 'node_modules/@armuser', name, 'package.json'), 'utf8')) as { version: string; dependencies?: Record<string, string> };
    expect([packed.version, packed.dependencies]).toEqual([version, dependencies && Object.fromEntries(Object.keys(dependencies).map((d) => [d, `^${version}`]))]);
  });
});

describe('the project of the consumer', () => {
  test.for([['node16', 'node16'], ['esnext', 'bundler']])('compiles under module %s and moduleResolution %s', { timeout: 120000 }, async ([module, moduleResolution], { consumer, run }) => {
    const config = path.join(consumer, `tsconfig.${moduleResolution}.json`);
    fs.writeFileSync(config, JSON.stringify({ compilerOptions: { target: 'es2022', module, moduleResolution, lib: ['es2022', 'dom'], types: [], strict: true, noEmit: true, skipLibCheck: false }, files: ['consumer.ts'] }));
    const { stdout: output } = await run(path.join(repo, 'node_modules/.bin/tsc'), ['-p', config]);
    expect(output).toBe('');
  });

  test('runs a static guest with the installed armuser command', { timeout: 120000 }, async ({ run }) => {
    expect((await run('npx', ['--no-install', '@armuser/linux', '--root', 'DIR', './program'])).stdout.split('\n')[0]).toBe('counter 80000 ids 1 2 3 4');
  });
});

// The modules with compiled code, by the specifiers a consumer writes, against the interpreter of the default module of the same package.
describe.skipIf(!inject('compiled'))('the modules with compiled code as installed', () => {
  type Stats = { pagesCompiled: number; aotMatches: number; aotMismatches: number };
  test('@armuser/core: the compiler gives the interpreter\'s state, and its pages, packed by packAot, run on the installer alone', { timeout: 120000 }, async ({ run }) => {
    const r = JSON.parse((await run(process.execPath, ['compiled_core.ts'])).stdout.trimEnd().split('\n').at(-1) as string) as Record<'interp' | 'jit' | 'aot', { event: unknown; x0: string; state: string; stats: Stats | null }> & { pages: number; bundles: number };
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
  test.for(['core', 'linux'])('@armuser/%s ships the modules built with wasm-float', (name, { consumer, jitDir }) => {
    expect(jitDir, 'ARMUSER_JIT_DIR names the directory of the modules of the build that packed these files').toBeTruthy();
    for (const base of ['jit', 'aot']) {
      const shipped = fs.readFileSync(path.join(consumer, 'node_modules/@armuser', name, `dist/armuser_${name}_${base}.wasm`));
      expect(shipped.equals(fs.readFileSync(path.join(jitDir as string, `armuser_${name}_${base}_float.wasm`))), `armuser_${name}_${base}.wasm`).toBe(true);
    }
  });

  // dist/fingerprint.js stands for the bytes of the modules of @armuser/linux, for a worker that is given them compiled.
  test('@armuser/linux exports the fingerprints of the files it ships', async ({ consumer }) => {
    const dist = path.join(consumer, 'node_modules/@armuser/linux/dist');
    const names = await import(pathToFileURL(path.join(dist, 'fingerprint.js')).href) as Record<string, string>;
    const sha = (file: string): string => createHash('sha256').update(fs.readFileSync(path.join(dist, file))).digest('hex');
    expect(names.moduleFingerprint).toBe(sha('armuser_linux.wasm'));
    expect(names.threadsModuleFingerprint).toBe(sha('armuser_linux_threads.wasm'));
    expect(names.jitModuleFingerprint).toBe(sha('armuser_linux_jit.wasm'));
    expect(names.aotModuleFingerprint).toBe(sha('armuser_linux_aot.wasm'));
  });

  // The command with --module FILE, the file of the export, as a consumer finds it with import.meta.resolve.
  test('@armuser/linux: the command runs the program on the compiler and on the installer alone, with the output of the interpreter', { timeout: 240000 }, async ({ run, consumer }) => {
    const resolved = async (specifier: string) => fileURLToPath((await run(process.execPath,
      ['--input-type=module', '-e', `console.log(import.meta.resolve(${JSON.stringify(specifier)}))`])).stdout.trim());
    const command = async (args: string[]) => {
      const r = await run('npx', ['--no-install', '@armuser/linux', ...args, '--jit-stats', '--root', 'DIR', './program'], true);
      expect(r.status, r.stderr).toBe(0);
      return { out: r.stdout, stats: JSON.parse(r.stderr.trimEnd().split('\n').at(-1) as string) as Stats };
    };
    const interp = (await run('npx', ['--no-install', '@armuser/linux', '--root', 'DIR', './program'])).stdout;
    const record = path.join(consumer, 'program.aot.wasm');
    const jit = await command(['--module', await resolved('@armuser/linux/armuser_linux_jit.wasm'), '--jit', '0', '--aot-record', record]);
    expect(jit.out, 'the compiler').toBe(interp);
    expect(jit.stats.pagesCompiled, 'pages were compiled').toBeGreaterThan(0);
    const aot = await command(['--module', await resolved('@armuser/linux/armuser_linux_aot.wasm'), '--aot', record]);
    expect(aot.out, 'the installer').toBe(interp);
    expect(aot.stats.aotMatches, 'installed code ran').toBeGreaterThan(0);
    expect(aot.stats.pagesCompiled, 'the installer compiles nothing').toBe(0);
  });
});
