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
// Above this line is the code of README.md, word for word; the test reads what follows.
export { cpu, ev };
