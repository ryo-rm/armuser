import fs from 'node:fs';
import { packAot, type AotPage } from '@armuser/core';
import { start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { jitTest as test } from './fixtures.ts';
import { roundTrip, seekReplay } from '../replay.ts';
import { REPLAY } from '../step_guests.ts';

// The package supplies wasm32. A wasm64 preset also supplies the other three engines.
async function engines(plain: Uint8Array, jit: Uint8Array, aot: Uint8Array) {
  const pages: AotPage[] = [];
  const compiler = { module: jit, jit: { threshold: 0 } };
  using seed = await start({ ...compiler, elf: REPLAY, argv: ['guest'], host: memoryHost(), aotRecord: page => void pages.push(page) });
  seed.step(4097);
  const bundle = packAot(pages).map(b => new WebAssembly.Module(b as Uint8Array<ArrayBuffer>));
  return [{ module: plain }, compiler, { module: aot, aot: bundle }];
}

test('each engine replays every recording across the available widths', async ({ moduleBytes, plainJitBytes, jitModules }) => {
  const all = await engines(plainJitBytes, jitModules.jit, jitModules.aot);
  if (!Buffer.from(plainJitBytes).equals(moduleBytes)) {
    const installed = (name: string) => fs.readFileSync(new URL(import.meta.resolve(`@armuser/linux/armuser_linux_${name}.wasm`)));
    all.push(...await engines(moduleBytes, installed('jit'), installed('aot')));
  }
  for (const source of all) await roundTrip(source, all);
});

test('seeks through steps, host entries and instructions on the preset engines', async ({ moduleBytes, plainJitBytes, jitModules }) => {
  const [plain, jit, aot] = await engines(plainJitBytes, jitModules.jit, jitModules.aot);
  if (!Buffer.from(plainJitBytes).equals(moduleBytes)) await seekReplay(plain);
  await seekReplay(jit);
  await seekReplay(aot);
});
