// Builds the test add-ons of Node's own tests (test/js-native-api and test/node-api of the pinned Node source) for AArch64 Linux with musl:
// node build_node_tests.ts OUT LLVM_BIN, with OUT = build/guests/node-api-tests. By the clang and lld of Emscripten's LLVM, against the pinned Alpine musl headers and the Node-API headers
// of the pinned release: what binding.gyp says (the targets, their sources and defines), and no more: a target with "conditions" is refused. C++ is built with the
// pinned libstdc++ headers. A target the compiler refuses is reported with its first error and is not faked.
// Compiling is the driver's own work: --sysroot finds the musl headers. The Alpine packages hold no GCC installation (no crtbegin.o, no libgcc.a), so clang does not
// find the libstdc++ headers by itself, and the link names the start files and the shared libraries: that is lld with -flavor gnu.
//
// It writes SUITE/NAME/TARGET.node for each upstream add-on that was built, libuv_threads.so for the thread functions that some call, and addon.node for entry.test.ts.
// unbuilt.json lists the upstream targets that did not build, each with its reason.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { CXX_PACKAGES, NODE_SOURCE, NODE_SOURCE_DIR, pinned } from '../../../../tests/support/pinned.ts';
import { unpackPackages } from '../sysroot.ts';

const SUITES = ['js-native-api', 'node-api'];
interface Target { target_name: string; sources: string[]; defines?: string[]; conditions?: unknown }

