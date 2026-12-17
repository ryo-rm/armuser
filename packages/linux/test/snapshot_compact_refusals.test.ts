// What a compact snapshot is refused for by the loader and the layer, with the module that the public API takes: the shipped module with its exports changed
// (patched_module.ts), and a run that the layer cannot give a page source. The refusals that the module decides are tested natively (crates/wasm/tests/areas.rs).
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { start } from '@armuser/linux';
import { withExports } from './patched_module.ts';
import { RESERVE, TINY_OUTCOME, tinyRun, type Loaded } from './snapshot_run.ts';

const refusal = (code: string, message: RegExp) => expect.objectContaining({ name: 'ArmuserError', code, message: expect.stringMatching(message) });

const test = base
  .extend('patched', ({ moduleBytes: linuxBytes }) => (edit: Parameters<typeof withExports>[1]): Loaded['module'] => withExports(linuxBytes, edit) as unknown as Loaded['module'])
  .extend('options', ({ loaded }) => (module: Loaded['module'], more = {}) => { const { fingerprint: _, ...rest } = tinyRun(loaded, { compactReserveBytes: RESERVE, ...more }); return { ...rest, module }; });

describe('a build of the module that is not the shipped one', () => {
  test('that exports no armu_wasm_linux_set_page_source runs, and its compact snapshot is refused with ERR_ARMUSER_UNIMPL', async ({ options, patched }) => {
    using session = await start(options(patched((entries) => entries.filter((e) => e.name !== 'armu_wasm_linux_set_page_source'))));
    expect(() => session.compactSnapshot()).toThrow(refusal('ERR_ARMUSER_UNIMPL', /this build of the module has no compact snapshot/));
    expect(session.step()).toEqual(TINY_OUTCOME);
  });

  test('that exports no armu_wasm_compact_reserve is refused by start with a reserve, and starts without one', async ({ patched, options }) => {
    const module = patched((entries) => entries.filter((e) => e.name !== 'armu_wasm_compact_reserve'));
    await expect(start(options(module))).rejects.toThrow(refusal('ERR_ARMUSER_UNIMPL', /this build of the module has no compact snapshot/));
    using session = await start(options(module, { compactReserveBytes: 0 }));
    expect(session.step()).toEqual(TINY_OUTCOME);
  });

  test('that exports a mutable global is refused with ERR_ARMUSER_UNIMPL, naming it, and the session runs on', async ({ options, patched }) => {
    // The module has one global, its stack pointer, which is mutable.
    using session = await start(options(patched((entries) => [...entries, { name: 'g', kind: 3, index: 0 }])));
    expect(() => session.compactSnapshot()).toThrow(refusal('ERR_ARMUSER_UNIMPL', /the module exports the mutable global g, which the compact format has no place for/));
    expect(session.pageSourceTotals()).toBeNull();
    expect(session.step()).toEqual(TINY_OUTCOME);
  });
});

describe('a session that records first touches', () => {
  test('has its compact snapshot refused by the layer with ERR_ARMUSER_UNIMPL, naming the entry, and is left as it was', async ({ loaded }) => {
    using session = await start(tinyRun(loaded, { compactReserveBytes: RESERVE, firstTouchFrames: 8 }));
    const refused = refusal('ERR_ARMUSER_UNIMPL', /armu_wasm_linux_set_page_source: not implemented \(ARMU_ERR_UNIMPL\)$/);
    expect(() => session.compactSnapshot()).toThrow(refused);
    expect(session.pageSourceTotals()).toBeNull();
    // The page source of the failed writer was taken away again: the next try is refused by the layer too, and not for having a page source.
    expect(() => session.compactSnapshot()).toThrow(refused);
    expect(session.step()).toEqual(TINY_OUTCOME);
  });
});
