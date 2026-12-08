#!/usr/bin/env node
// node packages/linux/dist/host-node/run.js [--root DIR] [--env NAME=VALUE]... [--memory SIZE] [--argv0 NAME] [--memory-report] [--first-touch FILE] [--first-touch-calls FILE] [--first-touch-frames N] [--module FILE] [--jit THRESHOLD] [--jit-max-code-bytes N] [--aot FILE]... [--aot-record FILE [--aot-max-pages N] [--aot-max-bytes N]] [--jit-stats] [--core FILE] (ELF args... | --from-core FILE)
// Runs an AArch64 Linux program, static or dynamically linked (its libraries are files of DIR). ELF is a file of this machine. DIR is the directory the guest sees as "/". Without --root the guest sees no files.
// The exit status is the guest's. A guest that a signal killed exits with 128 plus the signal, as a shell reports it (a fault that the guest does not handle
// is the kill by SIGSEGV and the like: 139). The statuses of docker run, env and timeout otherwise: 125 for a failure of armuser itself (a usage error, a root
// that is not there, a stop such as something not implemented or a failure of the host: it prints "armuser: " and the reason to stderr), 126 for a program that
// cannot be run (not an ELF file, a kind this build does not run), 127 for a program that is not there.
// The guest starts with an empty environment (no PATH, no HOME): --env NAME=VALUE gives it one variable, and may be repeated. --memory SIZE sets the guest memory: bytes, or a number with K, M or G of 1024, 1 MiB to 1 TiB
// (default 64M: a larger program is killed by the out-of-memory stop). --argv0 NAME is the name the program is started as (argv[0]; default the path of ELF on this
// machine), the path it has in DIR for a program that looks at it.
// --memory-report prints, to stderr when the run is over, the mappings of every process in the layout of /proc/PID/smaps and the totals (linux.h, "Memory report").
// --first-touch FILE records the first touch of every page of guest memory (the run is slower) and writes the pages per call chain to FILE as folded stacks,
// the lines "frame;frame;frame bytes" that flame-graph viewers read; --first-touch-calls FILE writes the bytes that mmap, brk and mremap asked for the same way;
// --first-touch-frames N sets the depth of a chain (default 32). Names come from the symbol tables of the ELF files the guest mapped.
// Compiled code needs a module built with it (--module; linux.h, "Compiled code"). --jit THRESHOLD compiles a page into WebAssembly after THRESHOLD entries
// (0: at the first), and --jit-max-code-bytes N stops compiling once the live compiled pages of a process hold N bytes. --aot-record FILE writes the pages
// compiled, when the run is over, to FILE as one bundle module (packAot of @armuser/core); it needs --jit. --aot-max-pages N and --aot-max-bytes N bound each
// module; when that makes more than one, they are the files FILE with -0, -1, ... before the extension. --aot FILE runs the code of the bundle module FILE,
// with or without --jit, and may be repeated; a file that is no bundle, or one made for another build, is refused. A page that two files hold runs from the
// first. A run with --aot and --aot-record records only the pages the files given lack, so runs of several programs gather as files. --jit-stats prints
// the counters of compiled code (Session.jitStats) to stderr as one JSON line when the run is over. --core FILE writes the ELF core file of the program
// to FILE when a signal whose default action dumps core kills it (Session.writeCore), which a debugger opens with ELF.
// --from-core FILE starts the program from the ELF core file FILE in place of ELF and its arguments, which the core holds (start with core; diagnostics.h,
// "Starting from a core file"): a core that armuser wrote goes on where it was written, and the pages of the file are read when the guest touches them.
// Options end at ELF: what follows is the guest's argument list, flags included. --opt=value is --opt value.
// --module FILE (or the environment variable ARMUSER_MODULE) runs the module FILE, a plain armuser_linux.wasm. The default is
// dist/armuser_linux.wasm of the package (the wasm32 build writes it in a checkout: cmake --build --preset wasm32 --target armuser_package).
// @armuser/linux has this script as its one command, "armuser", which npx @armuser/linux runs. --help prints the usage.
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { parseArgs, type ParseArgsOptionsConfig } from 'node:util';
import { packAot, type AotPage } from '@armuser/core';
import { ArmuserError, run, type RunOutcome, type Session } from '../armuser.js';
import { foldedStacks, memoryReportText, symbolizer } from '../memory.js';
import { moduleOptions, nodeHost } from './host.js';