// binding.gyp is a Python literal with comments and trailing commas: JSON after those are taken out.
function readGyp(file: string): Target[] {
  const text = fs.readFileSync(file, 'utf8').split('\n').map((l) => l.replace(/(^|\s)#.*$/, '')).join('\n').replace(/'/g, '"').replace(/,(\s*[\]}])/g, '$1');
  const gyp = JSON.parse(text);
  if (gyp.conditions) throw new Error(`${file}: conditions are not read`);
  return gyp.targets;
}

const errorOf = (e: unknown): string => {
  const { stderr, message } = e as { stderr?: unknown; message?: unknown };
  const text = String(stderr || message);
  return text.split('\n').find((l) => /error|undefined/.test(l)) ?? text.split('\n')[0];
};

interface Directory { dir: string; llvmBin: string; sysroot: string; headers: string; includes: string[]; out: string }

// Builds every target of the test directory `dir` into `out`. Returns the name of each target with the error that stopped it, if one did.
function buildDirectory({ dir, llvmBin, sysroot, headers, includes, out }: Directory): { name: string; error?: string }[] {
  fs.mkdirSync(out, { recursive: true });
  const results = [];
  const cxxInclude = path.join(sysroot, 'usr/include/c++', fs.readdirSync(path.join(sysroot, 'usr/include/c++'))[0]);   // the one version directory of libstdc++-dev
  for (const target of readGyp(path.join(dir, 'binding.gyp'))) {
    const objects = [];
    try {
      if (target.conditions) throw new Error('error: the target has conditions, which are not read');
      for (const source of target.sources.filter((s) => /\.(c|cc|cpp)$/.test(s))) {
        const cxx = !source.endsWith('.c'), object = path.join(out, `${target.target_name}-${path.basename(source)}.o`);
        const args = ['--target=aarch64-linux-musl', cxx ? '-x' : '-xc', ...(cxx ? ['c++', '-std=c++17', '-fno-exceptions', '-fno-rtti'] : []), '-fPIC', '-O1', '-w', `--sysroot=${sysroot}`,
          ...(cxx ? ['-isystem', cxxInclude, '-isystem', path.join(cxxInclude, 'aarch64-alpine-linux-musl')] : []),
          '-I', headers, ...includes.flatMap((i) => ['-I', i]), '-I', dir,
          '-DNODE_GYP_MODULE_NAME=' + target.target_name, '-DBUILDING_NODE_EXTENSION', '-D_LARGEFILE_SOURCE', '-D_FILE_OFFSET_BITS=64',
          ...(target.defines ?? []).map((d) => `-D${d}`), '-c', path.join(dir, source), '-o', object];
        execFileSync(path.join(llvmBin, 'clang'), args, { stdio: ['ignore', 'ignore', 'pipe'], encoding: 'utf8' });
        objects.push(object);
      }
      const needsCxx = target.sources.some((s) => !s.endsWith('.c') && /\.(cc|cpp)$/.test(s));
      execFileSync(path.join(llvmBin, 'lld'), ['-flavor', 'gnu', '-shared', '--build-id=none', '-soname', `${target.target_name}.node`, '-o', path.join(out, `${target.target_name}.node`), ...objects,
        ...(needsCxx ? [path.join(sysroot, 'usr/lib/libstdc++.so.6'), path.join(sysroot, 'usr/lib/libgcc_s.so.1')] : [])], { stdio: ['ignore', 'ignore', 'pipe'], encoding: 'utf8' });
      results.push({ name: target.target_name });
    } catch (e) {
      results.push({ name: target.target_name, error: errorOf(e) });
    }
  }
  return results;
}

// The names llvm-nm lists for a file (-j: names only).
const symbols = (llvmBin: string, ...args: string[]): string[] => execFileSync(path.join(llvmBin, 'llvm-nm'), ['-j', ...args], { encoding: 'utf8' }).split('\n').filter(Boolean);

const [out, llvmBin] = process.argv.slice(2);
if (!out || !llvmBin) throw new Error('usage: node build_node_tests.ts OUT LLVM_BIN');
const work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-node-tests-'));
try {
  const src = path.join(work, 'src'), sysroot = path.join(work, 'sysroot'), headers = path.join(src, 'src');
  fs.mkdirSync(src);
  execFileSync('tar', ['-xzf', pinned(NODE_SOURCE), '-C', src, '--strip-components=1', ...[...SUITES.map((s) => `test/${s}`), 'deps/uv/include', 'src/js_native_api.h', 'src/js_native_api_types.h', 'src/node_api.h', 'src/node_api_types.h'].map((d) => `${NODE_SOURCE_DIR}/${d}`)], { stdio: 'ignore' });
  unpackPackages(sysroot, CXX_PACKAGES);
  fs.rmSync(out, { recursive: true, force: true });
  fs.mkdirSync(out, { recursive: true });
  const addonObject = path.join(work, 'addon.o');
  execFileSync(path.join(llvmBin, 'clang'), ['--target=aarch64-linux-musl', '-fPIC', '-O2', '-Wall', '-Wextra', '-Werror', `--sysroot=${sysroot}`,
    '-I', headers, '-c', fileURLToPath(new URL('addon.c', import.meta.url)), '-o', addonObject]);
  execFileSync(path.join(llvmBin, 'lld'), ['-flavor', 'gnu', '-shared', '--build-id=none', '-soname', 'addon.node', '-o', path.join(out, 'addon.node'), addonObject]);
  const shim = path.join(work, 'uv_threads');
  execFileSync(path.join(llvmBin, 'clang'), ['--target=aarch64-linux-musl', '-fPIC', '-O1', '-Wall', '-Wextra', '-Werror', `--sysroot=${sysroot}`,
    '-c', fileURLToPath(new URL('uv_threads.c', import.meta.url)), '-o', `${shim}.o`]);
  execFileSync(path.join(llvmBin, 'lld'), ['-flavor', 'gnu', '-shared', '--build-id=none', '-soname', 'libuv_threads.so', '-o', path.join(out, 'libuv_threads.so'), `${shim}.o`]);
  const provided = new Set(symbols(llvmBin, '--defined-only', '--extern-only', path.join(out, 'libuv_threads.so')));
  const unbuilt: Record<string, string> = {};
  for (const suite of SUITES) {
    for (const name of fs.readdirSync(path.join(src, 'test', suite)).sort()) {
      const dir = path.join(src, 'test', suite, name);
      if (!fs.existsSync(path.join(dir, 'binding.gyp'))) continue;
      const into = path.join(out, suite, name), built = path.join(work, 'objects', suite, name);
      for (const t of buildDirectory({ dir, llvmBin, sysroot, headers, includes: [path.join(src, 'deps/uv/include')], out: built })) {
        const file = path.join(built, `${t.name}.node`);
        // An add-on that needs a libuv function the thread library does not have is not built: it would not load.
        const wanted = t.error ? [] : symbols(llvmBin, '-u', file).filter((s) => s.startsWith('uv_') && !provided.has(s));
        const error = t.error ?? (wanted.length ? `needs ${wanted.join(', ')} of libuv` : undefined);
        if (error) { unbuilt[`${suite}/${name}/${t.name}`] = error; continue; }
        fs.mkdirSync(into, { recursive: true });
        fs.copyFileSync(file, path.join(into, `${t.name}.node`));
      }
    }
  }
  fs.writeFileSync(path.join(out, 'unbuilt.json'), `${JSON.stringify(unbuilt, null, 2)}\n`);
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
