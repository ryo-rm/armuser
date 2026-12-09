# @armuser/linux

[![@armuser/linux on npm](https://img.shields.io/npm/v/@armuser/linux?label=%40armuser%2Flinux)](https://www.npmjs.com/package/@armuser/linux)
[![licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](https://github.com/ryo-rm/armuser/blob/main/LICENSE)
![WebAssembly](https://img.shields.io/badge/WebAssembly-654ff0)

Run unmodified arm64 Linux programs, static or dynamically linked, from JavaScript. This is the Linux user-mode layer of [armuser](https://github.com/ryo-rm/armuser), an AArch64 user-mode emulator, as one WebAssembly module (32-bit memory). The guest reaches files, time and randomness only through a host object: the package has a Node host (one directory of this machine is the guest's `/`) and an in-memory host (no Node API, virtual time).

Install [@armuser/linux from npm](https://www.npmjs.com/package/@armuser/linux) with `npm install @armuser/linux`. Tested in Node 24.19 and 26 and in workerd, the runtime of Cloudflare Workers. The default module interprets the instructions; two others also run guest code compiled to WebAssembly. It is not a whole Linux system: there is no kernel, and a system call it does not implement stops the run and names itself.

## Command

```sh
npx @armuser/linux --root DIR ./program args...
```

`./program` is a file of this machine; for a dynamically linked one, `DIR` holds its dynamic linker and libraries, such as an unpacked arm64 root file system of a distribution. `DIR` is the directory the guest sees as `/`. Installed, the command is `armuser`. The guest has 64 MiB and an empty environment unless the command says otherwise: `--memory SIZE` (a whole number of MiB from 1 MiB to 1 TiB, in bytes or with K, M or G), `--env NAME=VALUE` (repeatable), `--argv0 NAME`. The exit status is the guest's, 128 plus the signal for a guest a signal killed, 125 for a stop, a usage error or a missing root (the reason is printed), 126 for a program that cannot be run and 127 for one that is not there.

## Code

```js
import fs from 'node:fs';
import { run } from '@armuser/linux';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
const host = nodeHost({ root: 'DIR' });
const r = await run({ ...moduleOptions(), elf: fs.readFileSync('program'), argv: ['program'], host });
host.dispose();   // closes what a run ended by a host failure left open, which would keep the process alive
// r is { kind: 'exit', code }, { kind: 'signal', signal, ... } or { kind: 'stop', reason, message, ... }
```

In a worker, import `@armuser/linux/armuser_linux.wasm` and pass it as `module`, with `fingerprint` set to `moduleFingerprint` of `@armuser/linux/fingerprint`; the repository's `examples/worker-server` and `examples/worker-command` are projects to copy.

## Small memory

A compact snapshot keeps the state of the layer apart from the guest pages, and `restore` begins with that kept memory alone (lazy restore). A page comes from the page source when the guest first touches it (demand paging); in a worker the pages are fetched in parts, those one request touched first stored first. Under a resident limit, pages that still equal the snapshot are evicted at the end of a step and come back when touched. Pages the guest wrote stay resident without swap. With swap, the layer can evict those pages too. Resident bytes can still exceed the limit after a step if a swap write fails or the step has to keep pages while it waits for a fetch.

| Program | Guest memory held at most, at start | WebAssembly memory at start | Stored snapshot | WebAssembly memory at restore | Pages the first request brings in | WebAssembly memory at the end | Under a resident limit |
|---|---|---|---|---|---|---|---|
| busybox 1.37.0 (static), `nc` server, 16 MiB guest memory, in workerd, 2 requests | 4 MiB | 35 MiB | 2 MiB | 3 MiB | 100 | 9 MiB | none |
| Ruby 3.4.13 `TCPServer` server, 256 MiB guest memory, on Node, 51 requests | 24 MiB | 283 MiB | 15 MiB | 6 MiB | 400 | 16 MiB | limit 3 MiB, no swap: at most 6 MiB resident, 15 MiB at the end |

Each size and count is an upper bound that the tests of the repository assert; the conditions are in its README, under "Small memory". This reduces what is brought into the instance, not what the program needs: WebAssembly memory never shrinks, so the pages a program keeps in use must fit in the memory the runtime gives an isolate, and a program that keeps hundreds of MiB in use does not fit.

## Entry points

- `@armuser/linux`: `run`, and `start` with `step` and `drive` for a run in steps; snapshots (`session.snapshot()`, `restore`), compact snapshots whose pages come from a page source, swap, the memory report and connections from outside to a server of the guest.
- `@armuser/linux/snapshot`: the stored forms of a snapshot and their page supply (`compactPageSource`, `writeSnapshotParts`, `readSnapshotParts`).
- `@armuser/linux/diagnostics`: the memory report and the record of first touches as text (smaps layout, folded stacks, symbol names).
- `@armuser/linux/host-node`: `nodeHost`, `moduleOptions` (the module this package ships) and `coreOptions` (the module of `@armuser/core`, a dependency of this package). To resume a regular file or directory kept open across a snapshot, supply `nodeHost({ root, fileIdentity })` on both runs. The callback receives the open OS descriptor and returns the file's persistent generation or `undefined`. Without that identity, the first operation that needs the restored handle stops the guest. A run can resume with fresh standard streams, and files opened after resume use the current root.
- `@armuser/linux/host-memory`: `memoryHost` and `MemoryFs`, files in memory and virtual time, so that a run is reproducible.
- `@armuser/linux/ffi`: functions of an arm64 Linux shared library called from JavaScript, through the stand-in program `@armuser/linux/armuser_ffi_musl.elf`.
- `@armuser/linux/armuser_linux.wasm`: the module, for a bundler or a worker that imports it.
- `@armuser/linux/armuser_linux_jit.wasm`: the module with the compiler (the options `jit`, `aot` and `aotRecord` of `start`, `run` and `restore`, `session.jitStats()`, the command's `--jit` and `--aot-record`), for a runtime that lets a program compile WebAssembly.
- `@armuser/linux/armuser_linux_aot.wasm`: the module that runs code compiled ahead of time alone (the option `aot`, the command's `--aot`), for a runtime that does not, such as a worker.
- `@armuser/linux/fingerprint`: the fingerprint of each module, which a snapshot records (`moduleFingerprint`, `jitModuleFingerprint`, `aotModuleFingerprint`).

The declarations (`.d.ts`) document each function. The host table a host of your own implements is the `Host` type.

## Licence

MIT, see `LICENSE`, whose third-party notices (the Rust runtime libraries, Arm's BSD notice for the encoding table) go with any copy of the module.
