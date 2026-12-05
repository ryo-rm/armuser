// @armuser/node-api against Node's own test add-ons: the test directories of test/js-native-api and test/node-api of the pinned Node release, their add-ons built for AArch64
// Linux with musl (guests/build_node_tests.ts writes them to build/guests/node-api-tests, which the CTest entry `node_api_tests_build` runs before `turbo_test`), and each test's JavaScript run unchanged
// on Node, with require() of a `.node` file loading the file into a guest through the entry (node_tests_preload.ts). A test file passes on status 0 unless Node's test harness reports a skip.
// The table below is the expectation for every test file: it passes, or it fails and the limit that explains it names the reason, or its add-on is not built.
// A failing file ends its process with status 7 (an exception no handler took), or, listed in HANGS, does not end it: the harness kills it.
import { execFile, execFileSync, spawn } from 'node:child_process';
import { once } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { text } from 'node:stream/consumers';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { afterAll, describe, expect, test, type TestContext } from 'vitest';
import { built } from '../../../tests/support/built.ts';
import { CXX_PACKAGES, NODE_SOURCE, NODE_SOURCE_DIR, pinned } from '../../../tests/support/pinned.ts';
import { muslRoot, unpackPackages } from './sysroot.ts';

const run = promisify(execFile);
const SUITES = ['js-native-api', 'node-api'];
const TIMEOUT = 90000, HANG_TIMEOUT = 30000;   // milliseconds a process may run: any, and one that is expected not to end
const SEA_TEST = 'node-api/test_sea_addon/test.js';
const HELLO_TEST = 'node-api/1_hello_world/test.js';

// What cannot be as in Node, by design (each is stated with the entry's limits in packages/node-api/src/node-api.ts).
const LIMIT: Record<string, string> = {
  gc: 'a finalizer runs after the runtime collected the object and told, not synchronously inside global.gc()',
  externalString: 'a JavaScript string cannot be backed by guest memory: external strings are copied (copied = true, finalizer at once), the test requires copied = false',
  abort: 'napi_fatal_error ends the guest and throws NodeApiFatalError: the test requires the process to abort, which is the embedder\'s to do (the harness does it for the others)',
  asyncHooks: 'no async_hooks: async resources, async contexts and the tick queue of napi_make_callback are not made',
  worker: 'a worker_threads Worker is another isolate of the embedder, and the preload that maps a .node file to a guest does not run in it',
  uncaught: 'the exception of a finalizer or of a callback of a thread-safe function goes to the embedder\'s hook (onUncaught), and Node\'s policy flags and the handlers of its process are not modelled',
  executeWaits: 'the `execute` of an async work runs inside a synchronous call of the guest, which must not wait: a uv_sleep or a wait for another thread in it ends the guest',
  tmpCopy: 'the test copies the add-on to a file of this machine and loads that, or asks for the URL of its own file: neither is in the guest\'s root',
  blocking: 'a thread-safe function call that blocks on a full queue: a guest thread cannot wait for JavaScript, which runs while no guest thread does',
};
// test file -> limit that explains why it fails.
const FAILS: Record<string, string> = {
  'js-native-api/6_object_wrap/test-basic-finalizer.js': 'gc',
  'js-native-api/test_finalizer/test.js': 'gc',
  'js-native-api/test_finalizer/test_fatal_finalize.js': 'abort',
  'js-native-api/test_string/test.js': 'externalString',
  [HELLO_TEST]: 'worker',
  'node-api/test_async/test-async-hooks.js': 'asyncHooks',
  'node-api/test_async/test-uncaught.js': 'executeWaits',
  'node-api/test_async/test.js': 'executeWaits',
  'node-api/test_async_context/test-gcable-callback.js': 'asyncHooks',
  'node-api/test_async_context/test.js': 'asyncHooks',
  'node-api/test_buffer/test.js': 'gc',
  'node-api/test_fatal/test_threads.js': 'abort',
  'node-api/test_fatal/test_threads_report.js': 'abort',
  'node-api/test_general/test.js': 'tmpCopy',
  'node-api/test_make_callback/test-async-hooks.js': 'asyncHooks',
  'node-api/test_make_callback_recurse/test.js': 'asyncHooks',
  'node-api/test_reference_by_node_api_version/test.js': 'gc',
  'node-api/test_threadsafe_function/test.js': 'blocking',
  'node-api/test_threadsafe_function/test_legacy_uncaught_exception.js': 'uncaught',
  'node-api/test_threadsafe_function/test_uncaught_exception.js': 'uncaught',
  'node-api/test_threadsafe_function/test_uncaught_exception_v9.js': 'uncaught',
  'node-api/test_threadsafe_function_abort/test.js': 'blocking',
  'node-api/test_threadsafe_function_shutdown/test-reentrant-release.js': 'worker',
  'node-api/test_uv_threadpool_size/test.js': 'executeWaits',
  'node-api/test_worker_buffer_callback/test-free-called.js': 'worker',
  'node-api/test_worker_buffer_callback/test.js': 'worker',
};
// The failing test files whose process does not end.
const HANGS = new Set([
  'node-api/test_fatal/test_threads.js',
  'node-api/test_fatal/test_threads_report.js',
  'node-api/test_threadsafe_function/test.js',
  'node-api/test_threadsafe_function/test_uncaught_exception.js',
  'node-api/test_threadsafe_function/test_uncaught_exception_v9.js',
]);
// The add-ons that are not built, with what is missing: libuv's event loop (uv_async, uv_check, uv_idle and uv_queue_work), which a guest does not have.
const UNBUILT = ['node-api/test_async_cleanup_hook/binding', 'node-api/test_callback_scope/binding', 'node-api/test_uv_loop/test_uv_loop'];

