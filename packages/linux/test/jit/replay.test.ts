import fs from 'node:fs';
import path from 'node:path';
import { packAot, type AotPage } from '@armuser/core';
import { start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { jitBuilt, jitKind, plainBuilt } from '../../../../tests/support/jit.ts';
import { jitTest as test } from './fixtures.ts';
import { roundTrip, seekReplay } from '../replay.ts';
import { REPLAY } from '../step_guests.ts';

async function preset(plain: Uint8Array, jit: Uint8Array, aot: Uint8Array) {
  const pages: AotPage[] = [];
  const compiler = { module: jit, jit: { threshold: 0 } };
  using seed = await start({ ...compiler, elf: REPLAY, argv: ['guest'], host: memoryHost(), aotRecord: page => void pages.push(page) });
  seed.step(4097);
  const bundle = packAot(pages).map(b => new WebAssembly.Module(b as Uint8Array<ArrayBuffer>));
  return { pointerWidth: pages[0].header.pointerWidth, engines: [{ module: plain }, compiler, { module: aot, aot: bundle }] };
}

test('each engine replays every recording across the available widths', async ({ jit, plainJitBytes, jitModules }) => {
  const { pointerWidth, engines } = await preset(plainJitBytes, jitModules.jit, jitModules.aot);
  // CI builds one Linux width per job. A second compiled preset supplies all three engines.
  const other = path.resolve(jit.dir, '../..', pointerWidth === 4 ? 'wasm64' : 'wasm32', 'jit');
  if (fs.existsSync(other)) {
    const compiled = (name: string) => fs.readFileSync(jitBuilt(jitKind(name), other));
    const sibling = await preset(fs.readFileSync(plainBuilt(other)), compiled('armuser_linux_jit.wasm'), compiled('armuser_linux_aot.wasm'));
    engines.push(...sibling.engines);
  }
  for (const source of engines) await roundTrip(source, engines);
});

test('seeks through steps, host entries and instructions on the preset engines', async ({ plainJitBytes, jitModules }) => {
  const { engines } = await preset(plainJitBytes, jitModules.jit, jitModules.aot);
  for (const engine of engines) await seekReplay(engine);
});
