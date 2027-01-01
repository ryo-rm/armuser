# @armuser/node-api

[![@armuser/node-api on npm](https://img.shields.io/npm/v/@armuser/node-api?label=%40armuser%2Fnode-api)](https://www.npmjs.com/package/@armuser/node-api)
[![licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](https://github.com/ryo-rm/armuser/blob/main/LICENSE)
![WebAssembly](https://img.shields.io/badge/WebAssembly-654ff0)

Load a Node add-on (a `.node` file built for arm64 Linux with musl) into an [armuser](https://github.com/ryo-rm/armuser) guest and call it from JavaScript as `require()` would, for a runtime that cannot load native code. The add-on's machine code runs in the guest and its Node-API calls are answered by JavaScript.

Install [@armuser/node-api from npm](https://www.npmjs.com/package/@armuser/node-api) with `npm install @armuser/node-api`. Tested in Node 24.19 and 26 and in workerd, the runtime of Cloudflare Workers. The package depends on [@armuser/linux](https://www.npmjs.com/package/@armuser/linux), whose `ffi` entry it uses.

## Code

```js
import fs from 'node:fs';
import { loadAddon } from '@armuser/node-api';
const argon2 = await loadAddon(fs.readFileSync('argon2.linux-arm64-musl.node'));   // the exports object of the add-on
```

In a worker the bytes are an import of the file (Wrangler imports a name that ends in `.bin` as bytes): `import addon from './argon2.bin'; const argon2 = await loadAddon(addon);`. The package brings musl, its own guest layer and the module of `@armuser/linux`, and the add-on's promises settle with nothing for you to call. A shared library that the add-on names and the package does not hold (`libstdc++`, `libgcc_s`) is a file of the guest: `loadAddon(addon, { files: { '/usr/lib/libstdc++.so.6': bytes } })`. Before a guest starts, every such library that is needed and not given rejects at once, named as a path of `files`, with an `ArmuserError` of code `ERR_ARMUSER_STATE`. `unloadAddon(argon2)` ends the guest.

An add-on's methods can return promises. If the top-level export itself has a `then` method or accessor, `loadAddon` closes the guest and rejects with `ERR_ARMUSER_STATE`. Use the synchronous `require(path)` on a guest from `start` to receive that export directly. Use the same entry for a Proxy that changes the value of `then` between reads. With `using guest = await start(options)`, scope exit runs the guest's cleanup hooks and finalizers.

`start` accepts [inherited descriptors](https://github.com/ryo-rm/armuser/blob/main/packages/linux/README.md#inherited-descriptors) in `fds` before `stdioPty` replaces the standard streams. With `const node = await start(options)`, use `node.guest.ptyMaster` to read or change the terminal settings. Omit both options from `restore`.

`start` and `restore` are the lower entry: several add-ons in one guest, another host, snapshots and the stepping of the guest. The declarations document them, `NodeApiGuest` and the limits. Which add-ons of Node's own tests (`test/js-native-api` and `test/node-api`) pass, and why the others fail, is the table of `packages/node-api/test/node_tests.test.ts` in the repository.

## Licence

Armuser's code is licensed under the MIT licence in `LICENSE`. See `THIRD-PARTY-NOTICES` for the Node.js headers used to generate `libnode_api.so`.

`dist/ld-musl-aarch64.so.1.bin` is the C library and dynamic linker from Alpine's AArch64 `musl-1.2.6-r5` package. Musl's MIT licence and component notices are in `dist/ld-musl-aarch64.so.1.COPYRIGHT`. Alpine built this binary with GCC 15.2.0 and linked compiler runtime code into it. [Alpine build recipe](https://github.com/alpinelinux/aports/blob/8f79d39391b46d6dbf1800fb68b8212a21d5ee2e/main/musl/APKBUILD) · [Alpine build log](https://build.alpinelinux.org/buildlogs/build-3-24-aarch64/main/musl/musl-1.2.6-r5.log)

The complex multiplication routines and the AArch64 floating-point exception handler and machine definitions are under GPL-3.0-or-later with the GCC Runtime Library Exception 3.1. The exception permits distributing compiled runtime code combined with independent modules under terms compatible with those modules when all target code comes from eligible compilation processes. [Complex multiplication](https://github.com/gcc-mirror/gcc/blob/releases/gcc-15.2.0/libgcc/libgcc2.c) · [Exception handler](https://github.com/gcc-mirror/gcc/blob/releases/gcc-15.2.0/libgcc/config/aarch64/sfp-exceptions.c) · [Machine definitions](https://github.com/gcc-mirror/gcc/blob/releases/gcc-15.2.0/libgcc/config/aarch64/sfp-machine.h) · [GPLv3](https://www.gnu.org/licenses/gpl-3.0.html) · [GCC Runtime Library Exception 3.1](https://www.gnu.org/licenses/gcc-exception-3.1.html)

The linked software floating-point arithmetic, comparisons and conversions, their shared arithmetic headers and `longlong.h` are under LGPL-2.1-or-later. Their notices expressly permit linking the compiled code with other programs and distributing those combinations without restrictions arising from use of those files. [GCC 15.2.0 soft-fp sources](https://github.com/gcc-mirror/gcc/tree/releases/gcc-15.2.0/libgcc/soft-fp) · [Linking permission](https://github.com/gcc-mirror/gcc/blob/releases/gcc-15.2.0/libgcc/soft-fp/addtf3.c) · [longlong.h](https://github.com/gcc-mirror/gcc/blob/releases/gcc-15.2.0/include/longlong.h) · [LGPL 2.1](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html)