// The names llvm-nm lists for a file (-j: names only).
const symbols = (...args: string[]): string[] => execFileSync(path.join(built('llvm-bin'), 'llvm-nm'), ['-j', ...args], { encoding: 'utf8' }).split('\n').filter(Boolean);

// The tests of the pinned release, the root of the guests and the add-ons where Node's tests look for them. The tests are the rows, so this runs when the file is collected.
const work = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-node-tests-')));   // the real path: it is the one a test's own file name has
const src = path.join(work, 'src'), root = path.join(work, 'root'), sysroot = path.join(work, 'sysroot'), addons = built('node-api-tests');
const unbuilt: Record<string, string> = JSON.parse(fs.readFileSync(path.join(addons, 'unbuilt.json'), 'utf8'));
fs.mkdirSync(src);
execFileSync('tar', ['-xzf', pinned(NODE_SOURCE), '-C', src, '--strip-components=1', ...[...SUITES.map((s) => `test/${s}`), 'test/common', 'test/fixtures/sea/addon'].map((d) => `${NODE_SOURCE_DIR}/${d}`)], { stdio: 'ignore' });
// The library of the guest's root: the C library, libnode_api.so, what C++ add-ons name, and the thread functions of libuv that some test add-ons call.
unpackPackages(sysroot, CXX_PACKAGES);
muslRoot(root);
fs.mkdirSync(path.join(root, 'usr/lib'), { recursive: true });
fs.copyFileSync(new URL(import.meta.resolve('@armuser/node-api/libnode_api.so')), path.join(root, 'usr/lib/libnode_api.so'));
for (const name of ['libgcc_s.so.1', 'libstdc++.so.6']) fs.copyFileSync(path.join(sysroot, 'usr/lib', name), path.join(root, 'usr/lib', name));
fs.copyFileSync(path.join(addons, 'libuv_threads.so'), path.join(root, 'usr/lib/libuv_threads.so'));

