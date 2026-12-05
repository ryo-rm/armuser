// Preloaded (node --import) by every process that runs a test file of Node's own tests: it starts a guest and makes require() of a `.node` file load that
// file into the guest through @armuser/node-api, so that the test's JavaScript runs unchanged against the add-on built for AArch64 Linux. The test's
// child processes inherit it through NODE_OPTIONS and start their own guest. An eval Worker can skip this ESM preload.
// The process is started with NODE_API_ROOT, the directory that is the root of the guest: musl, libnode_api.so and the add-ons at the paths they have here.
import fs from 'node:fs';
import path from 'node:path';
import * as nodeApi from '@armuser/node-api';
import { moduleOptions } from '@armuser/linux/host-node';
import { hostFactory } from '../../../tests/support/hosts.ts';

const root = process.env.NODE_API_ROOT!;
const guest = await nodeApi.start({
  ...moduleOptions(), elf: new Uint8Array(fs.readFileSync(new URL(import.meta.resolve('@armuser/linux/armuser_ffi_musl.elf')))), memoryBytes: 64 << 20,
  host: hostFactory('node', root)({ stderr: (b) => process.stderr.write(b), stdout: (b) => process.stdout.write(b) }),
  onUncaught: (e) => { if (process.listenerCount('uncaughtException') > 0) process.emit('uncaughtException', e as Error, 'uncaughtException'); else queueMicrotask(() => { throw e; }); },
});
// Some of the test add-ons call the thread functions of libuv: a library of the root supplies them.
if (fs.existsSync(path.join(root, 'usr/lib/libuv_threads.so'))) guest.guest.dlopen('/usr/lib/libuv_threads.so', {}, { global: true });
// What the embedder does for add-ons that start threads: it steps the guest between the turns of its event loop, and its loop stays alive (the timer is referenced) while
// the add-ons have work.
const pumper = setInterval(() => {
  guest.guest.step();
  void guest.pump({ until: () => true });   // runs what the threads queued, now: the step above is the embedder's own
  if (guest.pending()) pumper.ref();
  else pumper.unref();
}, 1).unref();
// What Node does with the process when an add-on calls napi_fatal_error. Any other exception ends the process as Node ends it, unless the test listens
// for it too (an exception of a finalizer is uncaught, and test_exception listens for it).
process.on('uncaughtException', (e) => {
  if (!(e instanceof nodeApi.NodeApiFatalError)) {
    if (process.listenerCount('uncaughtException') > 1) return;
    throw e;
  }
  process.stderr.write(`${e.message}\n`);
  process.abort();
});
process.on('exit', () => guest.close());
// require() of a .node file calls process.dlopen.
process.dlopen = (module: { exports: unknown }, filename: string) => { module.exports = guest.require(filename); };
