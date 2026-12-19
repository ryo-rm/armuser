# armuser

[![@armuser/core on npm](https://img.shields.io/npm/v/@armuser/core?label=%40armuser%2Fcore)](https://www.npmjs.com/package/@armuser/core)
[![@armuser/linux on npm](https://img.shields.io/npm/v/@armuser/linux?label=%40armuser%2Flinux)](https://www.npmjs.com/package/@armuser/linux)
[![@armuser/node-api on npm](https://img.shields.io/npm/v/@armuser/node-api?label=%40armuser%2Fnode-api)](https://www.npmjs.com/package/@armuser/node-api)
[![ci](https://github.com/ryo-rm/armuser/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/ryo-rm/armuser/actions/workflows/ci.yml?query=branch%3Amain+event%3Apush)
[![licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](LICENSE)
![WebAssembly](https://img.shields.io/badge/WebAssembly-654ff0)

armuser emulates the user mode of an Arm processor (AArch64) in WebAssembly and answers Linux system calls itself, so there is no kernel and no machine to boot.

Linux commands built for arm64, the architecture of the Raspberry Pi and Apple silicon, run unmodified wherever WebAssembly runs: Cloudflare Workers, Node and browsers.

The commands' files are the Worker's static assets.

```ts
import { Hono } from 'hono';
import { spawn } from '@armuser/linux/host-memory';
import { readRoot } from '@armuser/linux/assets';
import module from '@armuser/linux/armuser_linux.wasm';

const app = new Hono<{ Bindings: { ASSETS: Fetcher } }>();

app.post('/', async (c) => {
  const [input, output] = await Promise.all([readRoot(c.env.ASSETS), readRoot(c.env.ASSETS)]);
  const pipe = new TransformStream<Uint8Array, Uint8Array>();
  const upload = c.req.raw.body?.pipeTo(pipe.writable).then(() => true, () => false);
  const sort = spawn({ ...input, module, budget: 5e8, argv: ['/bin/busybox', 'sort'], stdin: upload ? pipe.readable : undefined });
  const count = spawn({ ...output, module, budget: 5e8, argv: ['/bin/busybox', 'uniq', '-c'], stdin: sort.stdout });
  // Drain the pipe while both commands run. Choose the status before sending any bytes.
  const [sorted, counted, body] = await Promise.all([sort.outcome, count.outcome, new Response(count.stdout).arrayBuffer()]);
  if (sorted.kind === 'yield' || counted.kind === 'yield') return c.text('Command budget exhausted', 503);
  if (upload && !await upload) return c.text('Upload failed', 500);
  if (sorted.kind !== 'exit' || sorted.code !== 0 || counted.kind !== 'exit' || counted.code !== 0) return c.text('Command failed', 500);
  return c.body(body);
});

export default app;
```

- [Run commands in a pipeline](examples/worker-command/README.md)
- [Serve HTTP from a snapshot](examples/worker-server/README.md)
- [Call a Node add-on](examples/worker-addon/README.md) with [`@armuser/node-api`](packages/node-api/README.md)

## Where it runs

armuser runs in Node 24.19.0 or later, Cloudflare Workers, Chromium, Firefox and WebKit.
[Details](packages/linux/README.md#where-it-runs)

## Small memory

A restored guest loads each page from its snapshot on demand.
A resident limit lets armuser evict unchanged pages between steps.
Modified pages can exceed the limit without swap.

In workerd, a static BusyBox server uses at most 3 MiB of WebAssembly memory at restore and 9 MiB after two requests.

[Snapshot and memory settings](packages/linux/README.md#small-memory) · [measurement](examples/worker-server/test/memory.test.ts)

## Compiled code

The default modules interpret guest instructions.
The `jit` modules compile guest pages to WebAssembly at run time.
The `aot` modules run code compiled ahead of time.
Cloudflare Workers cannot compile WebAssembly at run time, so they use `aot` for compiled code.

[Module selection and benchmark commands](packages/linux/README.md#compiled-code)

## Guest threads

By default, all guest threads run on one host thread.
In Node and browsers, the [shared-memory interpreter](packages/linux/README.md#threads-on-workers) can run guest threads in parallel on worker threads.

## The core alone

To run AArch64 instructions without an operating system, map guest memory and set the CPU registers.

- JavaScript with [`@armuser/core`](packages/core/README.md#code)
- C with [`libarmuser_core.a`](examples/core-c/README.md)
- [Rust crates](examples/core-rust/README.md)
- [Unicorn-compatible C API](examples/unicorn-c/README.md)

## Small implementation

The shipped Rust crates use no third-party crates.
The npm packages have no runtime dependencies outside armuser.
The [default wasm32 modules](packages/linux/README.md#compiled-code) are 341.1 KiB for the core and 1311.8 KiB with the Linux layer.

## Limits and what is supported

The host controls access to files, devices and external networks.
When an unsupported instruction or system call stops the run, armuser names it.

[Linux limits](packages/linux/README.md#limits) · [CPU features, system calls and programs](packages/linux/README.md#what-is-supported)

## Contributing and correctness

The [contributing guide](CONTRIBUTING.md) describes [how tests compare results with Arm hardware and Linux](CONTRIBUTING.md#how-correctness-is-established).
If a guest escapes its sandbox, [open a private vulnerability report](https://github.com/ryo-rm/armuser/security/advisories/new).

## Licence

MIT ([LICENSE](LICENSE)). Include [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES) with any copy of a static library or wasm module; [packages/node-api](packages/node-api/README.md#licence) lists the notices of the dynamic linker it ships. Arm and AArch64 are trademarks of Arm Limited, which is not affiliated with armuser.
