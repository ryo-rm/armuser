// A run of a guest on the module the package ships, read as text: what the program printed on its standard output and error, then how it ended.
import { run, type DriveHooks, type Host } from '@armuser/linux';
import { ending } from '../../../tests/support/hosts.ts';

/** What a function that makes a host is given: no input, and the sink for what the guest prints. */
export interface Streams {
  stdin: Uint8Array;
  stdout: (chunk: Uint8Array) => void;
  stderr: (chunk: Uint8Array) => void;
}

/** Runs `elf` on a host that `makeHost` makes, and returns its output followed by "exit N" or the stop that ended it. */
export async function transcript(module: WebAssembly.Module, makeHost: (io: Streams) => Host & DriveHooks & Partial<Disposable>, elf: Uint8Array, argv: string[], memoryMiB = 64): Promise<string> {
  const out: Buffer[] = [];
  const sink = (chunk: Uint8Array) => { out.push(Buffer.from(chunk)); };
  const host = makeHost({ stdin: new Uint8Array(0), stdout: sink, stderr: sink });
  using resources = new DisposableStack();
  const dispose = host[Symbol.dispose];
  if (dispose) resources.defer(() => dispose.call(host));
  const outcome = await run({ module, elf, argv, memoryBytes: memoryMiB * 2 ** 20, host });
  return Buffer.concat(out).toString('latin1') + ending(outcome);
}
