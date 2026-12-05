// The add-ons the tests of loadAddon run: the one of @node-rs/argon2 as npm publishes it (a devDependency of the workspace, which installs the arm64 musl build
// beside the one of this machine), and a test add-on of Node's own tests, built here for AArch64 Linux with musl by the clang and lld of build/guests.
import { execFileSync } from 'node:child_process';
import { argon2Sync } from 'node:crypto';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { built } from '../../../tests/support/built.ts';
import { MUSL, MUSL_DEV, NODE_SOURCE, NODE_SOURCE_DIR, pinned } from '../../../tests/support/pinned.ts';

const repo = fileURLToPath(new URL('../../..', import.meta.url));

/** The bytes of the arm64 musl build of @node-rs/argon2, whose "main" is the .node file. */
export function argon2Addon(): Buffer {
  return fs.readFileSync(createRequire(import.meta.url).resolve('@node-rs/argon2-linux-arm64-musl'));
}

/** The options of hashSync that the expected hash below is computed under. */
const ARGON2_SALT = Uint8Array.from({ length: 16 }, (_, i) => i);
export const ARGON2_OPTIONS = { memoryCost: 1024, timeCost: 2, parallelism: 1, salt: ARGON2_SALT };
/** The hash as the host's own Argon2 (OpenSSL, through crypto.argon2Sync) writes it in the PHC string format. */
export function argon2Expected(password: string): string {
  const b64 = (b: Uint8Array): string => Buffer.from(b).toString('base64').replace(/=+$/, '');
  const tag = argon2Sync('argon2id', { message: password, nonce: ARGON2_SALT, parallelism: 1, tagLength: 32, memory: 1024, passes: 2 });
  return `$argon2id$v=19$m=1024,t=2,p=1$${b64(ARGON2_SALT)}$${b64(tag)}`;
}

/** A directory of this test run for what it builds. */
export const work: string = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-node-api-test-'));
export const remove = (): void => fs.rmSync(work, { recursive: true, force: true });

const tar = (archive: string, into: string, ...members: string[]): void => { execFileSync('tar', ['-xzf', pinned(archive), '-C', into, ...members], { stdio: 'ignore' }); };
const clang = (...args: string[]): void => { execFileSync(path.join(built('llvm-bin'), 'clang'), args, { stdio: ['ignore', 'ignore', 'pipe'], encoding: 'utf8' }); };
const lld = (...args: string[]): void => { execFileSync(path.join(built('llvm-bin'), 'lld'), ['-flavor', 'gnu', ...args], { stdio: ['ignore', 'ignore', 'pipe'], encoding: 'utf8' }); };

// The musl headers and the Node sources that the add-ons below are built from, taken from the pinned inputs once.
let toolchain: { flags: string[]; source: string } | undefined;
function tools(): { flags: string[]; source: string } {
  if (toolchain) return toolchain;
  const sysroot = path.join(work, 'sysroot'), source = path.join(work, 'node');
  for (const d of [sysroot, source]) fs.mkdirSync(d, { recursive: true });
  for (const p of [MUSL, MUSL_DEV]) tar(p, sysroot, '--exclude', '.*');
  tar(NODE_SOURCE, source, '--strip-components=1', ...['test/node-api/test_instance_data', 'test/js-native-api', 'deps/uv/include', 'src/js_native_api.h', 'src/js_native_api_types.h', 'src/node_api.h', 'src/node_api_types.h'].map((m) => `${NODE_SOURCE_DIR}/${m}`));
  return (toolchain = { flags: ['--target=aarch64-linux-musl', '-fPIC', '-O1', '-w', `--sysroot=${sysroot}`], source });
}

let instanceData: { addon: Buffer; library: Buffer } | undefined;
/**
 * test/node-api/test_instance_data of the pinned Node release, built as its binding.gyp says (one source) and linked to libuv_threads.so, which holds the thread
 * functions of libuv that it calls (packages/node-api/test/guests/uv_threads.c, on POSIX threads): the add-on names the library, so a root that holds it finds it.
 * `library` is the bytes of /usr/lib/libuv_threads.so.
 */
