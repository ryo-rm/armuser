# Run a guest command per request

Each request starts a fresh arm64 Linux guest. Its BusyBox `sha256sum` reads the request body and sends the checksum back. Prepare a directory containing a static arm64 Linux BusyBox binary at `bin/busybox`.
Copy this example, then run the following in the copy with Node 26.14 and npm.

```sh
npm install
npm run assets -- /path/to/guest-root
npm run dev
```

`cloudflare.config.ts` defines the Worker and its `ASSETS` binding. `wrangler.config.ts` sets `./assets` as the input directory.
