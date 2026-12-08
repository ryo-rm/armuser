// A run handed from one build to another through its core file (include/armuser/diagnostics.h, "Starting from a core file"): the native layer
// writes the core of a program after some instructions and the plain 32-bit module goes on from it, then the other way round. Each way, the output
// before the core and the output after it make the output recorded from Linux (tests/e2e/linux/expected).
// Usage: node tests/e2e/core/across.mjs RUN ROOT PROGRAM EXPECTED INSTRUCTIONS DIR MODULE
// RUN is run_linux of the native build (its --stop-at and --from-core), ROOT the directory root.cmake made, DIR a directory for the core files and
// MODULE the plain module armuser_linux.wasm that the wasm32 build writes.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { drive, run, start } from '@armuser/linux';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';

const [RUN, ROOT, NAME, EXPECTED, CUT, DIR, MODULE] = process.argv.slice(2);
if (!MODULE) {
  process.stderr.write('usage: across.mjs RUN ROOT PROGRAM EXPECTED INSTRUCTIONS DIR MODULE\n');
  process.exit(2);
}
if (!fs.existsSync(MODULE)) {
  process.stderr.write(`${MODULE}: no such file: build the wasm32 preset first (cmake --build --preset wasm32)\n`);
  process.exit(1);
}
const expected = fs.readFileSync(EXPECTED, 'utf8');
const decoder = new TextDecoder();
// A host on ROOT whose standard output and error go to one string, as run_linux keeps them, with an empty standard input.
function host() {
  const printed = { text: '' };
  const put = (chunk) => { printed.text += decoder.decode(chunk, { stream: true }); };
  const stdin = fs.openSync('/dev/null', 'r');
  return { host: nodeHost({ root: ROOT, stdin, stdout: put, stderr: put }), printed, stdin };
}
const ending = (o) => (o.kind === 'exit' ? `exit ${o.code}\n` : o.kind === 'signal' ? `stopped: the program was killed by signal ${o.signo}\n` : `stopped: ${o.message ?? o.kind}\n`);
let failed = false;
function check(way, output) {
  if (output === expected) return;
  let at = 0;
  while (at < output.length && output[at] === expected[at]) at++;
  process.stderr.write(`${NAME} ${way}: the output differs from the recorded one at ${at}\nrecorded: ${JSON.stringify(expected.slice(at, at + 80))}\nhanded:   ${JSON.stringify(output.slice(at, at + 80))}\n`);
  failed = true;
}
const loaded = moduleOptions(MODULE);

// Native to wasm32.
{
  const core = path.join(DIR, `${NAME}.native.core`);
  const stopped = spawnSync(RUN, [ROOT, NAME, EXPECTED, '--stop-at', CUT, core], { stdio: 'inherit' });
  if (stopped.status !== 0) throw new Error(`run_linux --stop-at ended with ${stopped.status}`);
  const before = fs.readFileSync(`${core}.out`, 'utf8'), fd = fs.openSync(core, 'r');
  const read = (offset, length) => {
    const bytes = new Uint8Array(length);
    if (fs.readSync(fd, bytes, 0, length, offset) !== length) throw new Error('the core file ends early');
    return bytes;
  };
  const h = host();
  const outcome = await run({ ...loaded, core: { size: fs.fstatSync(fd).size, read }, host: h.host });
  h.host.dispose();
  fs.closeSync(fd);
  check('from the native build to wasm32', before + h.printed.text + ending(outcome));
}

// wasm32 to native.
{
  const core = path.join(DIR, `${NAME}.wasm32.core`);
  const h = host();
  const session = await start({ ...loaded, elf: fs.readFileSync(path.join(ROOT, 'bin', NAME)), argv: [`/bin/${NAME}`], host: h.host });
  const outcome = await drive(session, { budget: Number(CUT) });
  if (outcome.kind !== 'yield') throw new Error(`the program ended before ${CUT} instructions: ${outcome.kind}`);
  const fd = fs.openSync(core, 'w');
  const size = session.writeCore(100, (offset, bytes) => void fs.writeSync(fd, bytes, 0, bytes.length, Number(offset)));
  fs.ftruncateSync(fd, Number(size));
  fs.closeSync(fd);
  session.free();
  h.host.dispose();
  fs.writeFileSync(`${core}.out`, h.printed.text);
  const resumed = spawnSync(RUN, [ROOT, NAME, EXPECTED, '--from-core', core], { stdio: 'inherit' });
  if (resumed.status !== 0) {
    process.stderr.write(`${NAME} from wasm32 to the native build: run_linux --from-core ended with ${resumed.status}\n`);
    failed = true;
  }
}
process.exit(failed ? 1 : 0);
