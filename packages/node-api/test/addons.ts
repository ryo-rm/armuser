// The add-ons the tests of loadAddon run: the one of @node-rs/argon2 as npm publishes it (a devDependency of the workspace, which installs the arm64 musl build
// beside the one of this machine), and a test add-on of Node's own tests, built here for AArch64 Linux with musl by the clang and lld of build/guests.
import { argon2Sync } from 'node:crypto';
import type { RunChild } from '../../../tests/support/child.ts';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { MUSL, MUSL_DEV, NODE_SOURCE, NODE_SOURCE_DIR, pinned } from '../../../tests/support/pinned.ts';

const repo = fileURLToPath(new URL('../../..', import.meta.url));

/** The options of hashSync that the expected hash below is computed under. */
const ARGON2_SALT = Uint8Array.from({ length: 16 }, (_, i) => i);
export const ARGON2_OPTIONS = { memoryCost: 1024, timeCost: 2, parallelism: 1, salt: ARGON2_SALT };
/** The hash as the host's own Argon2 (OpenSSL, through crypto.argon2Sync) writes it in the PHC string format. */
export function argon2Expected(password: string): string {
  const b64 = (b: Uint8Array): string => Buffer.from(b).toString('base64').replace(/=+$/, '');
  const tag = argon2Sync('argon2id', { message: password, nonce: ARGON2_SALT, parallelism: 1, tagLength: 32, memory: 1024, passes: 2 });
  return `$argon2id$v=19$m=1024,t=2,p=1$${b64(ARGON2_SALT)}$${b64(tag)}`;
}

export async function addonBuilder(work: string, llvm: string, runChild: RunChild) {
  const tar = (archive: string, into: string, ...members: string[]) => runChild('tar', ['-xzf', pinned(archive), '-C', into, ...members]);
  const clang = (...args: string[]) => runChild(path.join(llvm, 'clang'), args);
  const lld = (...args: string[]) => runChild(path.join(llvm, 'lld'), ['-flavor', 'gnu', ...args]);

  const sysroot = path.join(work, 'sysroot'), source = path.join(work, 'node');
  for (const d of [sysroot, source]) fs.mkdirSync(d, { recursive: true });
  for (const p of [MUSL, MUSL_DEV]) await tar(p, sysroot, '--exclude', '.*');
  await tar(NODE_SOURCE, source, '--strip-components=1', ...['test/node-api/test_instance_data', 'test/js-native-api', 'deps/uv/include', 'src/js_native_api.h', 'src/js_native_api_types.h', 'src/node_api.h', 'src/node_api_types.h'].map((m) => `${NODE_SOURCE_DIR}/${m}`));
  const flags = ['--target=aarch64-linux-musl', '-fPIC', '-O1', '-w', `--sysroot=${sysroot}`];

  async function testInstanceData() {
    const out = path.join(work, 'instance-data');
    fs.mkdirSync(out, { recursive: true });
    await clang(...flags, '-c', path.join(repo, 'packages/node-api/test/guests/uv_threads.c'), '-o', path.join(out, 'uv_threads.o'));
    await lld('-shared', '--build-id=none', '-soname', 'libuv_threads.so', '-o', path.join(out, 'libuv_threads.so'), path.join(out, 'uv_threads.o'));
    const dir = path.join(source, 'test/node-api/test_instance_data');
    await clang(...flags, '-I', path.join(source, 'src'), '-I', path.join(source, 'deps/uv/include'), '-DBUILDING_NODE_EXTENSION', '-DNODE_GYP_MODULE_NAME=test_instance_data', '-c', path.join(dir, 'test_instance_data.c'), '-o', path.join(out, 'test_instance_data.o'));
    await lld('-shared', '--build-id=none', '-soname', 'test_instance_data.node', '-o', path.join(out, 'test_instance_data.node'), path.join(out, 'test_instance_data.o'), path.join(out, 'libuv_threads.so'));
    return { addon: fs.readFileSync(path.join(out, 'test_instance_data.node')), library: fs.readFileSync(path.join(out, 'libuv_threads.so')) };
  }

  async function emptyLibrary(soname: string, ...needs: string[]): Promise<Buffer> {
    return fs.readFileSync(await emptyLibraryFile(soname, needs));
  }
  async function emptyLibraryFile(soname: string, needs: string[]): Promise<string> {
    const out = path.join(work, 'empty', [soname, ...needs].join('+')), source = path.join(work, 'empty', 'empty.c');
    fs.mkdirSync(out, { recursive: true });
    fs.writeFileSync(source, '');
    await clang(...flags, '-c', source, '-o', path.join(out, 'empty.o'));
    const library = path.join(out, path.basename(soname));
    const dependencies: string[] = [];
    for (const need of needs) dependencies.push(await emptyLibraryFile(need, []));
    await lld('-shared', '--build-id=none', '-soname', soname, '-o', library, path.join(out, 'empty.o'), ...dependencies);
    return library;
  }

  function clockAddon(...needs: string[]): Promise<Buffer> {
    return linkedClock([], needs);
  }

  function clockAddonWithRpath(rpath: string, ...needs: string[]): Promise<Buffer> {
    return linkedClock(['-rpath', rpath], needs);
  }
  async function linkedClock(linkFlags: string[], needs: string[]): Promise<Buffer> {
    const out = path.join(work, ['clock', ...linkFlags, ...needs].join('+').replaceAll('/', '_'));
    fs.mkdirSync(out, { recursive: true });
    await clang(...flags, '-I', path.join(source, 'src'), '-DBUILDING_NODE_EXTENSION', '-DNODE_GYP_MODULE_NAME=clock', '-c', fileURLToPath(new URL('clock.c', import.meta.url)), '-o', path.join(out, 'clock.o'));
    const dependencies: string[] = [];
    for (const need of needs) dependencies.push(await emptyLibraryFile(need, []));
    await lld('-shared', '--build-id=none', '-soname', 'clock.node', ...linkFlags, '-o', path.join(out, 'clock.node'), path.join(out, 'clock.o'), ...dependencies);
    return fs.readFileSync(path.join(out, 'clock.node'));
  }

  return { clockAddon, clockAddonWithRpath, emptyLibrary, testInstanceData };
}
