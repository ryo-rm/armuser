# Serve HTTP from a guest snapshot

This Worker restores one arm64 Linux server per isolate. Copy this example, then run the following in the copy with Node 26.14, npm and a static arm64 Linux BusyBox with `sh` and an `nc` applet that supports `-lk` and `-e`.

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

A GET to the local Worker returns `hello from armuser` from the guest. `cloudflare.config.ts` defines the Worker and its `ASSETS` binding. `wrangler.config.ts` sets `./assets` as the input directory.
