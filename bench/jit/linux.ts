// Run an AArch64 Linux program on a plain module with compiled code (cmake/compiled_modules.cmake) through the public options of @armuser/linux, and time it.
// Usage: node bench/jit/linux.ts --module FILE [--root DIR] [--jit THRESHOLD] [--record DIR] [--per N] [--aot FILE]... [--stats FILE] ELF args...
//   --record DIR packs the pages compiled (aotRecord, packAot of @armuser/core) when the run is over, at most N pages to a module (--per, default
//   no bound), and writes the modules to DIR as bundle-0.wasm, bundle-1.wasm, ... --aot FILE installs the bundle module FILE (aot); it may be repeated.
//   --stats FILE appends one JSON line per run: the wall time, the time to compile the installed modules, their bytes and the counters of
//   compiled code (Session.jitStats). The guest's output goes to this process's.
import fs from 'node:fs';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { packAot, type AotPage } from '../../packages/core/dist/core.js';
import { drive, start } from '../../packages/linux/dist/armuser.js';
import { nodeHost } from '../../packages/linux/dist/host-node/host.js';
import type { CompiledCodeOptions } from '../../packages/linux/dist/armuser.js';

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { module: { type: 'string' }, root: { type: 'string' }, jit: { type: 'string' }, record: { type: 'string' }, aot: { type: 'string', multiple: true, default: [] },
    per: { type: 'string' }, stats: { type: 'string' } },
});
if (values.module === undefined || positionals.length === 0) {
  process.stderr.write('usage: node bench/jit/linux.ts --module FILE [--root DIR] [--jit THRESHOLD] [--record DIR] [--per N] [--aot FILE]... [--stats FILE] ELF args...\n');
  process.exit(2);
}

const files = values.aot.map((f) => fs.readFileSync(f));
const t0c = performance.now();
const modules = files.map((b) => new WebAssembly.Module(b));
const aot = files.length === 0 ? null : { modules, bytes: files.reduce((n, b) => n + b.length, 0), compileMs: performance.now() - t0c };
const pages: AotPage[] = [];
const code: CompiledCodeOptions = {
  jit: values.jit === undefined ? undefined : { threshold: Number(values.jit) },
  aot: aot?.modules,
  aotRecord: values.record === undefined ? undefined : (page: AotPage): void => void pages.push(page),
};
const host = nodeHost({ root: values.root });
const t0 = performance.now();
const session = await start({ module: new Uint8Array(fs.readFileSync(values.module)), elf: new Uint8Array(fs.readFileSync(positionals[0])), argv: positionals, host, ...code });
const outcome = await drive(session);
const wallMs = performance.now() - t0;
const stats = session.jitStats();
session.free();
host.dispose();
if (values.record !== undefined) {
  fs.mkdirSync(values.record, { recursive: true });
  packAot(pages, { maxPages: values.per === undefined ? Infinity : Number(values.per) }).forEach((m, i) => fs.writeFileSync(path.join(values.record as string, `bundle-${i}.wasm`), m));
}
if (values.stats !== undefined) {
  fs.appendFileSync(values.stats, JSON.stringify({ wallMs: Math.round(wallMs), outcome: outcome.kind, ...(aot ? { aot: { modules: aot.modules.length, bytes: aot.bytes, compileMs: Math.round(aot.compileMs) } } : {}), stats }) + '\n');
}
process.exitCode = outcome.kind === 'exit' ? outcome.code : 125;
