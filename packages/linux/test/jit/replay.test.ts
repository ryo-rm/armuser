import fs from 'node:fs';
import { expect } from 'vitest';
import { record, replay, start } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { jitBuilt, jitKind } from '../../../../tests/support/jit.ts';
import { jitTest as test } from './fixtures.ts';
import { roundTrip } from '../replay.ts';
import { EXIT_ZERO } from '../step_guests.ts';

test('the installed interpreter replays the build interpreter and vice versa', async ({ moduleBytes, plainJitBytes }) => {
  await roundTrip(moduleBytes, plainJitBytes);
  await roundTrip(plainJitBytes, moduleBytes);
});

test('refuses compiled replay before loading the guest', async ({ loaded }) => {
  const host = record(memoryHost());
  const options = { elf: EXIT_ZERO, argv: [] };
  using s = await start({ ...loaded, ...options, host });
  s.step();
  for (const kind of ['jit', 'aot']) {
    const module = fs.readFileSync(jitBuilt(jitKind(`armuser_linux_${kind}.wasm`)));
    const code = kind === 'jit' ? { jit: { threshold: 0 } } : { aot: [] };
    await expect(start({ ...options, module, ...code, host: replay(host.tape()) })).rejects.toMatchObject({ code: 'ERR_ARMUSER_UNIMPL' });
  }
});
