// The HTTP server of an arm64 Linux root in a worker. scripts/assets.mjs wrote the root's files and their list into the assets; scripts/snapshot.mjs
// booted the server on the memory host until it waited for a connection and wrote a compact snapshot of it there too. This worker restores the
// snapshot once per isolate and passes each request to the guest's port.
//
// Limits, so that the example stays small:
// - One request at a time: another that comes meanwhile gets a 503.
// - The request reaches the server as HTTP/1.0 with its body whole, and the response is read to its end before it is returned: no streaming, and a
//   server that never ends a response holds the request until the platform ends it.
// - Each isolate restores its own guest from the snapshot: what one guest writes, no other sees, and a new isolate begins from the snapshot again.
// - Headers pass as they are, both ways.
import { drive, restore, type Session } from '@armuser/linux';
import { readSnapshotParts } from '@armuser/linux/snapshot';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import module from '@armuser/linux/armuser_linux.wasm';
import { moduleFingerprint } from '@armuser/linux/fingerprint';

interface Env {
  ASSETS: Fetcher;
}

let guest: { session: Session; port: number } | undefined;
let busy = false;

async function asset(env: Env, name: string) {
  const response = await env.ASSETS.fetch(new URL(name, 'https://assets/'));
  if (!response.ok) throw new Error(`the asset ${name} answered ${response.status}`);
  return new Uint8Array(await response.arrayBuffer());
}

// The asset of a file of the root: the hex SHA-256 of its guest path, as scripts/assets.mjs names it.
async function rootAsset(env: Env, file: string) {
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(file)));
  return asset(env, `root/${Array.from(digest, b => b.toString(16).padStart(2, '0')).join('')}`);
}

// The server as the snapshot left it. Its files are declared with their sizes and fetched from the assets when it reads them; its pages likewise.
async function restored(env: Env) {
  const { port, snapshot }: { port: number; snapshot?: string } = JSON.parse(new TextDecoder().decode(await asset(env, 'guest.json')));
  let fs: MemoryFs;
  if (snapshot) {
    fs = MemoryFs.restore(new TextDecoder().decode(await asset(env, `${snapshot}/fs.json`)));
  } else {
    // Older snapshots contain guest memory and refer to the original root.
    const files: Parameters<MemoryFs['add']>[] = JSON.parse(new TextDecoder().decode(await asset(env, 'files.json')));
    fs = new MemoryFs();
    for (const f of files) fs.add(...f);
  }
  const directory = snapshot ?? 'snapshot';
  const host = memoryHost({ fs, fetchFile: key => key.startsWith('/') ? rootAsset(env, key) : asset(env, `${directory}/${key}`) });
  const stored = await readSnapshotParts((name) => asset(env, `${directory}/${name}`));
  return { session: await restore({ module, fingerprint: moduleFingerprint, host, ...stored }), port };
}

// One request on one connection to the server, and its response.
async function exchange(session: Session, port: number, request: Request) {
  const url = new URL(request.url), body = new Uint8Array(await request.arrayBuffer());
  let head = `${request.method} ${url.pathname}${url.search} HTTP/1.0\r\n`;
  for (const [name, value] of request.headers) if (name !== 'content-length') head += `${name}: ${value}\r\n`;
  head += `content-length: ${body.length}\r\n\r\n`;
  const connection = await session.connect(port);
  const writer = connection.writable.getWriter();
  await writer.write(new TextEncoder().encode(head));
  await writer.write(body);
  writer.releaseLock();   // no half-close: some servers answer nothing on a connection whose peer has closed its side; HTTP/1.0 ends at the response
  const bytes = new Uint8Array(await new Response(connection.readable).arrayBuffer());
  const end = new TextDecoder('latin1').decode(bytes).indexOf('\r\n\r\n');
  if (end < 0) return new Response('the server answered no HTTP response\n', { status: 502 });
  const [status, ...lines] = new TextDecoder('latin1').decode(bytes.subarray(0, end)).split('\r\n');
  const code = Number(status.split(' ')[1]), headers = new Headers();
  for (const line of lines) headers.append(line.slice(0, line.indexOf(':')).trim(), line.slice(line.indexOf(':') + 1).trim());
  return new Response([101, 204, 205, 304].includes(code) ? null : bytes.subarray(end + 4), { status: code, headers });
}

export default {
  async fetch(request, env) {
    if (busy) return new Response('busy with another request\n', { status: 503 });
    busy = true;
    try {
      guest ??= await restored(env);
      const { session, port } = guest;
      // The guest runs while this request waits for it, and stops when the request is answered: nothing runs between requests.
      const stop = new AbortController();
      const stopped = drive(session, { signal: stop.signal }).then(
        outcome => 'message' in outcome ? outcome.message : `the server ended with ${outcome.kind}`,
        error => stop.signal.aborted ? null : String(error),
      );
      try {
        // A stopped guest cannot complete a pending connection, write or read.
        const result = await Promise.race([exchange(session, port, request), stopped]);
        return result instanceof Response ? result : new Response(result, { status: 502 });
      } finally {
        stop.abort();
        if (await stopped !== null) {
          guest = undefined;
          session.free();   // end the outstanding connection and its streams
        }
      }
    } finally {
      busy = false;
    }
  },
} satisfies ExportedHandler<Env>;
