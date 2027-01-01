// @armuser/node-api against Node's own test add-ons: the test directories of test/js-native-api and test/node-api of the pinned Node release, their add-ons built for AArch64
// Linux with musl (guests/build_node_tests.ts writes them to build/guests/node-api-tests, which the CTest entry `node_api_tests_build` runs before `turbo_test`), and each test's JavaScript run unchanged
// on Node, with require() of a `.node` file loading the file into a guest through the entry (node_tests_preload.ts). A test file passes on status 0 unless Node's test harness reports a skip.
// The table below is the expectation for every test file: it passes, or it fails and the limit that explains it names the reason, or its add-on is not built.
// A failing file ends its process with status 7 (an exception no handler took), or, listed in HANGS, does not end it: the harness kills it.
import path from 'node:path';
import { inject, describe, expect, type TestContext } from 'vitest';
import { nodeSuiteTest as test } from './fixtures.ts';
import { built } from '../../../tests/support/pinned.ts';
import type { RunChild } from '../../../tests/support/child.ts';
import type { Row } from './node_suite_setup.ts';

const HANG_TIMEOUT = 30000;
const SEA_TEST = 'node-api/test_sea_addon/test.js';
const HELLO_TEST = 'node-api/1_hello_world/test.js';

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

// The tests of the pinned release, the root of the guests and the add-ons where Node's tests look for them. The tests are the rows, so this runs when the file is collected.
const { root, rows, addonFiles } = inject('nodeSuite');
const addons = built('node-api-tests');

function skipIfReported(stdout: string, skip: TestContext['skip']): void {
  const reported = /^1\.\.0 # Skipped: (.+)$/s.exec(stdout.trimEnd());
  if (reported) skip(reported[1]);
}

// Runs a test file in its directory with the preload that maps a .node file to a guest: how its process ended.
async function runFile(runChild: RunChild, row: Row, timeout: number | undefined, skip: TestContext['skip']) {
  // Node's test/common/tmpdir uses TEST_SERIAL_ID to isolate files while concurrent rows run.
  const preload = new URL('node_tests_preload.ts', import.meta.url);
  preload.searchParams.set('root', root);
  const env = { TEST_SERIAL_ID: encodeURIComponent(row.key), NODE_OPTIONS: `--expose-gc --import=${preload.href}` };
  // This fixture's eval Worker inherits execArgv but skips the ESM preload. Block native
  // loading so an AArch64 Linux host cannot silently execute the guest add-on itself.
  const args = row.key === HELLO_TEST ? ['--no-addons', row.file] : [row.file];
  const { status, signal, timedOut, stdout, stderr } = await runChild(process.execPath, args, { cwd: row.dir, env, timeout, allowFailure: true, maxBuffer: 1 << 24 });
  if (status === 0) skipIfReported(stdout, skip);
  else {
    if (row.key === HELLO_TEST) {
      expect(stdout.trimEnd()).toBe('binding.hello() = world');
      expect(stderr).toContain("code: 'ERR_DLOPEN_DISABLED'");
      expect(stderr).toMatch(/\bat \[worker eval\]:\d+/);
    }
    if (row.key === SEA_TEST && status === 7 && stderr.includes("code: 'ERR_DLOPEN_FAILED'") && /\bat sea\.js:\d+/.test(stderr)) {
      skip('The standalone executable cannot load the AArch64 musl add-on with its native loader.');
    }
  }
  return { code: status ?? -1, signal, timedOut };
}

const failing = rows.filter((r) => r.key in FAILS), passing = rows.filter((r) => !(r.key in FAILS) && !r.unbuilt);

describe('a test file of Node\'s own tests', () => {
  test.concurrent.for(passing)('$key passes', async (row, { runChild, skip }) => {
    expect(await runFile(runChild, row, undefined, skip)).toEqual({ code: 0, signal: null, timedOut: false });
  });

  // A failing file that ends: its process dies of the exception no handler took (status 7, which the preload's handler rethrows).
  test.concurrent.for(failing.filter((r) => !HANGS.has(r.key)))('$key ends with an uncaught exception', async (row, { runChild, skip }) => {
    expect(await runFile(runChild, row, undefined, skip)).toEqual({ code: 7, signal: null, timedOut: false });
  });

  // A failing file that does not end: the harness kills it.
  test.concurrent.for(failing.filter((r) => HANGS.has(r.key)))('$key does not end and is killed', async (row, { runChild, skip }) => {
    expect(await runFile(runChild, row, HANG_TIMEOUT, skip)).toEqual({ code: -1, signal: 'SIGKILL', timedOut: true });
  });

  test.skip.each(rows.filter((r) => r.unbuilt).map((r) => [r.key, r.unbuilt] as const))('%s is not built: %s', () => {});
});

describe('libnode_api.so', () => {
  test.for(addonFiles)('is called by %s with exported functions only', async (file, { symbols, exported }) => {
    const calls = (await symbols('-u', path.join(addons, file))).filter((s) => /^(napi|node_api)_/.test(s));
    expect(calls.filter((f) => !exported.has(f))).toEqual([]);
  });
});
