# armuser

[![@armuser/core on npm](https://img.shields.io/npm/v/@armuser/core?label=%40armuser%2Fcore)](https://www.npmjs.com/package/@armuser/core)
[![@armuser/linux on npm](https://img.shields.io/npm/v/@armuser/linux?label=%40armuser%2Flinux)](https://www.npmjs.com/package/@armuser/linux)
[![@armuser/node-api on npm](https://img.shields.io/npm/v/@armuser/node-api?label=%40armuser%2Fnode-api)](https://www.npmjs.com/package/@armuser/node-api)
[![ci](https://github.com/ryo-rm/armuser/actions/workflows/ci.yml/badge.svg?branch=main&event=push)](https://github.com/ryo-rm/armuser/actions/workflows/ci.yml?query=branch%3Amain+event%3Apush)
[![licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](LICENSE)
![WebAssembly](https://img.shields.io/badge/WebAssembly-654ff0)

armuser is an AArch64 user-mode emulator for running arm64 Linux programs, unmodified, where only WebAssembly runs: browsers, Cloudflare Workers and Node. It has C, Rust and JavaScript APIs, and also runs bare AArch64 code.

A Cloudflare Worker, written with [Hono](https://hono.dev), that counts the distinct lines of a request body with two arm64 Linux programs, BusyBox `sort` and `uniq -c`, each in a guest of its own and connected on the host with no shell (the root is in the Worker's static assets, which `armuser --root DIR --write-assets assets` wrote). The Worker drains the output into memory and returns it only if both commands succeed.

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

Use the example's `cloudflare.config.ts` alongside `wrangler.config.ts`. With `runWorkerFirst`, requests go to the Worker so clients cannot download the guest files directly. Setting `htmlHandling` to `'none'` preserves their paths.

```ts
import { bindings, defineConfig } from 'cf/config';

// The directory of the assets is a build setting: wrangler.config.ts.
export default defineConfig({
  worker: {
    name: 'armuser-worker-command',
    compatibilityDate: '2026-12-01',
    entrypoint: 'src/index.ts',
    assets: {
      // The assets are the guest's files, which only the worker reads: every request goes to the worker.
      runWorkerFirst: true,
      // A file of the guest is fetched by its own path, never redirected to its directory.
      htmlHandling: 'none',
    },
    env: {
      ASSETS: bindings.assets(),
    },
  },
});
```

The assets directory is the one that the Worker's configuration names (`wrangler.config.ts` of the example):

```ts
import { defineWranglerConfig } from 'wrangler/experimental-config';

export default defineWranglerConfig({
  assetsDirectory: './assets',
});
```

The full project, with its test, is [examples/worker-command](examples/worker-command). In a copy of it, `npm install`, `npm run assets -- ROOT` (a directory with a static arm64 BusyBox at `bin/busybox`) and `npm run dev` serve it locally on port 8787; `curl --data-binary @FILE http://localhost:8787/` prints the count of each distinct line of FILE. The example uses `spawn`, `readRoot` and `--write-assets` from `@armuser/linux` 1.5.0. Its README names what the test in this repository needs.

- A small implementation: no third-party crate and no npm dependency outside armuser. The default wasm32 modules, measured by file size, are 341.1 KiB (core) and 1311.8 KiB (with the Linux layer), with no JavaScript glue. After the wasm32 preset build, run `wc -c packages/core/dist/armuser_core.wasm packages/linux/dist/armuser_linux.wasm` and divide each byte count by 1024.
- Small memory: a guest restored from a snapshot gets a page when it first touches it, and can run under a resident limit. [The workerd test](examples/worker-server/test/memory.test.ts) checks that a static BusyBox server on wasm32 uses at most 3 MiB of WebAssembly memory at restore and at most 9 MiB after two requests.
- The instruction core is usable alone: `@armuser/core` (JavaScript), `libarmuser_core.a` (C) and the Rust crates map memory and run AArch64 code with no operating system layer.

Install with `npm install @armuser/linux`, `@armuser/core` or `@armuser/node-api`. The default module of @armuser/linux is tested in Node 24.19 and 26, workerd, Chromium, Firefox and WebKit, and that of @armuser/core in Node.

| For | See |
|---|---|
| Running programs, snapshots and small memory, compiled code, threads, limits, what is supported, where it is tested | [packages/linux](packages/linux/README.md) |
| The instruction core from JavaScript | [packages/core](packages/core/README.md) |
| Node add-ons built for arm64 Linux | [packages/node-api](packages/node-api/README.md) |
| Workers to copy | [worker-command](examples/worker-command/README.md), [worker-server](examples/worker-server/README.md), [worker-addon](examples/worker-addon/README.md) |
| The core from C and Rust, the Unicorn-compatible API, CMake | [core-c](examples/core-c/README.md), [core-rust](examples/core-rust/README.md), [unicorn-c](examples/unicorn-c/README.md) |
| Building, testing, how correctness is established, pull requests | [CONTRIBUTING.md](CONTRIBUTING.md) |
| A guest that escapes its sandbox | [private vulnerability report](https://github.com/ryo-rm/armuser/security/advisories/new) |

See [LICENSE](LICENSE) for the MIT licence. Include [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES) with any copy of a static library or wasm module. [packages/node-api](packages/node-api/README.md#licence) lists the notices of the dynamic linker that package ships. Arm and AArch64 are trademarks of Arm Limited, Linux is a trademark of Linus Torvalds, and Unicorn names the Unicorn Engine project; armuser is not affiliated with or endorsed by them.
