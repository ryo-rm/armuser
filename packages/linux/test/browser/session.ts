import { drive } from '@armuser/linux';
import { sharedMemory } from './features.ts';
import { guestWorker, threadSession } from './threads.ts';

export type Task = { dir: string; workers: number | MessagePort[] | 'non-isolated' };

function acceptsShared(use: (bytes: Uint8Array<SharedArrayBuffer>) => void): boolean {
  try {
    use(new Uint8Array(new SharedArrayBuffer(8)));
    return true;
  } catch {
    return false;
  }
}

async function compute(dir: string, workers: (Worker | MessagePort)[]) {
  let out = '', chunks = 0, sharedChunks = 0;
  const decoder = new TextDecoder();
  using session = await threadSession(dir, (bytes) => {
    chunks++;
    if (bytes.buffer instanceof SharedArrayBuffer) sharedChunks++;
    out += decoder.decode(bytes, { stream: true });
  });
  await session.attachWorkers(workers);
  const begun = performance.now();
  const outcome = await drive(session);
  const ms = performance.now() - begun;
  await session.detachWorkers();
  return {
    outcome, ms, out: out.replace(/ cpu \d+/, ''), chunks, sharedChunks,
    decoderAcceptsShared: acceptsShared((v) => new TextDecoder().decode(v)),
    // @ts-expect-error The DOM declaration takes a private view. This control measures the engine's behavior on a shared one.
    randomAcceptsShared: acceptsShared((v) => crypto.getRandomValues(v)),
  };
}

export type Computation = Awaited<ReturnType<typeof compute>>;
export type AttachProbe = {
  workerIsolated: boolean;
  sharedMemory: boolean;
  sharedArrayBuffer: boolean;
  attach: 'unavailable' | 'attached' | 'rejected';
  code?: string;
  message?: string;
};

async function run({ dir, workers }: Task): Promise<Computation | AttachProbe> {
  if (Array.isArray(workers)) return compute(dir, workers);
  const made = Array.from({ length: workers === 'non-isolated' ? 1 : workers }, guestWorker);
  try {
    if (workers !== 'non-isolated') return await compute(dir, made);
    const probe = { workerIsolated: crossOriginIsolated, sharedMemory: sharedMemory(), sharedArrayBuffer: typeof SharedArrayBuffer === 'function' };
    if (!probe.sharedMemory) return { ...probe, attach: 'unavailable' };
    using session = await threadSession(dir);
    try {
      await session.attachWorkers(made);
    } catch (error) {
      if (!(error instanceof Error)) throw error;
      return { ...probe, attach: 'rejected', code: 'code' in error ? String(error.code) : undefined, message: error.message };
    }
    await session.detachWorkers();
    return { ...probe, attach: 'attached' };
  } finally {
    for (const worker of made) worker.terminate();
  }
}

self.addEventListener('message', async ({ data }: MessageEvent<Task>) => {
  try {
    self.postMessage({ value: await run(data) });
  } catch (error) {
    self.postMessage({ error: String(error instanceof Error ? error.stack || error.message : error) });
  }
});
