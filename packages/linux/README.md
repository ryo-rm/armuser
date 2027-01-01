# @armuser/linux

[![@armuser/linux on npm](https://img.shields.io/npm/v/@armuser/linux?label=%40armuser%2Flinux)](https://www.npmjs.com/package/@armuser/linux)
[![licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](https://github.com/ryo-rm/armuser/blob/main/LICENSE)
![WebAssembly](https://img.shields.io/badge/WebAssembly-654ff0)

Run unmodified arm64 and 32-bit Arm Linux programs, static or dynamically linked, from JavaScript. This is the Linux user-mode layer of [armuser](https://github.com/ryo-rm/armuser), as one WebAssembly module (32-bit memory). The host supplies files, wall time, monotonic time and random bytes. The thread and process CPU clocks count one nanosecond per guest instruction. The package has a Node host (one directory of this machine is the guest's `/`) and an in-memory host (no Node API, virtual time).

Install [@armuser/linux from npm](https://www.npmjs.com/package/@armuser/linux) with `npm install @armuser/linux`. Tested in Node 24.19 and 26 and in workerd, the runtime of Cloudflare Workers. The default module interprets the instructions; two others also run guest code compiled to WebAssembly. It is not a whole Linux system: there is no kernel. A system call it does not have, and most options it does not have, fail with the errno a kernel without them gives. The run stops with a name where going on would compute something wrong.

## ARM EABI

The ELF file selects 32-bit Arm automatically in every module. Static and dynamically linked little-endian EABI (version 1 or later) programs run in ARM and Thumb state, hard-float or soft-float. The same `jit`, `aot` and recording options apply on both architectures. A bundle for the other architecture gives `ERR_ARMUSER_MODULE`.

For both ABIs, `uname` reports `aarch64` as the machine by default and `armv8l` with the `PER_LINUX32` personality.

The loader refuses EABI version 0. A dynamic segment needs an interpreter and the interpreter needs mapped program headers. Guest memory must end below the kuser page at `0xffff0000`. Big-endian data is unsupported. `SETEND BE` and writes setting CPSR.E stop with `AArch32 unsupported instruction`.

The run reports unsupported ARM EABI calls by number. It cannot switch ELF class at exec, use worker threads, group compiled pages, profile registers, collect first-touch frames or export a core file.

## Command

```sh
npx @armuser/linux --root DIR ./program args...
```

`./program` is a file of this machine; for a dynamically linked one, `DIR` holds its dynamic linker and libraries, such as an unpacked arm64 root file system of a distribution. `DIR` is the directory the guest sees as `/`; `--help` lists the options, and `--module FILE` (or the environment variable `ARMUSER_MODULE`) runs another build of the module. Installed, the command is `armuser`. The guest has 64 MiB and an empty environment unless the command says otherwise: `--memory SIZE` (a whole number of MiB from 1 MiB to 1 TiB, in bytes or with K, M or G), `--env NAME=VALUE` (repeatable), `--argv0 NAME`. The exit status is the guest's, 128 plus the signal for a guest a signal killed, a fault the guest does not handle is the kill by its signal (139 for a null dereference), 125 for a stop, a usage error or a missing root (the reason is printed), 126 for a program that cannot be run and 127 for one that is not there.

A process starts flat. On AArch64 the direct block starts at 64 KiB and spans `memoryBytes`. One free page separates it from lazy mappings above it, up to 2^47. The block holds the program, heap and stack. The loader leaves at least 48 MiB between a position-independent program and 64 MiB when the aligned image and that space fit below 64 MiB. Larger images start at the first aligned base. The interpreter, stack and mappings above the program limit heap growth.

A free `mmap` hint outside the guard gap gets its address. A low hint that needs lazy placement switches the process to paged. Examples include a large anonymous mapping, a guard page, a growing stack and a shared object. A fixed `MAP_GROWSDOWN` mapping there switches even when it replaces an existing mapping. A fixed private file mapping with whole pages past the end of the file switches if the direct block lacks free pages for the full mapping. In the page map those pages take no memory. Fixed mappings that need lazy pages at free low addresses, low shared objects, mappings across the boundary and fixed or `MREMAP_DONTUNMAP` moves involving low addresses also switch. Replacing program or interpreter pages, moving or unmapping part of the program, interpreter, heap or main stack, and extending the image or stack also switch. A same-size `mremap` without a move and a failed growth probe stay flat.

A paged process uses the page map throughout. Existing pages keep their addresses, contents and protections. Guest instructions now observe those protections even on previously direct pages. New anonymous pages take memory on first touch. A fixed move of private anonymous pages takes no extra guest pages. With `MREMAP_DONTUNMAP` the source stays mapped and private anonymous pages read back as zeros. Growth of a file-backed load segment continues at the next file offset. If the original file cannot be identified, accesses to the new pages give `SIGBUS`. `MADV_DONTNEED` reloads a private file mapping when the layer can reopen and identify the original file. A fork preserves the layout. A successful `execve` starts flat again.

Use `--direct-mmap` (or `directMmap: true` with `start` or `run`) to try the direct memory block for large private anonymous read/write mappings requested at address zero while flat. An eligible mapping that fits returns a lower guest address and takes its pages immediately, which can increase peak memory. Guest accesses inside the block can still succeed after `munmap`, and guest stores that rewrite code require instruction-cache maintenance. The option defaults to off. See [the placement contract in linux.h](https://github.com/ryo-rm/armuser/blob/main/include/armuser/linux.h).

## Code

To start a command and read its output as it writes it, `spawn` of `@armuser/linux/host-memory` runs a program of a memory file system in a new guest (no Node API, so it also runs in a worker). It returns at once an object with `stdout` and `stderr` as web `ReadableStream`s of bytes and `outcome`, a promise of how the run ended:

```js
import fs from 'node:fs';
import { moduleOptions } from '@armuser/linux/host-node';
import { MemoryFs, spawn } from '@armuser/linux/host-memory';
const root = new MemoryFs();
root.add('/program', 'file', { bytes: fs.readFileSync('program') });
const child = spawn({ ...moduleOptions(), fs: root, argv: ['/program'], stdin: new TextEncoder().encode('input\n') });
const [stdout, outcome] = await Promise.all([new Response(child.stdout).bytes(), child.outcome]);
// stdout is bytes; outcome is { kind: 'exit', code }, { kind: 'signal', ... }, { kind: 'stop', ... } or { kind: 'yield' } when the budget ended the run
```

The standard output of one command is a stream, and the standard input of another takes one, so commands are connected on the host with no shell, each in a guest and a root of its own. When the first ends, the second reads the end of file. When the second ends, the stream it reads is cancelled: that closes the read end of the pipe, so the first gets EPIPE and SIGPIPE at its next write and dies of it, as `yes | head` does under a shell. A command that never writes again is not ended by that; `await using` and `budget` end a command. Any web `TransformStream` (`CompressionStream`, `TextDecoderStream`) can sit between two commands. `child.kill(signal)` sends a signal to the command (SIGTERM by default) and aborting `signal` sends SIGTERM; a command that the signal does not end goes on. And `await using` sends SIGKILL to a command that is still running at the end of its scope, by an exception as well, and frees its guest. `outcome` resolves when the command ends, and what the command wrote stays readable. Here `sort` is given lines, its output is compressed by the platform, and `zcat` reads that and prints the sorted lines, given a static arm64 BusyBox:

```js
import fs from 'node:fs';
import { moduleOptions } from '@armuser/linux/host-node';
import { MemoryFs, spawn } from '@armuser/linux/host-memory';
const busybox = fs.readFileSync('busybox');
const command = (argv, stdin) => {
  const root = new MemoryFs();
  root.add('/bin', 'dir');
  root.add('/bin/busybox', 'file', { bytes: busybox });
  return spawn({ ...moduleOptions(), fs: root, argv: ['/bin/busybox', ...argv], stdin });
};
await using sort = command(['sort'], new TextEncoder().encode('pear\napple\npear\n'));
await using zcat = command(['zcat'], sort.stdout.pipeThrough(new CompressionStream('gzip')));
const output = await new Response(zcat.stdout).text();
```

A command that waits for a standard input with nothing in it, or for room in a full pipe, is not run and does not poll: nothing steps its guest until the stream moves. The guest runs in short slices, so that a signal sent to it acts within a few milliseconds even while it computes on, and commands that share an event loop take turns every 4 ms of run time. Each standard stream is a pipe of 65536 bytes: while that much of what a command wrote is unread, its next write waits, and then the whole write is taken, so a stream holds at most 65536 bytes plus one write of the command, in pieces of at most 65536 bytes. Its standard error goes to the console of the host and never makes the command wait, unless you pass `stderr: 'pipe'` (a stream that you must read, or the command stalls when it is full) or `'ignore'`. `stdin` may be bytes or a stream. The program is named by its path in the root (`argv[0]`, or `path`); the root may declare files by their size and bring their contents with `fetchFile`, as `memoryHost` does.
`await using` needs a runtime with explicit resource management; Wrangler's esbuild leaves it as it is when its target supports `using`, and lowers it otherwise.

A root stored with `armuser --root DIR --write-assets OUT` is read by `readRoot` of `@armuser/linux/assets`, which gives `fs` and `fetchFile`, from any web-standard fetch of the directory OUT: an object with a `fetch` method, such as a Workers assets binding, or a function from a URL to a promise of a `Response`. `OUT` is empty or a directory an earlier run wrote, and `readRoot` keeps every fetched file, including preloads, for the lifetime of the source object. Allow for all of them in the Worker’s memory limit. `spawn` fetches the program and its ELF interpreter before starting it. A Worker whose assets the platform serves itself serves these files to anyone who asks; the example sets `runWorkerFirst`.

```js
await readRoot(env.ASSETS)                              // a Worker's assets binding
await readRoot((url) => fetch(base + url.pathname))     // plain fetch, where base is the URL of the directory OUT
```

For control, use `run`, which resolves to the outcome alone and takes any host, or `start`, `step` and `drive` for a run in steps:

```js
import fs from 'node:fs';
import { run } from '@armuser/linux';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
using host = nodeHost({ root: 'DIR' });
const r = await run({ ...moduleOptions(), elf: fs.readFileSync('program'), argv: ['program'], host });
// r is { kind: 'exit', code }, { kind: 'signal', signal, ... } or { kind: 'stop', reason, message, ... }
```

`start` and `run` take `path`, a program of the guest, in place of `elf`, with `cwd`, `uid`, `gid` and `groups`.

The declarations (`armuser.d.ts`) document `start`, `step` and `drive` for a run in steps, snapshots, host calls (a guest that calls the embedder and is called by it) and the host interface.

Sessions, Node hosts and the process, libraries and callbacks from `@armuser/linux/ffi` support `using`. Declare the owner first so its handles are released before it.

In a worker, import `@armuser/linux/armuser_linux.wasm` and pass it as `module`, with `fingerprint` set to `moduleFingerprint` of `@armuser/linux/fingerprint` when the run takes snapshots (the fingerprint names the build in a snapshot, and with a `WebAssembly.Module` nothing else is checked against it, so `spawn` needs none); the repository's `examples/worker-server` and `examples/worker-command` are projects to copy.

## Record and replay

Wrap the host once for each run. Pass that object directly to `start`. Here `module` is the Linux module's bytes, `elf` is the guest executable and `host` supplies the live files, streams, clock and random bytes.

```js
import { start, drive, record, replay, restore, encodeTape, decodeTape } from '@armuser/linux';

const options = { module, elf, argv: ['/app'] };
const writer = record(host);
using first = await start({ ...options, host: writer });
const result = await drive(first);
const stream = encodeTape(writer.tape());

// The replay can use another engine and pointer width.
const reader = replay(await decodeTape(stream));
using second = await start({ ...options, host: reader });
const repeated = reader.play(second);
```

You can also call `first.step(budget)` yourself. For a whole run, use `await run({ ...options, host: writer })` and later `await run({ ...options, host: replay(writer.tape()) })` with the same total budget. A tape includes the steps through the call of `tape()`, including waits and fetch retries. `play(session)` runs the remaining steps, returns the last step or drive outcome (null for neither), and leaves the session available for inspection. It supplies every answer from the tape, checks the guest's writes byte for byte and drops them. It never opens files or sockets, sleeps, or calls a live host. Repeat final inspections that reach the host in the same order before freeing the replay session. For example, `writeCore` reads the clock. Use `profile({ raw: true })` to read a profile without opening symbol files.

Send signals, notify the session, write memory, change parked registers, hold and resume host calls, use a connection or operate `ptyMaster` between the recording's steps. Replay does this for you. For a device from `@armuser/linux/devices`, put the terminal on the live host with `withDevices` before calling `record`. Use `writer.terminal(device)` for `input`, `resize` and `advance`. The tape records these actions and supplies their effects through the recorded device answers and signals. Connection transfers are recorded when they reach the guest, after stream backpressure.

Write an answer register only when a host call returns a value, since an unchanged write still folds but any changed value must be replayed.

### Seeking and checkpoints

Call `session.step()` on a replay to run one recorded step. A smaller `step(budget)` can yield within that step. On a `hostcall` outcome, read `session.hostcall()` to see the arguments before the next step applies the recorded answer. You can return to the event loop between calls. Replay supplies recorded waits and file fetches when you step again.

Use `reader.play(session, target)` to advance to a target. For an independent session, `await reader.seekTo(options, target, checkpoints?)` starts with the same options without `host` and advances from the closest preceding checkpoint you supply or from the beginning. You can free a paused session or continue it with `step` or `play`.

- `{ step: n }` stops after `n` recorded steps, before any actions at that boundary. Step zero is the loaded program.
- `{ entry: i }` consumes the zero-based tape entry `i`. A host call stops at the first safe boundary after its answer. Calls in one system call, action or program load can share that boundary. A folded entry ends after the whole range.
- `{ instructions: n, pc }` stops after exactly `n` guest instructions. Both values are bigints. Omit `pc` to take the first matching count. The PC can distinguish a branch into the hostcall region from the parked call. The remaining budget of an interrupted step includes its outstanding scheduler charges.

Take checkpoints between steps while recording or replaying. For example, replace the code from `drive(first)` onward with these calls for a program whose first two steps yield.

```js
first.step(4096);
const saved = writer.checkpoint(first);
first.step(4096);
const next = writer.checkpoint(first, { previous: saved });
const reader = replay(writer.tape());
using back = await reader.seekTo(options, { step: 1 }, [saved, next]);
```

A checkpoint holds a session snapshot and the tape position, including any unfinished step or checksum. Keep it unchanged and outside the tape. It works with the same module build on any tape with the same header and entries through that position. A header or running checksum mismatch raises `ERR_ARMUSER_STATE`.

`writer.checkpoint(session)` and `reader.checkpoint(session)` start a chain with a full copy. With `{ previous }`, capture compares linear memory in 4096-byte pages and saves only pages that differ. `checkpoint.bytes` counts the memory bytes saved at this link. Reading `checkpoint.snapshot` assembles a full snapshot on demand.

You can pass just `next` to seek from it. It retains the earlier pages it needs even if you discard `saved`. Drop checkpoints from the tail to release their pages, or start a new chain and discard the old one.

To branch, give a fresh recording host the checkpoint snapshot directly. The new tape keeps the prefix and records your next steps in place of the old future.

```js
const branch = record(hostAtCheckpoint);
const point = reader.checkpoint(back);
using live = await restore({ module, host: branch, snapshot: point.snapshot });
live.step(4096);
const combined = branch.tape();
```

Supply the same host hooks and restore open descriptor numbers and offsets, file contents and metadata, clocks, streams, connections, device state and any core file backing the guest to their values at the branch point.

### Tape representation

**Tape format 4** is a structured-cloneable object with `format`, `header`, `entries` and `steps`. Interpreter, JIT and AOT runs on wasm32 and wasm64 can replay one another. Supply the target module and its own compiled code options to `start`. The header records the module version, counting version, program (ELF SHA-256, path or core size), arguments, environment, session settings, total budget of `run` and host hook names. The recording module's SHA-256 and width identify its origin. Give `start` the module's own `fingerprint` with a precompiled `WebAssembly.Module`. To restrict replay on the other width to one particular module, pass `{ otherWidthFingerprint: await fingerprint(otherModuleBytes) }` to `record`.

**Counting version 1** (`TAPE_COUNTING`) counts instructions as `armu_event.ran` does, across all guest processes and threads. System calls, host calls, faults, signals acted on and turns spent waiting cost another 1024 units of step budget each. These charges add no CPU time.

Entries are in call order. Each `step` number counts completed calls of `Session.step`, beginning at zero. A step entry holds the budget, connection state affecting sleep, outcome and charge. A step cut short by a branch also records its instruction limit. Consecutive hostcall steps with the same budget and connection state can share one entry. Its `count` and rolling `hash` cover every call's address, process, thread, charge and register arguments. Changes to parked registers carry the affected byte range. Memory reads by the embedder check the requested range and a checksum of the returned bytes. Memory writes keep the bytes written. A drive entry gives the result returned by the driver, which can end a wait with a stop. Host entries hold the function name, arguments (lengths for output buffers), result or error, returned bytes and any ioctl memory transfers. A `check` entry groups successful host operations that return no data. It holds a count and a rolling checksum of their names, arguments and outgoing bytes. A write returning a byte count keeps the exact request and count. Replay checks a folded range when it ends and reports its positions on divergence. The 32-bit checksums detect accidental differences and can collide. Each action records its arguments and result. Replay checks the cumulative instruction count and the selected program counter at the step boundary of each action and at the final `end` entry. A tape without this marker is incomplete.

`encodeTape(tape)` returns a readable byte stream of UTF-8 JSON lines. The first line holds `format`, `header` and `steps`. Each entry occupies one more line. A bigint is a decimal string under `$bigint` and a Uint8Array is an array of octets under `$bytes`. Pass the stream to `await decodeTape(stream)`. For gzip, use `packTape(tape)` and `await unpackTape(stream)`. These use the runtime's `CompressionStream` and `DecompressionStream`. Keep the tape unchanged until the stream finishes.

A directly supplied ELF is always identified by hash and supplied again at replay. To keep immutable copies of read data separately, pass a `Map<string, Uint8Array>` as the second argument of `packTape`. It stores each nonempty host read (including standard input, files opened by path and core ranges) by SHA-256 and writes a `$sha256` reference in the JSON. Supply the map to `unpackTape` as its second argument. It checks every referenced digest before replay. Keep tapes and their inputs private and use trusted inputs. They can contain file contents, terminal input, environment strings and random bytes.

An unexpected request, position, argument, result or unconsumed tail at `free` outside a paused replay raises `ArmuserError` with code `ERR_ARMUSER_DIVERGENCE`, the step, entry and both values. Incomplete tapes, unknown format or counting versions and missing or changed read data raise `ERR_ARMUSER_FORMAT`. A missing or mismatched module fingerprint raises `ERR_ARMUSER_FINGERPRINT`.

Format 4 starts from a program or core with one stepping thread. Guest threads and forked processes can run on that thread. Worker scheduling, abort deadlines, the reader grace timer and allocation failures cannot be reproduced. These cases, glue without a fingerprint, `ended` callbacks, and starting from a snapshot without a checkpoint or using a separate page source are unsupported (`ERR_ARMUSER_UNIMPL`). A module allocation can also fail directly with `ERR_ARMUSER_NOMEM`. Keep embedder actions between steps. JavaScript callbacks and event-loop timing are outside the tape.

## Small memory

Lazy restore: a compact snapshot (`session.compactSnapshot()` of a run started with `compactReserveBytes`) keeps the state of the layer apart from the guest pages, and `restore` begins with that kept memory alone. Demand paging: a page comes from the page source when the guest first touches it. In a worker the pages are fetched in parts (`readSnapshotParts` of `@armuser/linux/snapshot`), and `writeSnapshotParts` stores first the parts that one request touched first.

Resident limit (`residentLimitBytes` of `restore`, `session.setResidentLimit`): inside a step and at its end, pages that still equal the snapshot are evicted, and they come back when touched; no access fails or waits because of the limit. Pages the guest wrote stay resident unless swap is given, so without swap the resident bytes can stay above the limit. With `swapOut`, the layer can also evict pages the guest wrote by saving them to the store. Resident bytes can still exceed the limit after a step if a swap write fails or the step has to keep pages while it waits for a fetch.

`pageTier` of `@armuser/linux/snapshot` keeps the evicted pages compressed in the instance, within `budgetBytes` (their index included), before they go outside. Give its `pageSource` and `swapOut` to `restore`:

```js
const tier = pageTier({ source: compactPageSource(snapshot), budgetBytes: 16 << 20, outside });
const session = await restore({ module, host, snapshot, pageSource: tier.pageSource, swapOut: tier.swapOut, residentLimitBytes: 8 << 20 });
```

`outside` is `{ write(block, page, bytes), read(block, page) }` and is optional: without it the tier refuses what it has no room for, and those pages stay resident. The pages of a process that ended count against the budget until another writes over them. A `read` that returns `FETCH_FIRST` ends the step with a fetch; the `fetchPages` of `restore` then brings the bytes to where `read` finds them and returns `tier.pageSource(block, page, count)`. A fork reads the written pages at once, so a guest that forks needs a `read` that never returns it. `codec` replaces the built-in LZ4 block coder, for example with the synchronous deflate of `node:zlib`.

A snapshot of a run with a tier does not hold the pages the run wrote out. To restore one, note the block and page of each page `tier.swapOut` took and forget those of a call that returned false (they are resident again), store what `tier.pageSource` gives for them with the snapshot, and give those to the `swapOut` of the new tier before `restore`.

| Program | Guest memory held at most, at start | WebAssembly memory at start | Stored snapshot | WebAssembly memory at restore | Pages the first request brings in | WebAssembly memory at the end | Under a resident limit |
|---|---|---|---|---|---|---|---|
| busybox 1.37.0 (static), `nc` server, 16 MiB guest memory, in workerd, 2 requests | 4 MiB | 24 MiB | 2 MiB | 3 MiB | 100 | 9 MiB | none |
| Ruby 3.4.13 `TCPServer` server, 256 MiB guest memory, on Node, 51 requests | 24 MiB | 42 MiB | 15 MiB | 6 MiB | 400 | 15 MiB | limit 3 MiB, no swap: at most 6 MiB resident, 14 MiB at the end |

Each size and count is an upper bound that `examples/worker-server/test/memory.test.ts` and `examples/node-program/test/ruby_network.test.ts` of the repository assert on the wasm32 module, with the memory host and a page of 4 KiB; the WebAssembly memory is that of the module, without the JavaScript heap of the runtime. "At start" is the run from its start until every thread waits, where the snapshot is taken, in workerd for BusyBox and on Node for Ruby, with a reserve of 16 MiB for the kept state; the busybox guest is restored inside workerd from parts of 64 KiB.

This reduces what is brought into the instance, not what the program needs. WebAssembly memory grows and never shrinks, so the pages a program keeps in use, its working set, must fit in the memory the runtime gives an isolate. A program that keeps hundreds of MiB in use does not fit, however it is restored.

To see it for your program: `armuser --memory-report` prints the mappings of every process in the layout of `/proc/PID/smaps`, `armuser --first-touch FILE` writes the pages each call chain touched first as folded stacks, and from code `session.memoryReport()` and `session.firstTouch()` give the same, which `@armuser/linux/diagnostics` turns into text, and `session.pageSourceTotals()` counts what the page source brought in and evicted. To measure the table again, in a checkout of the repository run `pnpm --filter armuser-worker-server exec vitest run test/memory.test.ts` and read the line that begins with `measured:`.

To debug a crash, `armuser --core FILE` writes an ELF core file when a signal that dumps core kills the program, and `session.writeCore(pid, sink)` writes one between two steps. `lldb program -c FILE` opens it with the registers, the memory and a backtrace. A run can also start from a core file: `armuser --from-core FILE` or `start({ core })`. It brings pages in from the file as the program touches them. By default a core written by armuser preserves elapsed monotonic time and absolute deadlines. For older cores without elapsed time, the guest clock continues from the saved monotonic reading. With `monotonicPassthrough: true`, the guest reads the host monotonic clock unchanged, including after a snapshot restore or a core restart. Changing this option at core restart preserves the remaining time of interval timers. With passthrough enabled in both runs, `ITIMER_REAL` keeps its absolute host deadline.

## Threads on workers

For guest threads on an arm64 host, use Node 27 or later. On Node 26, start Node with `--wasm-wrapper-tiering-budget=1000000000`.

The default module runs every thread of the guest on the thread that steps. `armuser_linux_threads.wasm` is the same interpreter over a shared memory: worker threads of yours, attached to a session, run guest threads beside the stepping thread. It runs the interpreter; it has no compiled code. Load it instead of the default module for a multi-threaded guest that spends its time computing, in Node or in a browser; keep the default module for a reproducible run, for compact snapshots, and in workerd, which has no threads of its own. The guest is told of `processors` processors (1 to 64, default 1, and only this module takes more than 1), whatever the number of workers attached.

```js
// main.mjs
import fs from 'node:fs';
import { Worker } from 'node:worker_threads';
import { drive, start } from '@armuser/linux';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
const workers = Array.from({ length: 4 }, () => new Worker(new URL('./guest-worker.mjs', import.meta.url)));
using host = nodeHost({ root: 'DIR' });
const threadsModule = new URL(import.meta.resolve('@armuser/linux/armuser_linux_threads.wasm'));
using session = await start({ ...moduleOptions(threadsModule), elf: fs.readFileSync('program'), argv: ['program'], host, processors: 4 });
await session.attachWorkers(workers);
const r = await drive(session);
await session.detachWorkers();
await Promise.all(workers.map((w) => w.terminate()));
```

```js
// guest-worker.mjs
import '@armuser/linux/worker';
```

In a browser, the page must be cross-origin isolated (`Cross-Origin-Opener-Policy: same-origin` and `Cross-Origin-Embedder-Policy: require-corp`), and the session runs in a module worker, because the main thread of a page cannot block. That worker makes the workers of the guest:

```ts
// steps.ts, a module worker of the page
import { drive, start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
// The page serves dist/armuser_linux_threads.wasm of the package beside this script; start fetches it.
const module = new URL('./armuser_linux_threads.wasm', import.meta.url);
const elf = new Uint8Array(await (await fetch('program')).arrayBuffer());
// One worker for each core but the stepping thread's, at most 64.
const count = Math.min(64, Math.max(1, navigator.hardwareConcurrency - 1));
const workers = Array.from({ length: count }, () => new Worker(new URL('./guest-worker.ts', import.meta.url), { type: 'module' }));
using session = await start({ module, elf, argv: ['program'], host: memoryHost(), processors: count });
await session.attachWorkers(workers);
const r = await drive(session);
await session.detachWorkers();
for (const w of workers) w.terminate();
```

`guest-worker.ts` is the same one line. A worker is anything with `postMessage`: a Node `Worker`, a web `Worker` or a `MessagePort`, whose other end calls `answerAttach` of `@armuser/linux/worker`. `attachWorkers` resolves when the run counts every worker, and rejects with `ERR_ARMUSER_TIMEOUT` (option `timeoutMs`, 10 s) for a worker whose script is not that entry. `detachWorkers` and `free` take the workers back; they are then in their event loop and stay yours.

- Each worker takes a block of the run's memory: a 64 KiB stack, its thread-local storage and a 16-byte canary under the stack, which a step checks; a changed canary fails the session. The block of a worker that trapped is not given back. At most 64 workers attach.
- Keep each worker's thread alive until `detachWorkers` or `free` has resolved. A worker that is terminated, or traps, while attached never leaves, and the next step that stops the workers blocks for good.
- Attaching is refused with `ERR_ARMUSER_UNIMPL` for another module, for a thread that cannot block (the main thread of a page), when `crossOriginIsolated` is false, or when the `SharedArrayBuffer` constructor is unavailable.
- The stepping thread keeps the host functions: the host is called only from it. It also keeps the threads of a run with a page source, a fetch, a resident limit, `exactBudget`, first touches, a hostcall region, or more than one process.
- While workers are attached, `snapshot`, `save` and `compactSnapshot` fail with `ERR_ARMUSER_STATE`: detach first. This module has no compact snapshot.
- Host scheduling can change the order of racing threads. The thread and process CPU clocks count one nanosecond per instruction when the stepping thread receives a worker's results. Use the default module for a run that must repeat.
- A snapshot belongs to one module: the fingerprint of this one is `threadsModuleFingerprint`, and a snapshot does not restore in the default module or the other way round.

Measure your guest with and without workers before choosing a module.

## Compiled code

Two more modules in each package run guest code compiled to WebAssembly. The module is chosen when it is loaded: the default modules are unchanged and hold none of this.

| Module | Import specifiers | Holds |
|---|---|---|
| default | `@armuser/core/armuser_core.wasm`, `@armuser/linux/armuser_linux.wasm` | the interpreter |
| jit | `@armuser/core/armuser_core_jit.wasm`, `@armuser/linux/armuser_linux_jit.wasm` | the interpreter, the compiler, and running installed code |
| aot | `@armuser/core/armuser_core_aot.wasm`, `@armuser/linux/armuser_linux_aot.wasm` | the interpreter and running installed code |

The JIT and AOT modules in `@armuser/linux` run all guest threads on the stepping thread. Both reject `attachWorkers` and `processors` values from 2 to 64 with `ERR_ARMUSER_UNIMPL`.

In shared-memory builds of the C library, up to 8 host workers per module can use JIT or AOT code by default. Other workers interpret guest code until a worker number becomes available. Each refused request for a worker number increments `worker_refusals` in the counters returned by `armu_linux_jit_stats`. To change the limit, set `ARMUSER_JIT_WORKERS` to a value from 1 to 64 in CMake.

To measure the module sizes, build the wasm32 preset with `-DARMUSER_COMPILED_MODULES=ON` and run `wc -c packages/core/dist/armuser_core{,_jit,_aot}.wasm packages/linux/dist/armuser_linux{,_jit,_aot}.wasm` from the repository root. Divide each byte count by 1024.

The run loop counts entries into each decoded 4 KiB guest page at block boundaries, including branches within the page. `threshold` sets the initial number of entries into a page at block boundaries before compilation (30000 by default, 0 to compile on the first entry). Except while recording ahead-of-time bundles or on shared-memory builds, the count doubles for every 32 pages the engine compiles since it last forgot its compiled code, up to 256 times `threshold` or 4294967295, whichever comes first. A low threshold compiles cold pages and can make a workload slower than the interpreter. With shared memory each CPU counts locally for up to 1024 pages. Pages competing for the same table position also use a shared count. Displacing a page discards its local count, so it can take additional entries to warm up.

Use `jit: {}` or `--jit default` to enable the compiler at the default threshold. Set an explicit threshold and live code byte limit with `jit: { threshold, maxCodeBytes }` or the command-line options `--jit` and `--jit-max-code-bytes`. The byte limit is per engine (per process in `@armuser/linux`), with 0 for unlimited. If a page's first compilation exceeds the available budget, that worker interprets it until the page is decoded again or its slot is reset, for example by calling `jitEnable` again. A refused extension keeps its previous compiled entries. The compiler remembers the size of an over-budget extension and can retry when its inputs change or enough bytes become available. jit needs a runtime that lets a program compile WebAssembly, such as Node; elsewhere `loadCore` refuses the core's jit module, and the Linux layer the option `jit`, with `ERR_ARMUSER_NO_COMPILE`; use the aot module there.

The runtime compiler starts at the requested words, including the one that triggered compilation. It follows fallthrough, direct branches within the page and the return addresses of calls. Dispatch to a word without an entry counts as a miss. The interpreter resumes at that word. The compiler remembers that entry and batches misses before rebuilding the page. `jitStats().pagesCompiled` includes successful rebuilds and each member of a page group.

aot runs pages compiled earlier where nothing can be compiled, such as Cloudflare Workers. Record the pages on a host that can compile (`aotRecord`), pack them with `packAot` of `@armuser/core` into bundle modules, and install those, compiled by the program, with the option `aot`. On AArch64, recording includes static entries across the whole page so another run can enter cold functions. On AArch32 it includes requested ARM and Thumb entries and those reachable by fallthrough and direct branches within the page. Recorded modules carry their dispatch entries through runtime rebuilds and group promotions. A bundle is tied to the compiler's version, the pointer width, `wasmFloat`, the engine's guest features and the layout, which the jit and aot modules of one package version share, so a bundle recorded with the jit module installs in the aot module; one that differs in any of them is refused with `ERR_ARMUSER_MODULE`, whose message names the field. A page runs installed code only if the bundle holds its key and its words are the recorded ones; any other page is interpreted (or compiled, with jit on). `jitStats().aotMatches` counts lookups whose key and instruction words matched, before slot allocation and module loading.

The core takes the same options; [@armuser/core](https://www.npmjs.com/package/@armuser/core) has an example that records pages on one engine and installs them on another.

The Linux layer takes the same options in `start`, `run` and `restore`; with a compiled `WebAssembly.Module`, as in a worker, also the module's own fingerprint (`jitModuleFingerprint` or `aotModuleFingerprint` of `@armuser/linux/fingerprint`):

```js
import fs from 'node:fs';
import { run } from '@armuser/linux';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
import { jitModuleFingerprint } from '@armuser/linux/fingerprint';
using host = nodeHost({ root: 'DIR' });
const r = await run({ ...moduleOptions(import.meta.resolve('@armuser/linux/armuser_linux_jit.wasm')), fingerprint: jitModuleFingerprint,
  jit: {}, elf: fs.readFileSync('program'), argv: ['program'], host });
```

The command, with `M` the `dist` directory of the installed `@armuser/linux` (`node_modules/@armuser/linux/dist`): compile, record into a bundle, then run from it with the module that has no compiler (`--jit-stats` prints the counters to stderr):

```sh
armuser --root DIR --module M/armuser_linux_jit.wasm --jit default ./program args...
armuser --root DIR --module M/armuser_linux_jit.wasm --jit default --aot-record program.aot.wasm ./program args...
armuser --root DIR --module M/armuser_linux_aot.wasm --aot program.aot.wasm --jit-stats ./program args...
```

A worker: record the worker's program with the second command on Node, put `program.aot.wasm` beside `src/index.ts` of a copy of `examples/worker-command` of the [repository](https://github.com/ryo-rm/armuser), and there import the aot module and the bundle, which the bundler gives as compiled modules, and pass the bundle to `start`:

```ts
import module from '@armuser/linux/armuser_linux_aot.wasm';
import { aotModuleFingerprint } from '@armuser/linux/fingerprint';
import bundle from './program.aot.wasm';
// start({ module, fingerprint: aotModuleFingerprint, aot: [bundle], elf: ..., argv: COMMAND, ... })
```

Declare the bundle's type in `src/aot.d.ts`, or the type check fails: `declare module '*.aot.wasm' { const bundle: WebAssembly.Module; export default bundle; }`.

The static libraries have the same functions under Emscripten (see [the core from C](https://github.com/ryo-rm/armuser/blob/main/examples/core-c/README.md)).

Times are medians of three runs on an Apple M4 Pro with macOS, Node 26.14.0, wasm32 modules and a compilation threshold of 64.

| Program | Interpreter | jit | aot |
|---|---|---|---|
| `bench/jit/a_int.c`, integer loop | 2.85 s | 0.32 s | |
| `bench/jit/b_mem.c`, loads and stores | 2.15 s | 0.67 s | |
| `bench/jit/c_fib.c`, recursive calls | 2.63 s | 0.49 s | |
| Lua 5.4 (Alpine), `bench/jit/real/work/loop.lua 3000000`, command line | 12.2 s | 3.2 s | 3.7 s |

In the Lua benchmark, Node's peak resident set size (RSS) was 170 to 172 MB interpreted, 270 to 298 MB with jit and 297 to 310 MB with aot.

To repeat the measurements from the repository root after the wasm32 build, use these commands.

- With `-DARMUSER_COMPILED_MODULES=ON`, run `cmake --build --preset wasm32 --target bench_guests`, then `pnpm bench:core`. Each sample times execution on a fresh engine. Read the median in milliseconds.
- For Lua, unpack Alpine musl from `cmake/tests.cmake` and the lua5.4, lua5.4-libs and readline packages and their dependencies from `tests/e2e/inputs.cmake` into an empty `$ROOT` with `tar -xzf PACKAGE -C "$ROOT" --exclude ".*"`. Copy `bench/jit/real/work` to `$ROOT/work`. Use the shell function below to time the CLI. Record the bundle once, then repeat the last three commands three times. Read elapsed time and maximum resident set size in bytes from macOS `time -l` and divide bytes by 1,000,000 for MB.

```sh
run_lua() {
  /usr/bin/time -l node packages/linux/dist/host-node/run.js --root "$ROOT" --memory 64M \
    --argv0 /usr/bin/lua5.4 --env PATH=/usr/bin:/bin --env HOME=/root "$@" \
    "$ROOT/usr/bin/lua5.4" /work/loop.lua 3000000
}
run_lua --module packages/linux/dist/armuser_linux_jit.wasm --jit 64 --aot-record build/loop.wasm
run_lua --module packages/linux/dist/armuser_linux.wasm
run_lua --module packages/linux/dist/armuser_linux_jit.wasm --jit 64
run_lua --module packages/linux/dist/armuser_linux_aot.wasm --aot build/loop.wasm
```

Reducing the compiler thread pool with `--v8-pool-size` or disabling the optimizing compiler with `--liftoff-only` can lower peak memory use at the cost of longer runs.

Compiled code lives in the runtime's code space, outside the module's memory and outside the bounds of [Small memory](#small-memory), and a page is decoded whole before it is compiled. Each engine with jit on also keeps 256 KiB of the module's memory; in `@armuser/linux`, each process has an engine. `maxCodeBytes` bounds the emitted bytes, not what the runtime makes of them. The loader reserves 16384 entries of the function table for compiled pages (`jitSlots` of `loadCore`; fixed in `@armuser/linux`). An installed bundle takes a slot for each of its pages when its first page is entered. `pagesNoSlot` counts runtime page compilations and extensions refused for lack of slots. When an installed module lacks slots, the counter increases immediately if runtime compilation is off. With compilation enabled, only a fallback compilation that also lacks a slot increases the counter. A refused extension keeps its previous code.

Loader failures. A custom loader must complete synchronously and never throw or trap through WebAssembly. It must undo partial table writes before returning a nonzero refusal from `armu_jit_load`. See [jit.h](https://github.com/ryo-rm/armuser/blob/main/include/armuser/jit.h) for failure codes and the worker and release contracts. The core releases the slot and byte reservation, interprets the page and backs off after repeated failures. Check `loadFailures` and `lastFailure` in the statistics for the count and most recent stage.

What differs. A guest that follows the architecture gets the same results and events at the same instructions. A raw `cpu.run` with a budget has the slack described in `cpu.h`. The core interprets runs with `exact`, breakpoints or block events. Linux uses an exact finish for each instruction limit on the stepping thread, so a compiled checkpoint cannot move a step boundary. After a store to code without the cache maintenance the architecture asks for, a cpu may run old instructions of the whole page. A snapshot holds no compiled code. With `@armuser/linux` it holds no settings either: give `jit` or `aot` to `restore` again. With the core, call `engine.afterRestore()` before any cpu runs; the engine keeps its `jit` settings, and code compiled ahead of time runs again only after `engine.aotInstall(bundles)`.

Floating point. The jit and aot modules of the packages are built with the feature `wasm-float`: they use WebAssembly's float operations only where the result and flags equal those of the integer kernels. The default modules use integer arithmetic only.

## Where it runs

| Artifact | Where the tests run it |
|---|---|
| `armuser_linux.wasm`, 32-bit memory | Node 24.19 and 26; workerd, the runtime of Cloudflare Workers |
| `armuser_linux_jit.wasm`, `armuser_linux_aot.wasm` ([compiled code](#compiled-code)) | Node 26; the two `_aot` modules also in workerd, with code compiled on Node |
| `armuser_linux_threads.wasm` ([threads on workers](#threads-on-workers)) | Node 26, on `worker_threads` |

CTest runs the browser suite in Chromium, Firefox and WebKit on wasm32 and wasm64. With compiled modules enabled, it checks Linux JIT execution, Linux AOT replay and the relaxed SIMD core JIT. Only wasm32 builds the shared Linux module. Its worker tests check main-thread refusal, refusal to attach on a non-isolated page without COOP or COEP, and computation with workers and transferred ports. CI also tests Cloudflare Workers locally in workerd.

## Limits

- The Linux layer manages guest memory, threads, signals, descriptors and pseudoterminals and reaches the outside only through the host table in `include/armuser/host.h`.
- The layer supplies `/proc` and `/sys` files about the run, memory and processors (`include/armuser/linux.h`, "Files the layer answers"). It owns `/proc/self`, `/proc/thread-self` and the directories of its processes and threads, including unreaped children. Other numeric directories go to the host. If a fork takes a host PID, lookups use the child's directory.
- To show a process to `ps` and `pidof`, the host lists its PID under `/proc` and supplies the files those programs read, such as `stat` and `cmdline`. A listing shows the fixed names, the run's PIDs in ascending order and then the host's remaining entries in host order, each name once. Linux does not guarantee this order. A rewind refreshes the listing.
- Guest file calls reach the host's files under `/proc` like any other host files. A host that forbids writes, removals or renames there refuses those calls itself.
- The optional `Host.kill({ pid, sig, senderPid, senderUid, senderEuid, senderCapKill })` works independently of those files. Guest `kill` and `tkill` call it for a positive ID outside the run, as does `tgkill` with equal process and thread IDs. The host checks permission using the sender's guest PID, real UID (`senderUid`), effective UID (`senderEuid`) and whether the sender has effective `CAP_KILL` (`senderCapKill`, a boolean). Within the run, the layer permits the signal if the sender has effective `CAP_KILL` or either sender UID matches the target's real or saved UID. A sender in the same session can also send `SIGCONT`.
- Raw WebAssembly import providers supply `armu_host_kill(pointer)` with an i32 result. The pointer names an `armu_host_kill_call` valid during the call only. Return -3 for a host without outside processes. Signal 0 checks existence and permission without sending a signal. The host returns 0 or a negated Linux errno (an integer from -4095 to -1). Other answers give the guest `EIO`. An invalid signal reaches the host as a probe with `sig: 0`. The guest gets `EINVAL` if the host returns 0 or -1 (`EPERM`), and `ESRCH` if it returns -3 or the hook is absent. Group signals stay inside the run. After argument validation, `pidfd_open`, `rt_sigqueueinfo` and `rt_tgsigqueueinfo` return `ESRCH` for a PID outside the run without calling the hook.
- Where the host has no entry, opening `/dev/ptmx` or `/dev/pts/ptmx` creates a pseudoterminal master. Its slave appears at `/dev/pts/N` until the master closes. While any pair remains open, the layer serves all of `/dev/pts` in place of the host's directory.
- If the host provides `ioctl` and a character device at `/dev/tty`, the initial session keeps that terminal. A new session can acquire a pseudoterminal. A process with a controlling pseudoterminal sees it at `/dev/tty` in preference to the host's entry. With neither, opening `/dev/tty` fails with `ENXIO`.
- `Host.jobChange(pid, pgid, wstatus)` optionally observes stops and continuations during a step. Send any response between steps. Raw WebAssembly import providers supply `armu_host_job_change(i32, i32, i32)` with no result, which may do nothing.
- `Host.processExit(event)` observes each process exit during a step. The event includes the structure size in bytes, `pid`, the wait4 word `wstatus`, and the leader's name `comm`. The `tid` and `threadComm` identify the thread that took the fatal signal even when sent to the process. Without a receiving thread they are zero and empty. The signal's `signalCode`, `faultAddress` (a bigint), `senderPid` and `senderUid` match siginfo and are zero when inapplicable. Only `SI_USER`, `SI_TKILL` and `SI_QUEUE` carry sender IDs. Both IDs are zero for `session.sendSignal`. Raw WebAssembly import providers supply `armu_host_process_exit(pointer)` with no result. The pointer names an `armu_host_process_exit` valid during the call only.
- An orphaned process group discards `SIGTSTP`, `SIGTTIN` and `SIGTTOU` with the default action. In other groups their default action stops the process, as `SIGSTOP` does in every group. `SIGCONT` resumes it even when blocked or ignored. `SIGKILL` ends it while stopped. When every process stops, the run waits if a timer can wake one or closing the PTY master can continue the foreground group. Otherwise it reports a deadlock unless `waitForSignal` is set.
- A working directory and a directory descriptor follow the renames and removals the run makes, not those made from outside it. After a restore, a descriptor of a directory that had been removed stops the run at the first call that needs the host. On a host file system that folds case or normalizes names, a directory the guest reached by another spelling than the one it renames is not followed.
- Network: loopback sockets between the processes of one run; TCP connections and datagrams to addresses outside it that the host carries for the guest (none unless the embedder lists them; a guest resolves names through the name server of its `/etc/resolv.conf` this way); the connect of a guest to a local socket path that the host answers (`ARMU_HOST_STREAM_UNIX`; none unless the embedder serves it); and the connections the embedder makes to a server of the guest (`armu_linux_conn_open`, `Session.connect`). Local sockets of the run (streams, datagrams and sequenced packets) pass descriptors and credentials (`SCM_RIGHTS`, `SCM_CREDENTIALS`).
- Shared memory: the processes of a run share anonymous `MAP_SHARED` memory, memory files of `memfd_create` with their seals, System V segments and writable `MAP_SHARED` mappings of regular files of the host, and futexes work across them, with robust lists and `FUTEX_WAKE_OP`. Some uses stop the run by name, such as moving a shared mapping of a regular file, forking with a writable shared copy over the heap, a `splice` that would move the bytes of a memory file, or a datagram or sequenced-packet socket that reaches a local socket of the host (`include/armuser/linux.h`, "Shared memory", "Memory files", "Shared files" and "Messages").
- No EL1, EL2 or EL3 (no translation tables), and no PAC, BTI, SVE, SME or MTE.
- The JIT and AOT modules in `@armuser/linux` use private memory. The shared-memory module `armuser_linux_threads.wasm` and the native libraries run the interpreter.
- A system call the layer does not have fails with an errno, and so do most options it does not have. Where going on would compute something wrong, the run stops and names what it met.

## What is supported

- AArch64 implements ARMv8.0-A with AdvSIMD. The feature table is in `crates/core/src/features/levels.rs`. A reported extension requires every instruction form to be implemented and compared with hardware. Release CI runs the [full hardware comparison](https://github.com/ryo-rm/armuser/blob/main/CONTRIBUTING.md#release-comparison). An instruction of an unreported extension gives `SIGILL`. In a checkout of the repository, `grep -h 'pub const REPORTS' crates/core/src/classes/*.rs` lists the features reported.
- System calls: in a checkout of the repository, `cargo run -q -p armuser-linux --example syscalls` prints, for every AArch64 Linux system call, whether the layer answers it, routes it to the host, or fails it with an errno, and ends with the count.
- Programs that run in the tests (`examples/node-program/test/`, and `tests/e2e/linux/cxx.cpp`): static busybox; dynamically linked busybox, xz and a C++ program with exceptions on musl; coreutils, grep, sed, gawk, dash, xz, tar and gzip on glibc; Lua, Perl, Python, Ruby, PHP, Node, SQLite and git. All are packages pinned by URL and SHA-256 (`cmake/tests.cmake`, `tests/e2e/inputs.cmake`); processes, threads, signals, `dlopen` and TLS are among what they exercise.
- The [gVisor and Linux Test Project syscall suites](https://github.com/ryo-rm/armuser/blob/main/CONTRIBUTING.md#third-party-syscall-suites) check the layer against a Linux kernel. The [gVisor](https://github.com/ryo-rm/armuser/tree/main/tests/suites/gvisor/absent) and [Linux Test Project](https://github.com/ryo-rm/armuser/tree/main/tests/suites/ltp/absent) lists group cases by the feature the layer does not implement.

## Inherited descriptors

Pass `fds: [[9, 17]]` to `start` or call `session.installFd(9, 17)` before the first step to expose host handle 17 as guest descriptor 9. The host supplies the open handle and serves it through the same callbacks as standard streams. A new handle is read/write. Reusing a handle shares its access mode and position. The guest inherits these descriptors across fork and exec, and the host receives one close at the last reference. On snapshot restore, supply the same host numbers for streams still open.

The three standard descriptors are already occupied. `fds` takes effect before `stdioPty`, so `fds: [[9, 1]]` preserves the original output on descriptor 9. Both `@armuser/linux/ffi` and `@armuser/node-api` accept the same options at startup. Their terminal is available as `guest.ptyMaster` and `node.guest.ptyMaster` respectively.

## Interactive terminal

Give `start` a `stdioPty` size to make one pseudoterminal the first process's controlling terminal and its standard input, output and error. Rows and columns are integers from 1 through 65535. The guest gets the slave at `/dev/pts/N` and can open `/dev/tty`. The layer handles editing, echo, foreground process groups and signals. For example, send byte 3 for Ctrl-C. The guest's terminal settings determine whether it reads that byte or its foreground group receives SIGINT.

`session.ptyMaster` is a `PtyMaster`, or `null` without a master. Its `write(bytes: Uint8Array): number` accepts up to 4096 bytes and can return a short count. Keep the remaining bytes in order. When it returns zero, await `ready(): Promise<void>` before retrying. The `readable: ReadableStream<Uint8Array>` delivers copies on demand, including echo that can arrive before the next step. It waits across a temporary gap between slave opens and ends after the final output drains. `getattr()` returns a copy of the guest’s Linux `Termios2` settings, including a 19-byte `c_cc` array. `setattr(settings)` applies them immediately, even before the first step. `resize(rows, columns)` posts SIGWINCH on change. `close()` discards unread bytes and hangs up the terminal, sending SIGHUP and SIGCONT to the attached foreground group. Cancelling the stream closes the master. Closing or ending the run rejects pending readiness.

Here the widget supplies text and window changes and accepts bytes. Serializing data callbacks keeps a later keystroke behind any unaccepted bytes. Run the output reader alongside `drive` so a guest blocked on output can continue.

```js
import { start, drive } from '@armuser/linux';

const session = await start({ module, host, elf, argv: ['sh', '-i'],
  stdioPty: { rows: widget.rows, columns: widget.columns } });
const pty = session.ptyMaster;
const encoder = new TextEncoder();
let input = Promise.resolve();
widget.onData(text => {
  input = input.then(async () => {
    let bytes = encoder.encode(text);
    while (bytes.length) {
      const n = pty.write(bytes);
      if (n) bytes = bytes.subarray(n);
      else await pty.ready();
    }
  });
  return input;
});
widget.onResize(({ rows, columns }) => pty.resize(rows, columns));
try {
  await Promise.all([drive(session), pty.readable.pipeTo(new WritableStream({
    write: bytes => widget.write(bytes),
  }))]);
} finally {
  session.free();
}
```

Use `stdioPty` only with a program started by `start`. A core start and one-shot `run` refuse it. Leave `stdin`, `stdout` and `stderr` unset on the reference hosts. Do not overlay `streams` or `/dev/tty` with `withDevices`. Enabling host devices also conflicts with a host character device at `/dev/tty`, including a stub. The separate `terminal` device below keeps its state in the host.

Full, sparse and compact snapshots of the same plain module keep the master, terminal settings, size, queues and guest waits. After `restore`, use the restored session's `ptyMaster` and attach new callbacks and a reader. Save the display, already drained output and unaccepted input separately. Never resend accepted input. Resize only if the window changed.

## Devices

A host that has `ioctl` answers the ioctl of a guest on its standard streams and on character devices the host opens by path (such as a framebuffer); the guest gets `ENOTTY` for what the host does not know. `Host.ioctl(fd, call)` returns the result, a negated errno or `NOT_NOW` (the guest thread waits and the call is made again), and `call.read(addr, bytes)` and `call.write(addr, bytes)` copy guest memory of the call. The request and the argument are as the guest passed them, and `call.bits` says whether the guest is 32-bit or 64-bit, because structures differ in size between the two.

The host given to `start` or `run` determines whether the run uses host devices. A restore keeps that choice. If the original host lacks `ioctl`, restoring with another host leaves host devices disabled. The layer's pseudoterminals work with either setting.

`withDevices` of `@armuser/linux/devices` lays devices over any host by path, and over the standard streams with `streams`, and returns the type of the host it wraps. A key that is neither `streams` nor an absolute normalized path is a `TypeError`. A `Device` has `rdev` (as `stat` reports it) and the functions it answers: `open`, `read`, `write`, `poll`, `ioctl`, `mappable` and `close`. Its files get host fds from 0x40000000 upward, clear of the ones the reference hosts hand out, and no two overlays give out the same one at a time. The paths and streams it does not claim go to the host. The wrapped host receives every ioctl of the guest, on the standard streams too, and a host without `ioctl` answers `ENOTTY`.

A guest maps a device with `MAP_SHARED` when the host's `mappable` grants it. The mapping is pages of the process: `session.deviceMappings()` lists them, and between two steps `session.memRead` reads them and `session.memWrite` changes them.

`terminal` is a device for a terminal. It holds the termios settings (`TCGETS` and `TCSETS`), the line discipline (canonical editing with erase, kill, word erase and end of file, echo, `ISIG` for `^C` and `^\`, input and output mapping, `VMIN` and `VTIME` in raw mode), the window size and the foreground process group. At most 4095 bytes wait for a reader; more are lost, except the newline that ends a line when no complete line is waiting. The settings, unread input, window size and foreground group belong to the `terminal` object, not to a snapshot: keep that object for the restored run. `output` receives what the guest writes and what the terminal echoes. `group` is the foreground process group to start with, the group of the run's first process; until one is known (from `group`, `TIOCSPGRP` or `TIOCSCTTY`) no signal is raised and `TIOCGPGRP` answers `ENOTTY`. `signal(signal, pgid)` receives SIGINT and SIGQUIT for the typed characters and SIGWINCH for a new size (after `resize`, or in a microtask after a step in which the guest set the size), and `changed()` is called when a read or a poll may answer differently. `advance(ms)` tells the terminal how much time has passed on the clock of the run; a read with `VTIME` set ends when that time has passed. A read with no input ready answers `EAGAIN`.

```js
import { terminal, withDevices } from '@armuser/linux/devices';
import { memoryHost } from '@armuser/linux/host-memory';
let session;                                    // the Session that start() gives for the run
const tty = terminal({
  output: (bytes) => process.stdout.write(bytes),
  group: 100,
  signal: (signal, pgid) => { if (session?.state === 'running') session.sendSignal(signal, { pgid }); },
  changed: () => session?.notify(),   // ends the wait of a guest that reads or polls the terminal
});
const host = withDevices(memoryHost({ fs }), { streams: tty, '/dev/tty': tty });
tty.input(new TextEncoder().encode('ls\n'));   // typed by the user
tty.resize(120, 40);                            // columns, rows
```

`session.sendSignal(signal, { pgid })` sends a signal to every process of a group of the run.

## Entry points

- `@armuser/linux`: `run`, and `start` with `step` and `drive` for a run in steps; snapshots (`session.snapshot()`, `restore`), compact snapshots whose pages come from a page source, swap, the memory report and connections from outside to a server of the guest.
- `@armuser/linux/snapshot`: the stored forms of a snapshot and their page supply (`compactPageSource`, `writeSnapshotParts`, `readSnapshotParts`, `pageTier`).
- `@armuser/linux/diagnostics`: the memory report and the record of first touches as text (smaps layout, folded stacks, symbol names).
- `@armuser/linux/host-node`: `nodeHost`, `moduleOptions` (the module this package ships) and `coreOptions` (the module of `@armuser/core`, a dependency of this package). For writable shared mappings and restored handles, `nodeHost` hashes device, inode and birth time on first open. It keeps that identity while any handle or shared mapping holds the file, even if the birth time changes. On file systems without a stable birth time, supply `fileIdentity` on both runs to distinguish reused inodes across a snapshot. The callback receives the open OS descriptor. Returning `undefined` stops the guest on a writable shared mapping or the first operation that needs the restored handle. A run can resume with fresh standard streams, and files opened after resume use the current root.
- `@armuser/linux/host-memory`: `memoryHost` and `MemoryFs`, files in memory and virtual time, so that a run is reproducible; and `spawn`, a command started in a new guest with its standard streams as web streams and how it ended as a promise.
- `@armuser/linux/devices`: `withDevices` and `terminal`, devices for a guest laid over a host. See [Devices](#devices).
- `@armuser/linux/assets`: `readRoot`, the root that `armuser --root DIR --write-assets OUT` stored as static assets, as `spawn` and `memoryHost` take it (a Worker's assets binding, or any `fetch`).
- `@armuser/linux/worker`: the one-line script of a worker that runs guest threads (`import '@armuser/linux/worker';`), and `answerAttach` for a `MessagePort`. See [Threads on workers](#threads-on-workers).
- `@armuser/linux/ffi`: functions of an arm64 Linux shared library called from JavaScript, through the stand-in program `@armuser/linux/armuser_ffi_musl.elf`.
- `@armuser/linux/armuser_linux.wasm`: the module, for a bundler or a worker that imports it.
- `@armuser/linux/armuser_linux_jit.wasm`: the module with the compiler (the options `jit`, `aot` and `aotRecord` of `start`, `run` and `restore`, `session.jitStats()`, the command's `--jit` and `--aot-record`), for a runtime that lets a program compile WebAssembly. Use `jit: {}` or `--jit default` for an initial threshold of 30000 page entries at block boundaries.
- `@armuser/linux/armuser_linux_aot.wasm`: the module that runs code compiled ahead of time alone (the option `aot`, the command's `--aot`), for a runtime that does not, such as a worker.
- `@armuser/linux/armuser_linux_threads.wasm`: the interpreter over a shared memory, for guest threads on workers (`processors`, `session.attachWorkers`, `session.detachWorkers`).
- `@armuser/linux/fingerprint`: the fingerprint of each module, which a snapshot records (`moduleFingerprint`, `jitModuleFingerprint`, `aotModuleFingerprint`, `threadsModuleFingerprint`).

The declarations (`.d.ts`) document each function. The host table a host of your own implements is the `Host` type.

## Licence

See `LICENSE` for the MIT licence. Include `THIRD-PARTY-NOTICES` with any copy of the module.