export function testInstanceData(): { addon: Buffer; library: Buffer } {
  if (instanceData) return instanceData;
  const { flags, source } = tools(), out = path.join(work, 'instance-data');
  fs.mkdirSync(out, { recursive: true });
  clang(...flags, '-c', path.join(repo, 'packages/node-api/test/guests/uv_threads.c'), '-o', path.join(out, 'uv_threads.o'));
  lld('-shared', '--build-id=none', '-soname', 'libuv_threads.so', '-o', path.join(out, 'libuv_threads.so'), path.join(out, 'uv_threads.o'));
  const dir = path.join(source, 'test/node-api/test_instance_data');
  clang(...flags, '-I', path.join(source, 'src'), '-I', path.join(source, 'deps/uv/include'), '-DBUILDING_NODE_EXTENSION', '-DNODE_GYP_MODULE_NAME=test_instance_data', '-c', path.join(dir, 'test_instance_data.c'), '-o', path.join(out, 'test_instance_data.o'));
  lld('-shared', '--build-id=none', '-soname', 'test_instance_data.node', '-o', path.join(out, 'test_instance_data.node'), path.join(out, 'test_instance_data.o'), path.join(out, 'libuv_threads.so'));
  return (instanceData = { addon: fs.readFileSync(path.join(out, 'test_instance_data.node')), library: fs.readFileSync(path.join(out, 'libuv_threads.so')) });
}

/**
 * A shared library with no code, named `soname`, that names each of `needs` (libraries of the same kind, with no code and no needs) as a library it needs: the dynamic section
 * of what a real library with dependencies holds, and nothing else. Linked by the lld of build/guests.
 */
export function emptyLibrary(soname: string, ...needs: string[]): Buffer {
  return fs.readFileSync(emptyLibraryFile(soname, needs));
}
function emptyLibraryFile(soname: string, needs: string[]): string {
  const { flags } = tools(), out = path.join(work, 'empty', [soname, ...needs].join('+')), source = path.join(work, 'empty', 'empty.c');
  fs.mkdirSync(out, { recursive: true });
  fs.writeFileSync(source, '');
  clang(...flags, '-c', source, '-o', path.join(out, 'empty.o'));
  const library = path.join(out, path.basename(soname));
  lld('-shared', '--build-id=none', '-soname', soname, '-o', library, path.join(out, 'empty.o'), ...needs.map((n) => emptyLibraryFile(n, [])));
  return library;
}

/** clock.c of this directory: an add-on whose now() is the realtime clock of the guest in milliseconds, and with env() and say(). It names each of `needs` as a library it needs (see emptyLibrary). */
export function clockAddon(...needs: string[]): Buffer {
  return linkedClock([], needs);
}

/** clockAddon linked with -rpath, so that its DT_RUNPATH or DT_RPATH (`rpath`: a directory) names where its libraries are. */
export function clockAddonWithRpath(rpath: string, ...needs: string[]): Buffer {
  return linkedClock(['-rpath', rpath], needs);
}
function linkedClock(linkFlags: string[], needs: string[]): Buffer {
  const { flags, source } = tools(), out = path.join(work, ['clock', ...linkFlags, ...needs].join('+').replaceAll('/', '_'));
  fs.mkdirSync(out, { recursive: true });
  clang(...flags, '-I', path.join(source, 'src'), '-DBUILDING_NODE_EXTENSION', '-DNODE_GYP_MODULE_NAME=clock', '-c', fileURLToPath(new URL('clock.c', import.meta.url)), '-o', path.join(out, 'clock.o'));
  lld('-shared', '--build-id=none', '-soname', 'clock.node', ...linkFlags, '-o', path.join(out, 'clock.node'), path.join(out, 'clock.o'), ...needs.map((n) => emptyLibraryFile(n, [])));
  return fs.readFileSync(path.join(out, 'clock.node'));
}
