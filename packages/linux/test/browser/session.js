// The module worker that steps a session of armuser_linux_threads.wasm for page.js: it runs "threads compute" with guest workers it creates itself
// or with MessagePorts the page hands it, and tries an attach where the page is not cross-origin isolated. Each answer is one message to the page.
import { drive, start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';

const MODULE = new URL('../../dist/armuser_linux_threads.wasm', import.meta.url);
const GUEST = new URL('../../../../build/guests/threads', import.meta.url);

let loaded;
const load = async () => {
  loaded ??= Promise.all([
    WebAssembly.compileStreaming(fetch(MODULE)),
    fetch(GUEST).then(async (r) => {
      if (!r.ok) throw new Error(`${GUEST.pathname}: ${r.status}; the target armuser_guests of the wasm32 preset builds it`);
      return new Uint8Array(await r.arrayBuffer());
    }),
  ]);
  return loaded;
};

// A session of "threads compute", told of four processors, whose output goes through a TextDecoder. `shared` counts the chunks the host was handed
// as views of a SharedArrayBuffer, which the loader's copies should leave at 0.
async function session() {
  const [module, elf] = await load();
  const decoder = new TextDecoder();
  const seen = { out: '', chunks: 0, shared: 0 };
  const host = memoryHost({
    stdin: new Uint8Array(0),
    stdout: (chunk) => {
      seen.chunks++;
      if (chunk.buffer instanceof SharedArrayBuffer) seen.shared++;
      seen.out += decoder.decode(chunk, { stream: true });
    },
  });
  return { seen, session: await start({ module, elf, argv: ['threads', 'compute'], host, processors: 4 }) };
}

const guests = (n) => Array.from({ length: n }, () => new Worker(new URL('./guest.js', import.meta.url), { type: 'module' }));

async function compute(workers) {
  const { seen, session: s } = await session();
  await s.attachWorkers(workers);
  const begun = performance.now();
  const outcome = await drive(s);
  const ms = performance.now() - begun;
  await s.detachWorkers();
  s.free();
  return { outcome, ms, out: seen.out.replace(/ cpu \d+/, ''), chunks: seen.chunks, sharedChunks: seen.shared };
}

// Whether a Web API takes a view of a SharedArrayBuffer here: what a host would meet without the loader's copies.
function refusesShared(use) {
  try {
    use(new Uint8Array(new SharedArrayBuffer(8)));
    return false;
  } catch {
    return true;
  }
}

const tasks = {
  async compute({ n }) {
    const made = guests(n);
    try {
      return await compute(made);
    } finally {
      for (const w of made) w.terminate();
    }
  },
  ports: ({ ports }) => compute(ports),
  async refusal() {
    const made = guests(1);
    try {
      const { session: s } = await session();
      try {
        await s.attachWorkers(made);
        return { refused: false };
      } finally {
        s.free();
      }
    } finally {
      made[0].terminate();
    }
  },
  controls: () => ({
    textDecoderRefusesShared: typeof SharedArrayBuffer === 'function' && refusesShared((v) => new TextDecoder().decode(v)),
    getRandomValuesRefusesShared: typeof SharedArrayBuffer === 'function' && refusesShared((v) => crypto.getRandomValues(v)),
  }),
};

self.addEventListener('message', async ({ data }) => {
  try {
    self.postMessage({ ok: true, value: await tasks[data.task](data) });
  } catch (e) {
    self.postMessage({ ok: false, error: { name: e?.name, code: e?.code, message: String(e?.message ?? e) } });
  }
});
