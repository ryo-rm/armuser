// npm run snapshot -- PORT PROGRAM [ARGS...]: boots the server PROGRAM of the root that `npm run assets` wrote into ./assets on the memory host until it
// waits for a connection, takes a compact snapshot of it, and adds to ./assets what src/index.ts restores besides the root:
//   snapshot-*/  the guest pages in parts, the booted file system and the files the guest wrote
//   guest.json   PORT and the directory of the completed snapshot
// PROGRAM must be a regular file in the guest root and run in the foreground. The example README starts a BusyBox nc listener on port 8080.
import fs from 'node:fs';
import path from 'node:path';
import { drive, restore, start } from '@armuser/linux';
import { COMPACT_FORMAT, compactPageSource, writeSnapshotParts } from '@armuser/linux/snapshot';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { readRoot } from '@armuser/linux/assets';

const [port, program, ...args] = process.argv.slice(2);
if (!program) throw new Error('usage: npm run snapshot -- PORT PROGRAM [ARGS...]');
const MEMORY_MIB = 64, ENV = ['PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin', 'HOME=/root'];
const assets = path.resolve('assets'), module = fs.readFileSync(new URL(import.meta.resolve('@armuser/linux/armuser_linux.wasm')));

const source = async (url: URL) => {
  try {
    return new Response(fs.readFileSync(path.join(assets, decodeURIComponent(url.pathname))));
  } catch {
    return new Response(null, { status: 404 });
  }
};
const { fs: booting, fetchFile } = await readRoot(source);
const read = async (file: string) => Buffer.from(await fetchFile(file, new AbortController().signal));

// 1. Boot from the original assets. Unchanged files can keep referring to these assets after restore, even if renamed.
const host = memoryHost({ fs: booting, fetchFile: (file) => read(file), stdout: (b) => process.stdout.write(b), stderr: (b) => process.stderr.write(b) });
const elf = await read(program).catch(() => { throw new Error(`${program} is not a regular file of the root`); });
await preloadInterpreter(elf);
const session = await start({ module, elf, argv: [program, ...args], env: ENV, host, memoryBytes: MEMORY_MIB * 2 ** 20, compactReserveBytes: 64 << 20 });
let r;
do {
  r = session.step(1 << 24);
  if (r.kind === 'fetch') await session.supply();
} while (r.kind === 'yield' || r.kind === 'fetch');
if (r.kind !== 'wait') throw new Error(`the server did not wait for a connection: ${r.kind === 'exit' ? `exit status ${r.code}` : 'message' in r ? r.message : r.kind}`);
// Groups of one page, so that the order below is that of the pages themselves.
const snapshot = session.compactSnapshot({ groupPages: 1 });
session.free();

const guestFile = path.join(assets, 'guest.json');
const previous = fs.existsSync(guestFile) ? JSON.parse(fs.readFileSync(guestFile, 'utf8')).snapshot : undefined;
const directory = fs.mkdtempSync(path.join(assets, 'snapshot-'));
let published = false;
try {
  await save();
} finally {
  if (!published) fs.rmSync(directory, { recursive: true, force: true });
}
if (typeof previous === 'string' && /^snapshot-[A-Za-z0-9]{6}$/.test(previous) && previous !== path.basename(directory)) fs.rmSync(path.join(assets, previous), { recursive: true, force: true });

// start reads PT_INTERP synchronously. Open it through the guest host so links resolve inside the root and the cache keeps its original asset key.
// Leave malformed ELF headers and missing interpreters to start, which reports the loader's reason.
async function preloadInterpreter(bytes: Buffer) {
  if (bytes.length < 64 || bytes.readUInt32LE(0) !== 0x464c457f || bytes[4] !== 2 || bytes[5] !== 1 || bytes.readUInt16LE(54) !== 56) return;
  const count = bytes.readUInt16LE(56);
  let at = Number(bytes.readBigUInt64LE(32));
  for (let i = 0; i < count && at + 56 <= bytes.length; i++, at += 56) {
    if (bytes.readUInt32LE(at) !== 3) continue;   // PT_INTERP
    const offset = Number(bytes.readBigUInt64LE(at + 8)), size = Number(bytes.readBigUInt64LE(at + 32));
    if (size < 2 || offset + size > bytes.length || bytes[offset] !== 47 || bytes[offset + size - 1] !== 0) return;
    const name = bytes.subarray(offset, offset + size - 1);
    if (name.includes(0)) return;
    const fd = host.open(name, 0, 0);
    if (fd < 0) return;
    try {
      await host.supplyFile!({ fd, path: name.toString(), offset: 0, length: 1 }, new AbortController().signal);
    } finally {
      host.close(fd);
    }
    return;
  }
}

function writeAsset(name: string, bytes: string | Uint8Array) {
  const size = Buffer.byteLength(bytes);
  if (size > 25 * 1024 * 1024) throw new Error(`${name} exceeds the Workers asset limit of 25 MiB (${size} bytes)`);
  fs.writeFileSync(path.join(directory, name), bytes);
}

async function save() {
  const touched = new Set<number>();
  let next = 0;
  const filesystem = booting.snapshot((bytes) => {
    const key = `file-${next++}.bin`;
    writeAsset(key, bytes);
    return key;
  });
  writeAsset('fs.json', filesystem);
  // 2. One request to the same restored guest and file system that the worker serves.
  const restoredHost = memoryHost({ fs: MemoryFs.restore(filesystem), fetchFile: async key => key.startsWith('/') ? await read(key) : new Uint8Array(fs.readFileSync(path.join(directory, key))) });
  const pageSource = compactPageSource({ head: snapshot.head, groups: (offset, length) => { touched.add(offset); return snapshot.groups.subarray(offset, offset + length); } });
  const check = await restore({ module, host: restoredHost, snapshot: { format: COMPACT_FORMAT, head: snapshot.head }, pageSource });
  const stop = new AbortController(), driving = drive(check, { signal: stop.signal });
  const { readable, writable } = await check.connect(Number(port));
  const writer = writable.getWriter();
  await writer.write(new TextEncoder().encode('GET / HTTP/1.0\r\nHost: localhost\r\n\r\n'));
  writer.releaseLock();   // no half-close: some servers answer nothing on a connection whose peer has closed its side
  const answer = await new Response(readable).text();
  stop.abort();
  await driving.catch((e) => { if (!stop.signal.aborted) throw e; });   // an abort rejects the drive with its reason
  check.free();
  console.log(`GET / from the snapshot: ${answer.split('\r\n')[0]}`);

  // 3. Switch to the new guest only after all of its assets are complete.
  await writeSnapshotParts(snapshot, writeAsset, { firstTouched: touched });
  const descriptor = path.join(directory, 'guest.json');
  fs.writeFileSync(descriptor, JSON.stringify({ port: Number(port), snapshot: path.basename(directory) }));
  fs.renameSync(descriptor, guestFile);
  published = true;
  console.log(`assets: head ${snapshot.head.length} bytes, pages ${snapshot.groups.length} bytes, of which the request touched ${touched.size} pages`);
}
