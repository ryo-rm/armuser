// The options of restore that are refused before the module is read: no module is needed.
import { describe, expect, test } from 'vitest';
import { restore } from '@armuser/linux';

describe('restore', () => {
  // A fork reads written pages back at once, which fetchPages cannot answer in a step.
  test('swapOut with fetchPages alone is a TypeError that says swapOut needs pageSource', async () => {
    const options = { module: new Uint8Array(0), host: {}, snapshot: { format: 'compact-1', head: new Uint8Array(0) }, fetchPages: async () => new Uint8Array(4096), swapOut: () => true };
    await expect(restore(options as unknown as Parameters<typeof restore>[0])).rejects.toThrow(expect.objectContaining({ name: 'TypeError', message: expect.stringMatching(/swapOut needs pageSource/) }));
  });
});
