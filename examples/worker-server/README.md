# Serve HTTP from a guest snapshot

This Worker boots the HTTP server of an arm64 Linux root until it waits for a connection, stores a compact snapshot of it in the assets, and passes each request to a guest restored from it once per isolate; what the server drew at start-up (keys, seeds) is the same in every isolate. `src/index.ts` states its limits at its top. Copy this example, then run the following in the copy with Node 26.14, npm and a static arm64 Linux BusyBox with `sh` and an `nc` applet that supports `-lk` and `-e`.

```sh
npm install
mkdir -p root/bin
cp /path/to/busybox root/bin/busybox
cat > root/respond <<'SH'
#!/bin/busybox sh
while IFS= read -r line && [ "${#line}" -gt 1 ]; do :; done
printf 'HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\n\r\nhello from armuser\n'
SH
chmod +x root/bin/busybox root/respond
npm run assets -- root
npm run snapshot -- 8080 /bin/busybox nc -lk -p 8080 -e /respond
npm run dev
```

`npm run assets` writes only into an empty `assets` or the output of an earlier `npm run assets`: after `npm run snapshot` has added its files there, remove `assets` before writing the root again.

A GET to the local Worker returns `hello from armuser` from the guest. `cloudflare.config.ts` defines the Worker and its `ASSETS` binding. `wrangler.config.ts` sets `./assets` as the input directory.

The tests run `armuser --write-assets`, `scripts/snapshot.mjs` and `src/index.ts` in workerd; nothing runs `npm run dev` or `npm run deploy`.
