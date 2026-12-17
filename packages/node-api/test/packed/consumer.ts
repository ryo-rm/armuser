// The main entry points of the packages from a project that has only the three packed tarballs installed (test/packed.test.ts): one import of every entry that has
// declarations, and a few calls under the strict settings of a consumer, with no ambient types.
// It names every package, as the project that installs the tarballs does, so it crosses the zones of .fallowrc.json.
// fallow-ignore-file boundary-violation
import * as core from '@armuser/core';
import * as cpuState from '@armuser/core/cpu_state';
import * as moduleVersion from '@armuser/core/module_version';
import { start, run, restore, type Host } from '@armuser/linux';
import * as linux from '@armuser/linux';
import * as snapshot from '@armuser/linux/snapshot';
import * as diagnostics from '@armuser/linux/diagnostics';
import * as hostNode from '@armuser/linux/host-node';
import { memoryHost } from '@armuser/linux/host-memory';
import * as hostMemory from '@armuser/linux/host-memory';
import { start as startFfi } from '@armuser/linux/ffi';
import * as ffi from '@armuser/linux/ffi';
import * as fingerprint from '@armuser/linux/fingerprint';
import wasm from '@armuser/linux/armuser_linux.wasm';
import { start as startNodeApi } from '@armuser/node-api';
import * as nodeApi from '@armuser/node-api';

declare const bytes: Uint8Array<ArrayBuffer>;
declare const elf: Uint8Array;
declare const compiled: WebAssembly.Module;
const host: Host = memoryHost();
const usage = [
  run({ module: bytes, elf, argv: ['prog'], host, budget: 1000, signal: new AbortController().signal }),
  start({ module: new Response(bytes), elf, argv: [], host }),
  start({ module: compiled, fingerprint: '0'.repeat(64), elf, argv: [], host }),
  startFfi({ module: bytes, elf, host }),
  startNodeApi({ module: bytes, elf, host }),
  restore,
];
void [wasm, usage, core, cpuState, moduleVersion, linux, snapshot, diagnostics, hostNode, hostMemory, ffi, fingerprint, nodeApi];

const options: nodeApi.LoadAddonOptions = {
  files: { '/usr/lib/libz.so.1': new Uint8Array(1) }, memoryBytes: 1 << 26, env: [], stdout: (chunk: Uint8Array) => void chunk, onUncaught: null,
};
const addon: Promise<any> = nodeApi.loadAddon(new ArrayBuffer(0), options);
const end: (exports: object) => void = nodeApi.unloadAddon;
const lower: [typeof nodeApi.start, typeof nodeApi.restore] = [nodeApi.start, nodeApi.restore];
declare const guest: nodeApi.NodeApiGuest;
void [addon, end, lower, guest];
// @ts-expect-error the second argument is an options object
nodeApi.loadAddon(new Uint8Array(0), 1);
