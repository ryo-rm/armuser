// A command of an arm64 Linux root for each request: the request body is its standard input, and its standard output is the response body. Each
// request gets a fresh guest, so none sees what another left. scripts/assets.mjs wrote the root's files and their list into the assets.
//
// No snapshot: a program starts in milliseconds, and the files it reads are fetched once per isolate.
// Limits, so that the example stays small:
// - The body is read whole before the command starts, and the output is held whole until it ends: no streaming either way.
// - The command is fixed below; the request chooses no argument. A command that exits with another status than 0, or stops, answers 500.
// - The run is limited by BUDGET, and the guest by MEMORY_MIB; the platform limits the CPU time of the request.
import { drive, start } from '@armuser/linux';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import module from '@armuser/linux/armuser_linux.wasm';
import { moduleFingerprint } from '@armuser/linux/fingerprint';

// The program (a regular file of the root) and its arguments, argv[0] first.
const COMMAND = ['/bin/busybox', 'sha256sum'];
// Regular files of the root to have at hand before the start: the interpreter a dynamically linked program names (its PT_INTERP, as
// /lib/ld-musl-aarch64.so.1), which the start reads before anything can be fetched. The guest's other reads fetch what they need.
const AT_START: string[] = [];
const ENV = ['PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin', 'HOME=/root'];
const MEMORY_MIB = 64;
const BUDGET = 20_000_000_000;   // instructions, and 1024 for each system call (drive)

interface Env {
  ASSETS: Fetcher;
}

// What this isolate fetched of the root, shared by the guests: the memory host never writes into an array it was given.
const fetched = new Map<string, Promise<Uint8Array>>();

function asset(env: Env, name: string) {
  let bytes = fetched.get(name);
  if (!bytes) {
    bytes = env.ASSETS.fetch(new URL(name.split('/').map(encodeURIComponent).join('/'), 'https://assets/')).then(async (response) => {
      if (!response.ok) throw new Error(`the asset ${name} answered ${response.status}`);
      return new Uint8Array(await response.arrayBuffer());
    });
    bytes.catch(() => fetched.delete(name));
    fetched.set(name, bytes);
  }
  return bytes;
}

export default {
  async fetch(request, env) {
    const files: Parameters<MemoryFs['add']>[] = JSON.parse(new TextDecoder().decode(await asset(env, 'files.json')));
    const fs = new MemoryFs();
    for (const f of files) fs.add(...f);
    const stdout: Uint8Array<ArrayBuffer>[] = [], stderr: Uint8Array<ArrayBuffer>[] = [];
    for (const path of AT_START) fs.fill(path, await asset(env, `root${path}`));
    const host = memoryHost({
      fs,
      stdin: new Uint8Array(await request.arrayBuffer()),
      stdout: (chunk) => stdout.push(chunk.slice()),
      stderr: (chunk) => stderr.push(chunk.slice()),
      fetchFile: (path) => asset(env, `root${path}`),
    });
    const session = await start({ module, fingerprint: moduleFingerprint, elf: await asset(env, `root${COMMAND[0]}`), argv: COMMAND, env: ENV, host, memoryBytes: MEMORY_MIB * 2 ** 20 });
    try {
      const result = await drive(session, { budget: BUDGET });
      if (result.kind !== 'exit' || result.code !== 0) {
        const why = result.kind === 'exit' ? `exit status ${result.code}` : result.kind === 'yield' ? 'the budget ended the run' : result.message;
        return new Response(new Blob([...stderr, `${why}\n`]), { status: 500 });
      }
      return new Response(new Blob(stdout), { headers: { 'content-type': 'application/octet-stream' } });
    } finally {
      session.free();
    }
  },
} satisfies ExportedHandler<Env>;
