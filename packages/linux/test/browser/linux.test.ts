import { beforeAll, describe, expect, inject, test as base } from 'vitest';
import { commands, server } from 'vitest/browser';
import { loadCore, packAot, type AotPage } from '@armuser/core';
import { drive, start, type CompiledCodeOptions } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { elf } from '../../../../tests/support/arm_guest.ts';
import { inWorker } from './client.ts';
import { features } from './features.ts';
import { guest, guestWorker, threadSession } from './threads.ts';
import type {} from '../../../../tests/support/projects.ts';

const build = inject('browserBuild');
const supported = features();
const test = base
  .extend('requireFeatures', () => (...needs: (keyof typeof supported)[]) => {
    const missing = needs.filter((name) => !supported[name]);
    if (missing.length) throw new Error(`${server.browser} lacks ${missing.join(', ')}`);
  })
  .extend('moduleDir', ({ requireFeatures }) => {
    if (build.width === 'wasm64') requireFeatures('memory64');
    return build.dir;
  })
  .extend('compiledDir', ({ moduleDir, requireFeatures }) => {
    requireFeatures('tail calls');
    return `${moduleDir}/jit`;
  })
  .extend('sharedModuleDir', ({ skip }) => {
    skip(build.width !== 'wasm32', 'the shared Linux module is built only by wasm32');
    return build.dir;
  })
  .extend('threadsDir', ({ sharedModuleDir, requireFeatures }) => {
    requireFeatures('shared memory');
    return sharedModuleDir;
  })
  .extend('count', () => async (module: string, options?: CompiledCodeOptions) => {
    let out = '';
    const host = memoryHost({ stdin: new Uint8Array(), stdout: (b) => { out += new TextDecoder().decode(b); } });
    using session = await start({ module, elf: await guest(), argv: ['threads', 'count'], host, ...options });
    expect(await drive(session)).toEqual({ kind: 'exit', code: 0 });
    expect(out.trim()).toBe('counter 80000 ids 1 2 3 4');
    return options && session.jitStats();
  });

beforeAll(() => {
  expect(crossOriginIsolated, 'the Vitest page needs COOP same-origin and COEP require-corp').toBe(true);
  console.log(`${server.browser} ${build.width} feature probes`, supported);
});

describe(build.width, () => {
  test('Linux interpreter runs threads count', async ({ moduleDir, count }) => {
    await count(`${moduleDir}/armuser_linux.wasm`);
  });

  test('Linux interpreter runs an ELF32 guest', async ({ moduleDir }) => {
    const out: number[] = [];
    const host = memoryHost({ stdout: (bytes) => out.push(...bytes) });
    using session = await start({ module: `${moduleDir}/armuser_linux.wasm`, elf, argv: ['guest'], host });
    expect(await drive(session)).toEqual({ kind: 'exit', code: 3 });
    expect(out).toEqual([65, 0, 10]);
  });

  test.skipIf(!build.compiled)('Linux JIT executes guest code and Linux AOT replays its pages', async ({ compiledDir, count }) => {
    const pages: AotPage[] = [];
    const jit = await count(`${compiledDir}/armuser_linux_jit_float.wasm`, { jit: { threshold: 0 }, aotRecord: (p) => pages.push(p) });
    expect(jit?.insns).toBeGreaterThan(0);
    const aot = await Promise.all(packAot(pages).map((bytes) => WebAssembly.compile(bytes as Uint8Array<ArrayBuffer>)));
    const replay = await count(`${compiledDir}/armuser_linux_aot_float.wasm`, { aot });
    expect(replay?.aotMatches).toBeGreaterThan(0);
    expect(replay?.insns).toBeGreaterThan(0);
  });

  test.skipIf(!build.compiled)('relaxed SIMD core JIT executes a guest loop', async ({ compiledDir, requireFeatures }) => {
    requireFeatures('relaxed SIMD');
    const core = await loadCore({ module: `${compiledDir}/armuser_core_jit_relaxed.wasm` });
    using engine = core.newEngine({ jit: { threshold: 0 } });
    engine.mapDirect(0x10000, 0x10000, { read: true, write: true, execute: true });
    // fmla v0.4s, v1.4s, v2.4s; subs x0, x0, #1; b.ne loop; svc #0
    engine.write(0x10000, new Uint8Array(new Uint32Array([0x4e22cc20, 0xf1000400, 0x54ffffc1, 0xd4000001]).buffer));
    using cpu = engine.newCpu();
    cpu.state.pc = 0x10000n;
    cpu.state.setX(0, 1024n);
    expect(cpu.run()).toEqual({ kind: 'syscall', imm: 0 });
    expect(cpu.state.x(0)).toBe(0n);
    expect(engine.jitStats().insns).toBeGreaterThan(0);
  });

  test('shared memory refuses attach from the main thread', async ({ threadsDir }) => {
    using session = await threadSession(threadsDir);
    const worker = guestWorker();
    try {
      await expect(session.attachWorkers([worker])).rejects.toMatchObject({
        code: 'ERR_ARMUSER_UNIMPL', message: expect.stringMatching(/run the session in a worker/),
      });
    } finally {
      worker.terminate();
    }
  });

  test('attach is refused on a page without isolation headers', async ({ sharedModuleDir }) => {
    const result = await commands.nonIsolatedAttach(sharedModuleDir);
    console.log(`${server.browser} worker on a page without COOP or COEP`, result);
    if (!result.sharedMemory) throw new Error(`${server.browser} lacks shared Wasm memory in the session worker`);
    expect(result).toMatchObject({ pageIsolated: false, attach: 'rejected', code: 'ERR_ARMUSER_UNIMPL', message: expect.stringMatching(/not cross-origin isolated/) });
  });

  test('threads compute with zero workers, four workers and four transferred ports', async ({ threadsDir: dir, signal, annotate }) => {
    const alone = await inWorker({ dir, workers: 0 }, signal);
    expect.soft(alone.outcome).toEqual({ kind: 'exit', code: 0 });
    expect.soft(alone.out).toMatch(/^compute /);
    const four = await inWorker({ dir, workers: 4 }, signal);
    expect.soft(four.outcome).toEqual(alone.outcome);
    expect.soft(four.out).toBe(alone.out);
    expect.soft(four.chunks).toBeGreaterThan(0);
    expect.soft(four.sharedChunks).toBe(0);
    await annotate(`0 workers ${alone.ms.toFixed(0)} ms, 4 workers ${four.ms.toFixed(0)} ms on ${navigator.hardwareConcurrency} logical CPUs. ` +
      `Shared view accepted by TextDecoder: ${four.decoderAcceptsShared}, by getRandomValues: ${four.randomAcceptsShared}.`);

    const workers = Array.from({ length: 4 }, guestWorker);
    try {
      const ports = workers.map((worker) => {
        const { port1, port2 } = new MessageChannel();
        worker.postMessage({ port: port2 }, [port2]);
        return port1;
      });
      const throughPorts = await inWorker({ dir, workers: ports }, signal);
      expect(throughPorts.outcome).toEqual(alone.outcome);
      expect(throughPorts.out).toBe(alone.out);
    } finally {
      for (const worker of workers) worker.terminate();
    }
  });
});
