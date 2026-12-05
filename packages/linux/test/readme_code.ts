import fs from 'node:fs';
import { run } from '@armuser/linux';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
const host = nodeHost({ root: 'DIR' });
const r = await run({ ...moduleOptions(), elf: fs.readFileSync('program'), argv: ['program'], host });
host.dispose();   // closes what a run ended by a host failure left open, which would keep the process alive
// r is { kind: 'exit', code }, { kind: 'signal', signal, ... } or { kind: 'stop', reason, message, ... }
// Above this line is the code of README.md, word for word; the test reads what follows.
console.log(JSON.stringify(r));
