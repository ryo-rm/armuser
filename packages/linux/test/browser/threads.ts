import { start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';

export const guestWorker = (): Worker => new Worker(new URL('./guest.ts', import.meta.url), { type: 'module' });

export async function guest(): Promise<Uint8Array<ArrayBuffer>> {
  const response = await fetch('/threads');
  if (!response.ok) throw new Error(`threads guest: ${response.status} ${response.url}`);
  return new Uint8Array(await response.arrayBuffer());
}

export async function threadSession(dir: string, stdout?: (bytes: Uint8Array) => void) {
  return start({
    module: `${dir}/armuser_linux_threads.wasm`, elf: await guest(), argv: ['threads', 'compute'],
    processors: 4, host: memoryHost({ stdin: new Uint8Array(), stdout }),
  });
}
