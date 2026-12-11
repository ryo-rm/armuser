// The checks of guest threads on workers in a browser, served by serve.ts. The page is opened first without the isolation headers (under /plain/),
// where it checks that attach is refused, then goes on to itself with the headers and the result of that check, and runs the others there. Each check
// is a line on the page; the whole result is JSON in #result, in the title ("pass" or "fail") and posted to /result.
import { start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';

const lines = document.getElementById('lines');
const show = (name, pass, detail) => {
  const li = document.createElement('li');
  li.textContent = `${pass ? 'PASS' : 'FAIL'} ${name}: ${detail}`;
  li.className = pass ? 'pass' : 'fail';
  lines.append(li);
};
const describe = (e) => `${e.code ?? e.name}: ${e.message}`;

// Runs one task of session.js in a new module worker, which is terminated after it.
async function inWorker(task, transfer = []) {
  const w = new Worker(new URL('./session.js', import.meta.url), { type: 'module' });
  try {
    const answer = await new Promise((resolve, reject) => {
      w.addEventListener('message', (e) => resolve(e.data), { once: true });
      w.addEventListener('error', (e) => reject(new Error(e.message || 'the worker failed to load')), { once: true });
      w.postMessage(task, transfer);
    });
    if (!answer.ok) throw Object.assign(new Error(answer.error.message), answer.error);
    return answer.value;
  } finally {
    w.terminate();
  }
}

// A check whose function throws fails, with the error as its detail.
async function check(name, run) {
  try {
    const { pass, detail, ...values } = await run();
    show(name, pass, detail);
    return { name, pass, detail, ...values };
  } catch (e) {
    show(name, false, describe(e));
    return { name, pass: false, detail: describe(e) };
  }
}

const refusedFor = (e, pattern) => e?.code === 'ERR_ARMUSER_UNIMPL' && pattern.test(e.message);

async function notIsolated() {
  return check('3. attach on a page without the isolation headers is refused', async () => {
    try {
      await inWorker({ task: 'refusal' });
      return { pass: false, detail: 'attach resolved' };
    } catch (e) {
      return { pass: refusedFor(e, /not cross-origin isolated/), detail: describe(e) };
    }
  });
}

async function mainThread() {
  return check('2. attach from the main thread is refused', async () => {
    const elf = new Uint8Array(await (await fetch(new URL('../../../../build/guests/threads', import.meta.url))).arrayBuffer());
    const module = new URL('../../dist/armuser_linux_threads.wasm', import.meta.url);
    const session = await start({ module, elf, argv: ['threads', 'compute'], host: memoryHost({ stdin: new Uint8Array(0) }), processors: 4 });
    const w = new Worker(new URL('./guest.js', import.meta.url), { type: 'module' });
    try {
      await session.attachWorkers([w]);
      return { pass: false, detail: 'attach resolved' };
    } catch (e) {
      return { pass: refusedFor(e, /run the session in a worker/), detail: describe(e) };
    } finally {
      session.free();
      w.terminate();
    }
  });
}

const runOk = (r) => r.outcome?.kind === 'exit' && r.outcome.code === 0 && r.out.startsWith('compute ');

async function isolated(plain) {
  const checks = [];
  let alone;
  checks.push(await check('1. a session in a module worker with 4 guest workers it creates', async () => {
    alone = await inWorker({ task: 'compute', n: 0 });
    const four = await inWorker({ task: 'compute', n: 4 });
    const faster = navigator.hardwareConcurrency < 5 || four.ms < alone.ms;
    return {
      pass: runOk(alone) && runOk(four) && four.out === alone.out && faster,
      detail: `0 workers ${alone.ms.toFixed(0)} ms, 4 workers ${four.ms.toFixed(0)} ms (${(alone.ms / four.ms).toFixed(2)}x), output ${four.out === alone.out ? 'equal' : 'different'}: ${four.out.trim()}`,
      ms0: alone.ms, ms4: four.ms, out: four.out, chunks: four.chunks, sharedChunks: four.sharedChunks,
    };
  }));
  checks.push(await mainThread());
  checks.push(plain ?? { name: '3. attach on a page without the isolation headers is refused', pass: false, detail: 'not run: open the page under /plain/ first' });
  show(checks.at(-1).name, checks.at(-1).pass, `${checks.at(-1).detail} (on the page under /plain/)`);
  checks.push(await check('4. MessagePorts to workers of the page, answerAttach at the other end', async () => {
    const made = Array.from({ length: 4 }, () => new Worker(new URL('./guest.js', import.meta.url), { type: 'module' }));
    try {
      const ports = made.map((w) => {
        const { port1, port2 } = new MessageChannel();
        w.postMessage({ port: port2 }, [port2]);
        return port1;
      });
      const r = await inWorker({ task: 'ports', ports }, ports);
      return {
        pass: runOk(r) && r.out === alone.out,
        detail: `4 ports ${r.ms.toFixed(0)} ms, output ${r.out === alone.out ? 'equal' : 'different'}`,
        ms: r.ms, chunks: r.chunks, sharedChunks: r.sharedChunks,
      };
    } finally {
      for (const w of made) w.terminate();
    }
  }));
  checks.push(await check('5. host APIs on the loader\'s copies', async () => {
    const controls = await inWorker({ task: 'controls' });
    const { chunks, sharedChunks } = checks[0];
    return {
      pass: runOk(alone) && chunks > 0 && sharedChunks === 0,
      detail: `crypto.getRandomValues filled AT_RANDOM and TextDecoder decoded ${chunks} stdout chunks, ${sharedChunks} of them shared; on a shared view TextDecoder ${controls.textDecoderRefusesShared ? 'throws' : 'works'}, getRandomValues ${controls.getRandomValuesRefusesShared ? 'throws' : 'works'}`,
      ...controls,
    };
  }));
  return checks;
}

async function report(result) {
  document.getElementById('result').textContent = JSON.stringify(result, null, 2);
  document.title = result.pass ? 'pass' : 'fail';
  await fetch('/result', { method: 'POST', body: JSON.stringify(result) }).catch(() => {});
}

const PLAIN = '/plain';
if (!crossOriginIsolated) {
  const plain = await notIsolated();
  if (location.pathname.startsWith(`${PLAIN}/`)) location.replace(`${location.pathname.slice(PLAIN.length)}?plain=${encodeURIComponent(JSON.stringify(plain))}`);
  else await report({ userAgent: navigator.userAgent, pass: false, checks: [plain], detail: 'the page is not cross-origin isolated: serve it with serve.ts' });
} else {
  const given = new URLSearchParams(location.search).get('plain');
  const checks = await isolated(given ? JSON.parse(given) : undefined);
  await report({ userAgent: navigator.userAgent, hardwareConcurrency: navigator.hardwareConcurrency, pass: checks.every((c) => c.pass), checks });
}
