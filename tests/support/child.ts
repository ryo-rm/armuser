import { spawn } from 'node:child_process';
import type { TestContext } from 'vitest';

interface ChildOptions {
  cwd?: string;
  /** An undefined value removes the inherited variable. */
  env?: NodeJS.ProcessEnv;
  input?: string | Uint8Array;
  fd3?: number;
  timeout?: number;
  maxBuffer?: number;
  allowFailure?: boolean;
  encoding?: 'utf8' | 'buffer';
}

interface ChildResult<T> {
  status: number | null;
  signal: NodeJS.Signals | null;
  timedOut: boolean;
  stdout: T;
  stderr: T;
}

export function childRunner(context?: Pick<TestContext, 'signal' | 'onTestFinished'>) {
  function runChild(command: string, args: readonly string[], options: ChildOptions & { encoding: 'buffer' }): Promise<ChildResult<Buffer>>;
  function runChild(command: string, args: readonly string[], options?: ChildOptions & { encoding?: 'utf8' }): Promise<ChildResult<string>>;
  async function runChild(command: string, args: readonly string[], options: ChildOptions = {}): Promise<ChildResult<string | Buffer>> {
    const signal = context?.signal;
    signal?.throwIfAborted();
    const group = process.platform !== 'win32';
    const child = spawn(command, args, {
      cwd: options.cwd, env: { ...process.env, ...options.env }, detached: group,
      stdio: ['pipe', 'pipe', 'pipe', options.fd3 ?? 'ignore'],
    });
    let closed = false, killed = false;
    let failure: Error | undefined;
    const stop = (): void => {
      if (closed || killed || !child.pid) return;
      try {
        if (group) process.kill(-child.pid, 'SIGKILL');
        else child.kill('SIGKILL');
        killed = true;
      } catch (error) {
        if ((error as NodeJS.ErrnoException).code === 'ESRCH') return;
        failure = error as Error;
        // A descendant we cannot signal may still hold either pipe open.
        child.stdout?.destroy();
        child.stderr?.destroy();
        child.kill('SIGKILL');
      }
    };
    const interrupted = (name: NodeJS.Signals): void => {
      stop();
      // Keep Node's default termination when no other handler owns the signal.
      if (process.listenerCount(name) === 0) process.kill(process.pid, name);
    };
    const capture = (stream: NodeJS.ReadableStream): Buffer[] => {
      const chunks: Buffer[] = [];
      let size = 0;
      stream.on('data', (chunk: Buffer) => {
        size += chunk.length;
        if (size <= (options.maxBuffer ?? 1 << 20)) chunks.push(chunk);
        else if (!failure) { failure = new Error(`${command} exceeded its output limit`); stop(); }
      });
      return chunks;
    };
    const out = capture(child.stdout!), err = capture(child.stderr!);
    child.once('error', error => { failure = error; });
    child.stdin!.on('error', (error: NodeJS.ErrnoException) => {
      if (error.code !== 'EPIPE') { failure = error; stop(); }
    });
    child.stdin!.end(options.input);
    // Descendants can keep the pipes open after their leader exits.
    child.once('exit', stop);
    process.once('SIGTERM', interrupted);
    process.once('SIGINT', interrupted);
    process.once('exit', stop);
    process.once('disconnect', stop);
    signal?.addEventListener('abort', stop, { once: true });
    let timedOut = false;
    const timer = options.timeout === undefined ? undefined : setTimeout(() => { timedOut = true; stop(); }, options.timeout);
    const done = new Promise<void>(resolve => child.once('close', () => { closed = true; resolve(); }));
    context?.onTestFinished(async () => { stop(); await done; });
    await done;
    clearTimeout(timer);
    signal?.removeEventListener('abort', stop);
    process.removeListener('SIGTERM', interrupted);
    process.removeListener('SIGINT', interrupted);
    process.removeListener('exit', stop);
    process.removeListener('disconnect', stop);
    signal?.throwIfAborted();
    if (failure) throw failure;
    const stderr = Buffer.concat(err), stdout = Buffer.concat(out);
    if (!options.allowFailure && child.exitCode !== 0) throw new Error(`${command} ended with ${child.signalCode ?? child.exitCode}\n${stderr}`);
    const bytes = options.encoding === 'buffer';
    return { status: child.exitCode, signal: child.signalCode, timedOut, stdout: bytes ? stdout : stdout.toString(), stderr: bytes ? stderr : stderr.toString() };
  }
  return runChild;
}

export type RunChild = ReturnType<typeof childRunner>;