interface Row { key: string; dir: string; file: string; unbuilt: string | undefined }
const rows: Row[] = [];
for (const suite of SUITES) {
  for (const name of fs.readdirSync(path.join(src, 'test', suite)).sort()) {
    const dir = path.join(src, 'test', suite, name);
    if (!fs.existsSync(path.join(dir, 'binding.gyp'))) continue;
    // The add-ons are where the test's own require() finds them, and in the guest's root at the same path: a module that asks its own file name gets the one Node would give.
    for (const target of fs.existsSync(path.join(addons, suite, name)) ? fs.readdirSync(path.join(addons, suite, name)) : []) {
      for (const out of [path.join(dir, 'build/Release'), path.join(root, dir, 'build/Release')]) {
        fs.mkdirSync(out, { recursive: true });
        fs.copyFileSync(path.join(addons, suite, name, target), path.join(out, target));
      }
    }
    const files = fs.readdirSync(dir).filter((f) => /^test.*\.js$/.test(f)).sort();
    // A file that a sibling requires is a helper, not a test.
    const required = new Set(files.flatMap((f) => [...fs.readFileSync(path.join(dir, f), 'utf8').matchAll(/require\('\.\/([\w.-]+?)(?:\.js)?'\)/g)].map((m) => `${m[1]}.js`)));
    const reason = Object.entries(unbuilt).find(([key]) => key.startsWith(`${suite}/${name}/`))?.[1];
    for (const file of files.filter((f) => !required.has(f))) rows.push({ key: `${suite}/${name}/${file}`, dir, file, unbuilt: reason });
  }
}
afterAll(() => { fs.rmSync(work, { recursive: true, force: true }); });

function skipIfReported(stdout: string, ctx: TestContext): void {
  const skip = /^1\.\.0 # Skipped: (.+)$/s.exec(stdout.trimEnd());
  if (skip) ctx.skip(skip[1]);
}

// Some hanging Node tests spawn a second Node. Give each test its own POSIX process group so the timeout reaps both.
async function runHanging(row: Row, env: NodeJS.ProcessEnv, ctx: TestContext) {
  const child = spawn(process.execPath, [row.file], { cwd: row.dir, env, detached: true, stdio: ['ignore', 'pipe', 'ignore'] });
  const signalFailure = Promise.withResolvers<never>();
  const timer = setTimeout(() => {
    if (!child.pid) return;
    try { process.kill(-child.pid, 'SIGKILL'); } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ESRCH') signalFailure.reject(error);
    }
  }, HANG_TIMEOUT);
  try {
    const closed = Promise.all([once(child, 'close'), text(child.stdout)] as const);
    const [[code, signal], stdout] = await Promise.race([closed, signalFailure.promise]);
    if (code === 0) skipIfReported(stdout, ctx);
    return { code: code ?? -1, signal };
  } catch (error) {
    if (child.pid && child.exitCode === null && child.signalCode === null) {
      child.stdout.destroy();
      child.unref();
      child.kill('SIGKILL');
    }
    throw error;
  } finally {
    clearTimeout(timer);
  }
}

// Runs a test file in its directory with the preload that maps a .node file to a guest: how its process ended.
async function runFile(row: Row, timeout: number, ctx: TestContext) {
  // Node's test/common/tmpdir uses TEST_SERIAL_ID to isolate files while concurrent rows run.
  const env = { ...process.env, TEST_SERIAL_ID: encodeURIComponent(row.key), NODE_API_ROOT: root, NODE_OPTIONS: `--expose-gc --import=${new URL('node_tests_preload.ts', import.meta.url).href}` };
  if (HANGS.has(row.key) && process.platform !== 'win32') return runHanging(row, env, ctx);
  // This fixture's eval Worker inherits execArgv but skips the ESM preload. Block native
  // loading so an AArch64 Linux host cannot silently execute the guest add-on itself.
  const args = row.key === HELLO_TEST ? ['--no-addons', row.file] : [row.file];
  return run(process.execPath, args, { cwd: row.dir, env, timeout, killSignal: 'SIGKILL', maxBuffer: 1 << 24 })
    .then(({ stdout }) => {
      skipIfReported(stdout, ctx);
      return { code: 0, signal: null };
    }, (e: { code?: number; signal?: string; stdout: string; stderr: string }) => {
      if (row.key === HELLO_TEST) {
        expect(e.stdout.trimEnd()).toBe('binding.hello() = world');
        expect(e.stderr).toContain("code: 'ERR_DLOPEN_DISABLED'");
        expect(e.stderr).toMatch(/\bat \[worker eval\]:\d+/);
      }
      // The standalone executable loads hello.node from sea.js through its own native loader.
      // It can run on a compatible host. On other hosts only its dlopen failure is an expected limit.
      if (row.key === SEA_TEST && e.code === 7 && e.stderr.includes("code: 'ERR_DLOPEN_FAILED'") && /\bat sea\.js:\d+/.test(e.stderr)) {
        ctx.skip('The standalone executable cannot load the AArch64 musl add-on with its native loader.');
      }
      return { code: e.code ?? -1, signal: e.signal ?? null };
    });
}

