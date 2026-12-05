# Running an arm64 Linux program in Node

Copy this directory, then run the following in the copy with Node 24.19 or newer and npm. Use a statically linked arm64 Linux BusyBox binary for the example.

```sh
npm install
npm run program -- /path/to/busybox echo hello
```

The guest prints `hello`. For a dynamically linked program, add `--root DIR` before the program path and put its dynamic linker and libraries in `DIR`.
