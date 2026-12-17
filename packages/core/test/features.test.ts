// The architecture features and levels of the core through the loader: the table, the sets, an engine with fewer features, and the levels by name.
// levels.test.ts compares the sets of the levels with Arm's description.
import { describe, expect } from 'vitest';
import type { Core } from '@armuser/core';
import { coreTest as test } from './fixtures.ts';
import { CODE, RWX, words } from './module.ts';

const unimplemented = { name: 'ArmuserError', code: 'ERR_ARMUSER_UNIMPL' };
const HWCAP_FP_ASIMD_CPUID = 0x803n, HWCAP_ATOMICS = 0x100n;
const CASB_W0_W0_X1 = 0x08a07c20, ID_AA64ISAR0_EL1 = (0xd5380600 >>> 5) & 0xffff;

describe('the features', () => {
  test.for(['FEAT_FP', 'FEAT_AdvSIMD', 'FEAT_LSE'])('the table names %s', (name, { featuresByName: byName }) => {
    expect(byName.has(name)).toBe(true);
  });

  test('the base set is FEAT_FP and FEAT_AdvSIMD', ({ core, featuresByName: byName }) => {
    expect(core.baseFeatures).toBe(byName.get('FEAT_FP')!.mask | byName.get('FEAT_AdvSIMD')!.mask);
  });

  test('every feature of the default set is in the table', ({ core }) => {
    const table = core.features().reduce((set, f) => set | f.mask, 0n);
    expect(core.defaultFeatures & ~table).toBe(0n);
  });
});

describe('an engine', () => {
  // One CASB of FEAT_LSE, run on an engine with the features: the hwcaps and ID_AA64ISAR0_EL1 of the engine, and the event of the run.
  function atomics(core: Core, features?: bigint | string[]) {
    using engine = core.newEngine({ features });
    engine.mapDirect(CODE, 65536n, RWX);
    engine.write(CODE, words(CASB_W0_W0_X1));
    using cpu = engine.newCpu();
    cpu.state.pc = CODE;
    cpu.state.setX(1, CODE + 0x8000n);
    const event = cpu.run({ budget: 1n, exact: true });
    return { features: engine.features, hwcap: engine.hwcaps().hwcap, isar0: cpu.sysregRead(ID_AA64ISAR0_EL1), event, text: cpu.eventText() };
  }

  test('has every feature of the core by default', ({ core }) => {
    expect(atomics(core).features).toBe(core.defaultFeatures);
  });

  test('by default reports FP, ASIMD, ATOMICS and CPUID in the hwcaps', ({ core }) => {
    expect(atomics(core).hwcap & (HWCAP_FP_ASIMD_CPUID | HWCAP_ATOMICS)).toBe(HWCAP_FP_ASIMD_CPUID | HWCAP_ATOMICS);
  });

  test('with FEAT_LSE reports it in the hwcaps and in ID_AA64ISAR0_EL1, and runs its instructions', ({ core }) => {
    expect(atomics(core, ['FEAT_FP', 'FEAT_AdvSIMD', 'FEAT_LSE'])).toMatchObject({ hwcap: HWCAP_FP_ASIMD_CPUID | HWCAP_ATOMICS, isar0: 2n << 20n, event: { kind: 'yield', reason: 'budget' } });
  });

  test('with the base set alone reports no atomics, and an instruction of FEAT_LSE is undefined, by the name of the feature', ({ core }) => {
    expect(atomics(core, core.baseFeatures)).toMatchObject({ hwcap: HWCAP_FP_ASIMD_CPUID, isar0: 0n, event: { kind: 'fault', fault: 'undefined' }, text: 'FEAT_LSE is disabled for this engine' });
  });

  test.for([
    ['an empty list', []],
    ['a list without the base', ['FEAT_FP']],
  ] satisfies [string, string[]][])('%s is a RangeError', ([, features], { core }) => {
    expect(() => core.newEngine({ features })).toThrow(RangeError);
  });

  test.for([
    ['a name the core does not have', () => ['FEAT_FP', 'FEAT_AdvSIMD', 'FEAT_NONE']],
    ['a bit of the first word that no feature has', (core: Core) => core.defaultFeatures | (1n << 63n)],
    ['a bit of the second word', (core: Core) => core.defaultFeatures | (1n << 64n)],
  ] as const)('%s is ERR_ARMUSER_UNIMPL', ([, features], { core }) => {
    expect(() => core.newEngine({ features: features(core) })).toThrow(expect.objectContaining(unimplemented));
  });
});

describe('the levels of the architecture', () => {
  test('are the sixteen from v8.0 to v9.5, v9.0 after v8.9', ({ core }) => {
    const levels = core.levels();
    expect([levels.length, levels[0], levels[9], levels[10], levels.at(-1)]).toEqual([16, 'v8.0', 'v8.9', 'v9.0', 'v9.5']);
  });

  test('v8.0 is the base set, and lacks nothing', ({ core }) => {
    expect(core.level('v8.0')).toEqual({ features: core.baseFeatures, missing: [] });
  });

  test('v8.3 lacks pointer authentication', ({ core }) => {
    expect(core.level('v8.3').missing).toEqual(['FEAT_PAuth']);
  });

  test('the set of v8.4 holds the set of v8.3 and more', ({ core }) => {
    const v83 = core.level('v8.3').features, v84 = core.level('v8.4').features;
    expect([v83 & ~v84, v84 > v83]).toEqual([0n, true]);
  });

  test('an engine takes the set of a level', ({ core }) => {
    const { features } = core.level('v8.4');
    using engine = core.newEngine({ features });
    expect(engine.features).toBe(features);
  });

  test.for(['v8', 'V8.0', 'v9.6', '', 'v8.0\0x'])('the name %j is a RangeError', (name, { core }) => {
    expect(() => core.level(name)).toThrow(RangeError);
  });
});