const failing = rows.filter((r) => r.key in FAILS), passing = rows.filter((r) => !(r.key in FAILS) && !r.unbuilt);

describe('the table of Node\'s own tests', () => {
  test('names only test files that exist', () => {
    expect([...Object.keys(FAILS), ...HANGS].filter((key) => !rows.some((r) => r.key === key))).toEqual([]);
  });

  test('gives each failing test file a limit that is described', () => {
    expect(Object.entries(FAILS).filter(([, limit]) => !(limit in LIMIT))).toEqual([]);
  });

  test('lists as hanging only test files that fail', () => {
    expect([...HANGS].filter((key) => !(key in FAILS))).toEqual([]);
  });

  test('has no add-on that is not built but those that need the event loop of libuv', () => {
    expect(Object.keys(unbuilt)).toEqual(UNBUILT);
  });
});

describe('a test file of Node\'s own tests', () => {
  test.concurrent.for(passing)('$key passes', { timeout: 120000 }, async (row, ctx) => {
    expect(await runFile(row, TIMEOUT, ctx)).toEqual({ code: 0, signal: null });
  });

  // A failing file that ends: its process dies of the exception no handler took (status 7, which the preload's handler rethrows).
  test.concurrent.for(failing.filter((r) => !HANGS.has(r.key)))('$key ends with an uncaught exception', { timeout: 120000 }, async (row, ctx) => {
    expect(await runFile(row, TIMEOUT, ctx)).toEqual({ code: 7, signal: null });
  });

  // A failing file that does not end: the harness kills it.
  test.concurrent.for(failing.filter((r) => HANGS.has(r.key)))('$key does not end and is killed', { timeout: 120000 }, async (row, ctx) => {
    expect(await runFile(row, HANG_TIMEOUT, ctx)).toEqual({ code: -1, signal: 'SIGKILL' });
  });

  test.skip.each(rows.filter((r) => r.unbuilt).map((r) => [r.key, r.unbuilt] as const))('%s is not built: %s', () => {});
});

describe('libnode_api.so', () => {
  const library = fileURLToPath(import.meta.resolve('@armuser/node-api/libnode_api.so'));
  const exported = new Set(symbols('--defined-only', '--extern-only', library));
  const calls = (addon: string) => symbols('-u', addon).filter((s) => /^(napi|node_api)_/.test(s));
  const addonFiles = SUITES.flatMap((suite) => fs.readdirSync(path.join(addons, suite)).flatMap((name) => fs.readdirSync(path.join(addons, suite, name)).map((file) => path.join(suite, name, file))));

  test('exports every Node-API function of the headers of the pinned release', () => {
    // The functions the library source declares, which tools/gen_node_api.ts wrote from those headers.
    const source = fs.readFileSync(new URL('../src/node-api/node_api.S', import.meta.url), 'utf8');
    const declared = [...source.matchAll(/^\.globl ((?:napi|node_api)_\w+)$/gm)].map((m) => m[1]);
    expect(declared.length).toBeGreaterThanOrEqual(160);
    expect(declared.filter((f) => !exported.has(f))).toEqual([]);
  });

  test.each(addonFiles)('is called by %s with exported functions only', (file) => {
    expect(calls(path.join(addons, file)).filter((f) => !exported.has(f))).toEqual([]);
  });
});
