import { env } from 'cloudflare:workers';
import { afterEach, describe, expect, test, vi } from 'vitest';
import worker from '../src/index';

const post = (body: BodyInit) => {
  const waited: Promise<unknown>[] = [];
  const context = { waitUntil: (promise: Promise<unknown>) => { waited.push(promise); }, passThroughOnException: () => {} } as unknown as ExecutionContext;
  return { waited, response: worker.fetch(new Request('https://example.com/', { method: 'POST', body, duplex: 'half' } as RequestInit), env, context) };
};
const text = async (response: Response) => new TextDecoder().decode(await response.arrayBuffer());
const idle = (ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms));
const counting = () => {
  const original = WebAssembly.instantiate.bind(WebAssembly) as (m: WebAssembly.Module, i: WebAssembly.Imports) => Promise<WebAssembly.Instance>;
  const freed = Promise.withResolvers<void>(), started = Promise.withResolvers<void>();
  const calls = { started: started.promise, released: freed.promise, made: 0, freed: 0, steps: 0, running: 0 };
  vi.spyOn(WebAssembly, 'instantiate').mockImplementation((async (module: WebAssembly.Module, imports: WebAssembly.Imports) => {
    const instance = await original(module, imports);
    calls.made++;
    const exports = { ...instance.exports } as Record<string, (...a: unknown[]) => unknown>;
    const { armu_wasm_linux_free: free, armu_wasm_linux_step: step } = exports;
    exports.armu_wasm_linux_free = (...args) => { const result = free(...args); if (++calls.freed === 2) freed.resolve(); return result; };
    let stepped = false;
    exports.armu_wasm_linux_step = (...args) => {
      const result = step(...args);
      calls.steps++;
      if (!stepped && ++calls.running === 2) started.resolve();
      stepped = true;
      return result;
    };
    return { exports };
  }) as never);
  return calls;
};

afterEach(() => { vi.restoreAllMocks(); });

describe('a POST', () => {
  test('answers 200 with the count of each distinct line of the body, in order, as uniq -c prints it', async () => {
    const response = await post('pear\napple\npear\nfig\napple\npear\n').response;
    expect([response.status, await text(response)]).toEqual([200, '      2 apple\n      1 fig\n      3 pear\n']);
  });

  test('of 20 000 lines, 500 of them distinct, counts them all', async () => {
    const body = Array.from({ length: 20_000 }, (_, i) => `line ${i % 500}\n`).join('');
    const counted = (await text(await post(body).response)).trimEnd().split('\n');
    expect([counted.length, counted[0], counted.every((l) => l.startsWith('     40 line '))]).toEqual([500, '     40 line 0', true]);
  });

  test('of no bytes answers 200 with nothing', async () => {
    const response = await post('').response;
    expect([response.status, await text(response)]).toEqual([200, '']);
  });

  test('whose body arrives in pieces is read as it comes', async () => {
    const pieces = ['b\nb', '\na\n', 'b\n'];
    const body = new ReadableStream<Uint8Array>({ async pull(c) { await idle(5); const piece = pieces.shift(); if (piece === undefined) c.close(); else c.enqueue(new TextEncoder().encode(piece)); } }, { highWaterMark: 0 });
    expect(await text(await post(body).response)).toBe('      1 a\n      3 b\n');
  });

  test('whose body fails reports an error', async () => {
    const body = new ReadableStream<Uint8Array>({ pull(c) { c.error(new Error('the client went away')); } }, { highWaterMark: 0 });
    const response = await post(body).response;
    expect(response.status).toBe(500);
  });

  test('with a cancelled response still reads all 2 000 body pieces and frees both guests', async () => {
    const calls = counting();
    let sent = 0;
    const body = new ReadableStream<Uint8Array>({
      async pull(c) {
        if (sent >= 2_000) { c.close(); return; }
        await idle(1);
        c.enqueue(new TextEncoder().encode(Array.from({ length: 10 }, (_, i) => `line ${sent * 10 + i}\n`).join('')));
        sent++;
      },
    }, { highWaterMark: 0 });
    const response = await post(body).response;
    await response.body!.cancel();
    await calls.released;
    expect([calls.made, calls.freed, sent]).toEqual([2, 2, 2_000]);
  });

  test('that exhausts the budget reports failure and cancels the upload before EOF', async () => {
    const calls = counting();
    let pulls = 0, cancelled = false;
    const chunk = new TextEncoder().encode('x\n'.repeat(4096));
    const body = new ReadableStream<Uint8Array>({
      pull(c) {
        if (++pulls > 512) c.close();
        else c.enqueue(chunk);
      },
      cancel() { cancelled = true; },
    }, { highWaterMark: 0 });
    const response = await post(body).response;
    expect([response.status, await text(response)]).toEqual([503, 'Command budget exhausted']);
    expect(pulls).toBeGreaterThan(1);
    expect([calls.made, calls.freed, cancelled]).toEqual([2, 2, true]);
  });
});

describe('a request whose body does not come', () => {
  test('is waited for with no guest run: neither command is stepped while the body is silent, and the answer comes with the end of it', async () => {
    const calls = counting();
    let end!: () => void;
    const body = new ReadableStream<Uint8Array>({ start(c) { end = () => { c.enqueue(new TextEncoder().encode('b\na\nb\n')); c.close(); }; } });
    const response = post(body).response;
    await calls.started;
    await idle(0);
    const before = calls.steps;
    await idle(0);
    expect([before > 0, calls.steps - before]).toEqual([true, 0]);
    end();
    expect(await text(await response)).toBe('      1 a\n      2 b\n');
  });
});
