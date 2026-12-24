# @armuser/core

[![@armuser/core on npm](https://img.shields.io/npm/v/@armuser/core?label=%40armuser%2Fcore)](https://www.npmjs.com/package/@armuser/core)
[![licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](https://github.com/ryo-rm/armuser/blob/main/LICENSE)
![WebAssembly](https://img.shields.io/badge/WebAssembly-654ff0)

The Arm CPU core of [armuser](https://github.com/ryo-rm/armuser) alone, as WebAssembly: decode and run AArch64, ARM and Thumb instructions in guest memory you map, with no operating system. An engine holds the guest memory and its decoded code; a cpu runs in it until an event (a system call, a host call, a fault, a breakpoint, the end of its budget) returns control to you. To run Linux programs, use [@armuser/linux](https://www.npmjs.com/package/@armuser/linux).

Install [@armuser/core from npm](https://www.npmjs.com/package/@armuser/core) with `npm install @armuser/core`. Tested in Node 24.19 and 26.

## AArch32

Every module runs ARM and Thumb. Select `core.newEngine({ architecture: "aarch32" })` and use `cpu.readAarch32()` and `cpu.writeAarch32(state)` for detached register copies. The same `jit` and `aot` options apply. A bundle for the other architecture gives `ERR_ARMUSER_MODULE`.

Data is little-endian. `SETEND BE` and writes setting CPSR.E stop with `AArch32 unsupported instruction`. Block events, memory hooks, system register traps and grouped compilation are unavailable.

## Code

Map memory, write two instructions, set a register and run until the system call:

```js
import fs from 'node:fs';
import { loadCore } from '@armuser/core';
const core = await loadCore({ module: fs.readFileSync(new URL(import.meta.resolve('@armuser/core/armuser_core.wasm'))) });
using engine = core.newEngine();
engine.map(0x400000n, 65536n, { read: true, write: true, execute: true });
const code = new DataView(new ArrayBuffer(8));
code.setUint32(0, 0x91000c20, true);   // add x0, x1, #3
code.setUint32(4, 0xd4002461, true);   // svc #0x123
engine.write(0x400000n, new Uint8Array(code.buffer));
using cpu = engine.newCpu();
cpu.state.setX(1, 10n);
cpu.state.pc = 0x400000n;
const ev = cpu.run();   // ev is { kind: 'syscall', imm: 0x123 }, and cpu.state.x(0) is 13n
```

`loadCore` takes the module as bytes, a URL, a `Response` or a compiled `WebAssembly.Module`. A `using` declaration releases each CPU and engine at scope exit. Both still support `free()`. The declarations document the engine, the cpu, its state and the events.

`@armuser/core/armuser_core_jit.wasm` also compiles the pages an engine runs often to WebAssembly (`newEngine({ jit })`) and records them (`aotRecord`). `threshold` sets the initial number of entries into a page at block boundaries before compilation (30000 by default, 0 to compile on the first entry). Except while recording ahead-of-time bundles or on shared-memory builds, the count doubles for every 32 pages the engine compiles since it last forgot its compiled code, up to 256 times `threshold` or 4294967295, whichever comes first. A low threshold can make compilation cost more than interpreting cold pages. `packAot` packs the records into bundle modules, which `@armuser/core/armuser_core_aot.wasm`, the core without the compiler, installs where nothing can be compiled (`newEngine({ aot })`). What compiled code costs, and where it can run, is under "Compiled code" in the README of [@armuser/linux](https://www.npmjs.com/package/@armuser/linux). The core, recording on one engine and installing on another:

```js
import fs from 'node:fs';
import { loadCore, packAot } from '@armuser/core';
const wasm = (name) => fs.readFileSync(new URL(import.meta.resolve(`@armuser/core/${name}`)));
// mov x0, #1000; loop: subs x0, x0, #1; b.ne loop; svc #0
const code = new Uint8Array(new Uint32Array([0xd2807d00, 0xf1000400, 0x54ffffe1, 0xd4000001]).buffer);
function runOn(engine) {
  engine.map(0x400000n, 65536n, { read: true, write: true, execute: true });
  engine.write(0x400000n, code);
  using cpu = engine.newCpu();
  cpu.state.pc = 0x400000n;
  return cpu.run();   // { kind: 'syscall', imm: 0 }
}
// Compile each page at its first entry, and record what was compiled.
const jit = await loadCore({ module: wasm('armuser_core_jit.wasm') });
const pages = [];
using recording = jit.newEngine({ jit: { threshold: 0 }, aotRecord: (page) => pages.push(page) });
runOn(recording);
console.log(recording.jitStats().pagesCompiled);   // 1
// Pack the pages and install them in a core that has no compiler.
const aot = await loadCore({ module: wasm('armuser_core_aot.wasm') });
using installed = aot.newEngine({ aot: packAot(pages).map((bytes) => new WebAssembly.Module(bytes)) });
runOn(installed);
console.log(installed.jitStats().aotMatches);   // 1
```

The same core is the C library `libarmuser_core.a` (headers `armuser/cpu.h` and `armuser/mem.h`), built from the [repository](https://github.com/ryo-rm/armuser).

## Licence

See `LICENSE` for the MIT licence. Include `THIRD-PARTY-NOTICES` with any copy of the module.