const USAGE = 'usage: armuser [--root DIR] [--env NAME=VALUE]... [--memory SIZE] [--argv0 NAME] [--memory-report] [--first-touch FILE] [--first-touch-calls FILE] [--first-touch-frames N] [--module FILE]'
  + ' [--jit THRESHOLD] [--jit-max-code-bytes N] [--aot FILE]... [--aot-record FILE [--aot-max-pages N] [--aot-max-bytes N]] [--jit-stats] [--core FILE] (ELF args... | --from-core FILE)\n';
const OPTIONS = {
  root: { type: 'string' }, env: { type: 'string', multiple: true, default: [] }, memory: { type: 'string', default: '64M' }, argv0: { type: 'string' },
  'memory-report': { type: 'boolean', default: false }, 'first-touch': { type: 'string' }, 'first-touch-calls': { type: 'string' },
  'first-touch-frames': { type: 'string', default: '32' }, module: { type: 'string' }, help: { type: 'boolean', short: 'h' },
  jit: { type: 'string' }, 'jit-max-code-bytes': { type: 'string' }, aot: { type: 'string', multiple: true, default: [] }, 'aot-record': { type: 'string' }, 'aot-max-pages': { type: 'string' }, 'aot-max-bytes': { type: 'string' }, 'jit-stats': { type: 'boolean', default: false }, core: { type: 'string' }, 'from-core': { type: 'string' },
} satisfies ParseArgsOptionsConfig;
// What a run ended with, as the exit status of this command. An outcome is the RunOutcome of the API (armuser.ts): the guest's own code, 128 plus the number of
// the signal that killed it, and 125 for a stop (or a run that did not end). An ArmuserError that start throws for a program it cannot run is 126, any other error 125.
const STATUS_OWN_FAILURE = 125, STATUS_CANNOT_RUN = 126, STATUS_NOT_FOUND = 127;
function exitStatus(outcome: RunOutcome): number {
  switch (outcome.kind) {
    case 'exit': return outcome.code;
    case 'signal': return 128 + outcome.signo;
    default: return STATUS_OWN_FAILURE;
  }
}
const cannotRun = (error: ArmuserError): boolean => error.code === 'ERR_ARMUSER_FORMAT' || error.code === 'ERR_ARMUSER_UNIMPL';
const usage: () => never = () => {
  process.stderr.write(USAGE);
  process.exit(STATUS_OWN_FAILURE);
};
// The size of --memory in bytes, or null: bytes or a number of K, M or G of 1024, from 1 MiB to 1 TiB. The loader takes whole MiB.
function memoryBytes(text: string): number | null {
  const m = /^(\d+)([bkmg]?)$/i.exec(text);
  if (m === null) return null;
  const bytes = BigInt(m[1]) * { '': 1n, b: 1n, k: 1024n, m: 1n << 20n, g: 1n << 30n }[m[2].toLowerCase() as '' | 'b' | 'k' | 'm' | 'g'];
  return bytes % (1n << 20n) === 0n && bytes >= 1n << 20n && bytes <= 1n << 40n ? Number(bytes) : null;
}
// An option that takes a value takes the next word whatever it begins with ("--argv0 -sh", the name of a login shell): parseArgs refuses a value
// that begins with a dash unless it is written "--argv0=-sh", so the words before ELF are put in that form first.
const given = process.argv.slice(2), argv = [];
for (let i = 0; i < given.length; i++) {
  const word = given[i];
  if (/^--[^=]+$/.test(word) && (OPTIONS as ParseArgsOptionsConfig)[word.slice(2)]?.type === 'string' && i + 1 < given.length) {
    argv.push(`${word}=${given[++i]}`);
    continue;
  }
  argv.push(word);
  if (word === '--' || !word.startsWith('-') || word === '-') {
    argv.push(...given.slice(i + 1));
    break;
  }
}
// A first lenient pass finds where ELF is (parseArgs has no stop at the first positional); the strict one parses what comes before.
const at = parseArgs({ args: argv, options: OPTIONS, strict: false, allowPositionals: true, tokens: true }).tokens.find((t) => t.kind === 'positional')?.index ?? argv.length;
let values;
try {
  ({ values } = parseArgs({ args: argv.slice(0, at), options: OPTIONS, strict: true, allowPositionals: false }));
} catch (e) {
  process.stderr.write(`armuser: ${(e as Error).message}\n`);
  usage();
}
if (values.help) {
  process.stdout.write(USAGE);
  process.exit(0);
}
const args = argv.slice(at);
const { root, env, argv0, 'memory-report': report, 'first-touch': touchFile, 'first-touch-calls': callsFile } = values;
const frames = Number(values['first-touch-frames']), memorySize = memoryBytes(values.memory);
const { aot: aotFiles, 'aot-record': recordFile, 'jit-stats': jitStats, core: coreFile, 'from-core': fromCore } = values;
// A whole number written in decimal digits, at most max, or null.
const whole = (text: string | undefined, max: number): number | null => (text !== undefined && /^\d+$/.test(text) && Number(text) <= max ? Number(text) : null);
const maxPages = whole(values['aot-max-pages'], Number.MAX_SAFE_INTEGER), maxBytes = whole(values['aot-max-bytes'], Number.MAX_SAFE_INTEGER);
const threshold = whole(values.jit, 0xffffffff), maxCodeBytes = whole(values['jit-max-code-bytes'], Number.MAX_SAFE_INTEGER);
// A variable is NAME=VALUE with a name: the other forms are a typo that would give the guest nothing.
if (!Number.isInteger(frames) || frames < 1 || frames > 128 || memorySize === null
  || (values.jit !== undefined && threshold === null) || (recordFile !== undefined && values.jit === undefined)
  || (maxPages !== null ? maxPages < 1 : values['aot-max-pages'] !== undefined) || (maxBytes !== null ? maxBytes < 1 : values['aot-max-bytes'] !== undefined)
  || (recordFile === undefined && (values['aot-max-pages'] !== undefined || values['aot-max-bytes'] !== undefined)) || (values['jit-max-code-bytes'] !== undefined && (maxCodeBytes === null || values.jit === undefined))
  || env.some((e) => !/^[^=]+=/.test(e)) || (fromCore === undefined ? args.length === 0 : args.length !== 0 || env.length !== 0 || argv0 !== undefined)) usage();
