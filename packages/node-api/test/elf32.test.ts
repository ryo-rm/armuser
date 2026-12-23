import { expect, test } from 'vitest';
import { loadAddon, start, type StartOptions } from '@armuser/node-api';

test('ELF32 refuses Node-API stand-ins and add-ons before loading assets', async () => {
  const elf = Uint8Array.of(0x7f, 0x45, 0x4c, 0x46, 1);
  const refusal = { code: 'ERR_ARMUSER_UNIMPL', message: expect.stringContaining('ELF32') };
  await expect(start({ elf } as StartOptions)).rejects.toMatchObject(refusal);
  await expect(loadAddon(elf)).rejects.toMatchObject(refusal);
});
