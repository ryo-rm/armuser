// The script of a worker that runs guest threads of a session of the plain module over a shared memory (Session.attachWorkers): imported as the whole script of
// the worker, it answers the attach messages that arrive on the worker's own port. For each it instantiates the module over the posted memory, its host
// functions stubbed (a worker hands every system call back to the stepping thread), sets the stack and the TLS block the session gave it, and calls
// armu_wasm_linux_worker_run, which blocks until the session detaches the workers. It then drops the instance and is back in its event loop. It frees
// nothing: the block is the session's, and so is the run. The protocol is in workers.ts.
//
// It uses what both Node's worker_threads and the workers of the web have: WebAssembly.Module and Instance, Atomics, MessagePort's addEventListener
// and postMessage, and, to find the worker's own port, WorkerGlobalScope on the web and parentPort of node:worker_threads in Node.

import { ATTACH, ENTERED, FAILED, LEFT, POSTED, PROTOCOL, type AttachMessage, type AttachReply } from './workers.js';

/** Where attach messages arrive: a worker's global scope on the web, parentPort in Node, or a MessagePort. */
export interface AttachSource {
  addEventListener(type: 'message', listener: (event: { data: unknown }) => void): void;
}

interface WorkerExports {
  __stack_pointer: WebAssembly.Global;
  __wasm_init_tls(block: number): void;
  armu_wasm_linux_worker_run(p: number): number;
}

const isAttach = (data: unknown): data is AttachMessage => {
  const m = data as Partial<AttachMessage> | null;
  return typeof m === 'object' && m !== null && m.type === ATTACH && typeof m.reply?.postMessage === 'function';
};

function instantiate({ module, memory }: AttachMessage): WorkerExports {
  const imports: Record<string, Record<string, WebAssembly.ImportValue>> = {};
  for (const i of WebAssembly.Module.imports(module)) {
    if (i.kind !== 'function') continue;
    (imports[i.module] ??= {})[i.name] = () => { throw new Error(`the host function ${i.name} was called on a worker`); };
  }
  // Refresh this worker's buffer length to include pages grown by other threads.
  memory.grow(0);
  (imports.env ??= {}).memory = memory;
  return new WebAssembly.Instance(module, imports).exports as unknown as WorkerExports;
}

function work(m: AttachMessage): void {
  const failed = (message: string): void => {
    m.reply.postMessage({ kind: 'failed', message } satisfies AttachReply);
    m.reply.close();
  };
  // A message this release does not take is refused before anything of it is touched: the session lets the worker go on this answer.
  if (m.protocol !== PROTOCOL) {
    failed(`the attach message is of version ${String(m.protocol)}, and @armuser/linux/worker of another release takes version ${PROTOCOL}`);
    return;
  }
  if (!(m.state instanceof Int32Array)) {
    failed('the attach message has no state over a SharedArrayBuffer: it is not one of a session of this release');
    return;
  }
  const state = m.state;
  let x: WorkerExports;
  try {
    x = instantiate(m);
  } catch (e) {
    failed(String(e));
    return;
  }
  // The session cancelled this worker (an attach that timed out, a detach or a free): the block may be another's already, and is not touched.
  if (Atomics.compareExchange(state, 0, POSTED, ENTERED) !== POSTED) {
    m.reply.close();
    return;
  }
  let r: number;
  try {
    x.__stack_pointer.value = m.stackTop;
    x.__wasm_init_tls(m.block);
    r = x.armu_wasm_linux_worker_run(m.handle);
  } catch (e) {
    Atomics.store(state, 0, FAILED);
    failed(String(e));
    return;
  }
  Atomics.store(state, 1, r);
  Atomics.store(state, 0, LEFT);
  m.reply.close();
}

/**
 * Answers the attach messages that arrive on `source`, as the worker's own port does once this entry is imported: for a MessagePort whose other end the
 * embedder gave a session (Session.attachWorkers), in a worker that receives it from elsewhere. Other messages are left to the embedder.
 */
export function answerAttach(source: AttachSource): void {
  source.addEventListener('message', (event) => {
    if (isAttach(event.data)) work(event.data);
  });
  (source as { start?(): void }).start?.();
}

// The worker's own port: the global scope of a worker of the web, parentPort in a worker of Node. On a main thread there is none, and only answerAttach is of use.
async function ownPort(): Promise<AttachSource | null> {
  const g = globalThis as { WorkerGlobalScope?: abstract new () => unknown; process?: { versions?: { node?: string } } };
  if (typeof g.WorkerGlobalScope === 'function' && globalThis instanceof g.WorkerGlobalScope) return globalThis as unknown as AttachSource;
  if (g.process?.versions?.node === undefined) return null;
  const { parentPort } = (await import('node:worker_threads' as string)) as { parentPort: AttachSource | null };
  return parentPort;
}

const port = await ownPort();
if (port !== null) answerAttach(port);
