# Count the distinct lines of a request body with two guest commands

A [Hono](https://hono.dev) Worker: each POST starts two arm64 Linux guests, BusyBox `sort` and `uniq -c`, connected on the host with no shell. The body is the standard input of `sort`, its standard output is the standard input of `uniq -c`, and the Worker collects the output of the second command in memory. `src/index.ts` has the route. The guests' root is in the Worker's static assets, which `armuser --root DIR --write-assets assets` of `@armuser/linux` writes and `readRoot` of `@armuser/linux/assets` reads; each command reads it into a root of its own, so the guests share no files.

The route calls `spawn` of `@armuser/linux/host-memory`, `readRoot` of `@armuser/linux/assets` and `armuser --write-assets` from `@armuser/linux` 2.0.0.

Copy this example, then run the following in the copy with Node 26.14 and npm. `ROOT` is a directory that holds a static arm64 Linux BusyBox binary at `bin/busybox`.

```sh
npm install
npm run assets -- ROOT
npm run dev
```

A static asset holds at most 25 MiB, so `armuser --write-assets` refuses a root with a larger file.

`npm run dev` serves the Worker on port 8787. In another shell, `curl --data-binary @FILE http://localhost:8787/` answers with the output of `sort FILE | uniq -c`: each distinct line of FILE with its count.

## Limits and failures

The Worker drains the output while both commands run so a full pipe cannot stall them. It buffers the entire result before sending headers, so use inputs whose counts fit in memory. A successful upload and two successful exits give HTTP 200. Budget exhaustion gives 503 and other failures give 500.

Each command has a budget of 500 million units, subject to the slack described by `SpawnOptions.budget`. This limits computation even while `sort` is reading the upload. It sets no deadline for a stalled upload. Standard error goes to `console.error`.

In the repository, `pnpm test` runs the Worker in workerd against a root with the pinned BusyBox. It needs the wasm32 packages built and the BusyBox fetched (`ctest --preset wasm32 -R fetch_busybox`), and does not work in a copy. Nothing runs `npm run deploy`. `cloudflare.config.ts` defines the Worker and its `ASSETS` binding, with `runWorkerFirst` so that the guest's files, which are in the assets, are not served to a client that asks for them by their path: assets that the platform serves itself are public. `wrangler.config.ts` sets `./assets` as the input directory.

The example uses the default module. A Worker can run code compiled ahead of time instead: see "Compiled code" in the README of [@armuser/linux](https://www.npmjs.com/package/@armuser/linux).