// A file or a directory the command line names that is not there is the user's mistake, not a failure of the program: one line and a status, no stack.
const missing: (what: string, e: unknown, status?: number) => never = (what, e, status = STATUS_OWN_FAILURE) => {
  process.stderr.write(`armuser: ${what}: ${(e as NodeJS.ErrnoException).code === 'ENOENT' ? 'no such file or directory' : (e as NodeJS.ErrnoException).code === 'ENOTDIR' ? 'not a directory' : (e as NodeJS.ErrnoException).message}\n`);
  process.exit(status);
};
let elf;
try {
  elf = fromCore === undefined ? fs.readFileSync(args[0]) : undefined;
} catch (e) {
  const code = (e as NodeJS.ErrnoException).code;
  let status = STATUS_OWN_FAILURE;
  if (code === 'ENOENT' || code === 'ENOTDIR') status = STATUS_NOT_FOUND;
  else if (code === 'EACCES' || code === 'EISDIR') status = STATUS_CANNOT_RUN;
  missing(args[0], e, status);
}
let realRoot;
try {
  realRoot = root === undefined ? undefined : fs.realpathSync(root);
  if (realRoot !== undefined && !fs.statSync(realRoot).isDirectory()) throw Object.assign(new Error('not a directory'), { code: 'ENOTDIR' });
} catch (e) {
  missing(`--root ${root}`, e);
}
// The bytes of a file the guest mapped, for the names of its functions: the program is the file given here, any other path is a file of the guest's root.
// The guest chose the name and may have put anything there since: only a regular file of the root, of a size an ELF file has, is read.
const SYMBOL_FILE_MAX = 1 << 30;
const readFile = (name: string): Uint8Array | null => {
  if (elf !== undefined && name === args[0]) return elf;
  if (realRoot === undefined || !name.startsWith('/')) return null;
  let fd;
  try {
    const real = fs.realpathSync(path.join(realRoot, name));
    if (!real.startsWith(realRoot.endsWith(path.sep) ? realRoot : realRoot + path.sep)) return null;
    // O_NONBLOCK: the open of a FIFO would wait for a writer.
    fd = fs.openSync(real, fs.constants.O_RDONLY | (fs.constants.O_NOFOLLOW ?? 0) | (fs.constants.O_NONBLOCK ?? 0));
    const st = fs.fstatSync(fd);
    return st.isFile() && st.size <= SYMBOL_FILE_MAX ? fs.readFileSync(fd) : null;
  } catch {
    return null;
  } finally {
    if (fd !== undefined) fs.closeSync(fd);
  }
};
// The bundle modules of --aot, compiled here: the run reads their indices and refuses one of another build.
const aot = aotFiles.length === 0 ? undefined : aotFiles.map((file) => {
  try {
    return new WebAssembly.Module(fs.readFileSync(file));
  } catch (e) {
    return missing(`--aot ${file}`, e instanceof WebAssembly.CompileError ? new Error(`not a WebAssembly module: ${e.message}`) : e);
  }
});
const pages: AotPage[] = [];
const aotRecord = recordFile === undefined ? undefined : (page: AotPage): void => void pages.push(page);
// The pages the run compiled, as one bundle module, to the file of --aot-record.
const packed = (): void => {
  if (recordFile === undefined) return;
  const bundles = packAot(pages, { maxPages: maxPages ?? undefined, maxBytes: maxBytes ?? undefined });
  if (bundles.length === 0) process.stderr.write(`armuser: --aot-record ${recordFile}: no page was compiled\n`);
  const { dir, name, ext } = path.parse(recordFile);
  bundles.forEach((bundle, i) => fs.writeFileSync(bundles.length === 1 ? recordFile : path.join(dir, `${name}-${i}${ext}`), bundle));
};
// The core file of the process a signal killed, to the file of --core: the pieces at their offsets, so a file system with holes keeps the zeros as holes.
// The signals whose default action dumps core (signal(7)); the layer itself dumps none, so the flag of wait(2) is not set (linux.h).
const CORE_SIGNALS = new Set(['SIGQUIT', 'SIGILL', 'SIGTRAP', 'SIGABRT', 'SIGBUS', 'SIGFPE', 'SIGSEGV', 'SIGXCPU', 'SIGXFSZ', 'SIGSYS']);
const dumps = (outcome: RunOutcome): outcome is Extract<RunOutcome, { kind: 'signal' }> => coreFile !== undefined && outcome.kind === 'signal' && CORE_SIGNALS.has(outcome.signal);
const dumped = (session: Session, outcome: RunOutcome): void => {
  if (coreFile === undefined || !dumps(outcome)) return;
  const fd = fs.openSync(coreFile, 'w');
  try {
    const size = session.writeCore(outcome.pid, (offset, bytes) => void fs.writeSync(fd, bytes, 0, bytes.length, Number(offset)));
    fs.ftruncateSync(fd, Number(size));
  } finally {
    fs.closeSync(fd);
  }
};
const ended = async (session: Session, outcome: RunOutcome): Promise<void> => {
  dumped(session, outcome);
  packed();
  if (jitStats) process.stderr.write(JSON.stringify(session.jitStats()) + '\n');
  if (report) process.stderr.write(memoryReportText(session.memoryReport()));
  const touch = session.firstTouch();
  if (touch === null) return;
  const symbolize = symbolizer(session.memoryReport(), readFile);
  if (touchFile) fs.writeFileSync(touchFile, foldedStacks(touch, symbolize));
  if (callsFile) fs.writeFileSync(callsFile, foldedStacks(touch, symbolize, { kinds: ['mmap', 'brk', 'mremap'] }));
  if (touch.droppedEvents !== 0) process.stderr.write(`armuser: the record of first touches is full: ${touch.droppedEvents} events (${touch.droppedBytes} bytes) are in no chain\n`);
};
const wanted = touchFile !== undefined || callsFile !== undefined;
// The identity of a file the guest opened (NodeHostOptions.fileIdentity): its device, its inode and its time of birth, where the file system keeps one,
// hashed into 1 through 2^64 - 2. It tells another file at the same path from the one a core named (a file of another device with the same inode number,
// or one made after it was removed), so that a run started from a core reads its pages from the file it mapped or stops.
const fileIdentity = (fd: number): bigint => {
  const st = fs.fstatSync(fd, { bigint: true });
  const digest = createHash('sha256').update(`${st.dev}:${st.ino}:${st.birthtimeNs}`).digest();
  return 1n + (digest.readBigUInt64LE(0) % 0xffff_ffff_ffff_fffen);
};
const host = nodeHost({ root, fileIdentity });
// The loader takes the bytes of a plain module or the URL of the Emscripten glue; fetch reads no file path.
const moduleFile = values.module ?? process.env.ARMUSER_MODULE;
let loaded;
try {
  loaded = moduleOptions(moduleFile);
} catch (e) {
  missing(moduleFile === undefined ? 'the module' : `the module ${moduleFile}`, e);
}
// The core file of --from-core, read where the run asks: it stays open for as long as the run reads pages from it.
let core;
if (fromCore !== undefined) {
  try {
    const fd = fs.openSync(fromCore, 'r');
    const st = fs.fstatSync(fd);
    // The dump of --core truncates its file: the file of --from-core, by any of its names, would lose the pages the run has yet to read from it.
    let out;
    try {
      out = coreFile === undefined ? undefined : fs.statSync(coreFile, { throwIfNoEntry: false });
    } catch (e) {
      missing(`--core ${coreFile}`, e);
    }
    if (out !== undefined && out.dev === st.dev && out.ino === st.ino) {
      process.stderr.write(`armuser: --core ${coreFile} names the file of --from-core\n`);
      process.exit(STATUS_OWN_FAILURE);
    }
    core = { size: st.size, read: (offset: bigint, length: number): Uint8Array => {
      const bytes = new Uint8Array(length);
      if (fs.readSync(fd, bytes, 0, length, offset) !== length) throw new Error(`--from-core ${fromCore}: the file ends early`);
      return bytes;
    } };
  } catch (e) {
    missing(`--from-core ${fromCore}`, e);
  }
}
let outcome;
try {
  const common = { ...loaded, memoryBytes: memorySize, host, firstTouchFrames: wanted ? frames : 0,
    jit: threshold === null ? undefined : { threshold, maxCodeBytes: maxCodeBytes ?? 0 }, aot, aotRecord, ended: report || wanted || jitStats || recordFile !== undefined || coreFile !== undefined ? ended : undefined };
  outcome = await run(core !== undefined ? { ...common, core } : { ...common, elf: elf!, argv: argv0 === undefined ? args : [argv0, ...args.slice(1)], env });
} catch (e) {
  // The guest loader and the host, including the output files written at the end of a run.
  host.dispose();
  process.stderr.write(`armuser: ${e instanceof Error ? e.message : String(e)}\n`);
  process.exit(e instanceof ArmuserError && cannotRun(e) ? STATUS_CANNOT_RUN : STATUS_OWN_FAILURE);
}
host.dispose();   // what a run that a host failure ended left open would keep this process alive
// Built from the fields of the outcome: the layer's text is for people and nothing parses it.
if (outcome.kind === 'signal') process.stderr.write(`armuser: the program was killed by ${outcome.signal}${dumps(outcome) ? ` (core written to ${coreFile})` : ''}\n`);
else if (outcome.kind === 'stop') process.stderr.write(`armuser: ${outcome.message}\n`);
else if (outcome.kind !== 'exit') process.stderr.write('armuser: the run was not ended\n');
process.exitCode = exitStatus(outcome);
