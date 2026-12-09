# @armuser/core

[![@armuser/core on npm](https://img.shields.io/npm/v/@armuser/core?label=%40armuser%2Fcore)](https://www.npmjs.com/package/@armuser/core)
[![licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](https://github.com/ryo-rm/armuser/blob/main/LICENSE)
![WebAssembly](https://img.shields.io/badge/WebAssembly-654ff0)

The AArch64 CPU core of [armuser](https://github.com/ryo-rm/armuser) alone, as WebAssembly: decode and run arm64 instructions in guest memory you map, with no operating system. An engine holds the guest memory and its decoded code; a cpu runs in it until an event (a system call, a host call, a fault, a breakpoint, the end of its budget) returns control to you. To run Linux programs, use [@armuser/linux](https://www.npmjs.com/package/@armuser/linux).

Install [@armuser/core from npm](https://www.npmjs.com/package/@armuser/core) with `npm install @armuser/core`. Tested in Node 24.19 and 26.

## Code

Map memory, write two instructions, set a register and run until the system call:

```js
import fs from 'node:fs';
import { loadCore } from '@armuser/core';
const core = await loadCore({ module: fs.readFileSync(new URL(import.meta.resolve('@armuser/core/armuser_core.wasm'))) });
const engine = core.newEngine();
engine.map(0x400000n, 65536n, { read: true, write: true, execute: true });
const code = new DataView(new ArrayBuffer(8));
code.setUint32(0, 0x91000c20, true);   // add x0, x1, #3
code.setUint32(4, 0xd4002461, true);   // svc #0x123
engine.write(0x400000n, new Uint8Array(code.buffer));
const cpu = engine.newCpu();
cpu.state.setX(1, 10n);
cpu.state.pc = 0x400000n;
const ev = cpu.run();   // ev is { kind: 'syscall', imm: 0x123 }, and cpu.state.x(0) is 13n
```

`loadCore` takes the module as bytes, a URL, a `Response` or a compiled `WebAssembly.Module`. The declarations document the engine, the cpu, its state and the events.

`@armuser/core/armuser_core_jit.wasm` also compiles the pages an engine runs often to WebAssembly (`newEngine({ jit })`) and records them (`aotRecord`); `packAot` packs the records into bundle modules, which `@armuser/core/armuser_core_aot.wasm`, the core without the compiler, installs where nothing can be compiled (`newEngine({ aot })`). The repository's README, under "Compiled code", has the code and what it costs.

The same core is the C library `libarmuser_core.a` (headers `armuser/cpu.h` and `armuser/mem.h`), built from the [repository](https://github.com/ryo-rm/armuser).

## Licence

MIT, see `LICENSE`, whose third-party notices (the Rust runtime libraries, Arm's BSD notice for the encoding table) go with any copy of the module.
