import type { Computation, AttachProbe, Task } from './session.ts';

export function inWorker(task: Task & { workers: 'non-isolated' }): Promise<AttachProbe>;
export function inWorker(task: Task & { workers: number | MessagePort[] }, signal: AbortSignal): Promise<Computation>;
export async function inWorker(task: Task, signal = AbortSignal.timeout(300_000)): Promise<Computation | AttachProbe> {
  const worker = new Worker(new URL('./session.ts', import.meta.url), { type: 'module' });
  const cleanup = new AbortController();
  try {
    signal.throwIfAborted();
    return await new Promise((resolve, reject) => {
      signal.addEventListener('abort', () => reject(signal.reason), { once: true, signal: cleanup.signal });
      worker.onmessage = ({ data }) => data.error ? reject(new Error(data.error)) : resolve(data.value);
      worker.onerror = (event) => reject(new Error(event.message || 'session worker failed to load'));
      worker.postMessage(task, Array.isArray(task.workers) ? task.workers : []);
    });
  } finally {
    cleanup.abort();
    worker.terminate();
  }
}
