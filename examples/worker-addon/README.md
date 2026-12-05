# Call a Node add-on from a Worker

Copy this example, then run the following in the copy with Node 26.14, npm and the arm64 Linux musl build of `@node-rs/argon2`.

```sh
npm install
npm run assets -- /path/to/argon2.linux-arm64-musl.node
npm run dev
```

Request `/argon2/hash?password=example` on the local server to hash a sample string. The Worker bundles the add-on and its WebAssembly runtime as modules, so it needs no static assets binding.
