// The architecture features and levels of the core through the loader: the table, the sets, an engine with fewer features, and the levels by name.
// levels.test.ts compares the sets of the levels with Arm's description.
import { beforeAll, describe, expect, test } from 'vitest';
import { loadCore, type Core, type Feature } from '@armuser/core';
import { CODE, RWX, moduleBytes, words } from './module.ts';

let core: Core, byName: Map<string, Feature>;
beforeAll(async () => {
  core = await loadCore({ module: moduleBytes() });
  byName = new Map(core.features().map((f) => [f.name, f]));
});

const unimplemented = { name: 'ArmuserError', code: 'ERR_ARMUSER_UNIMPL' };
const HWCAP_FP_ASIMD_CPUID = 0x803n, HWCAP_ATOMICS = 0x100n;
const CASB_W0_W0_X1 = 0x08a07c20, ID_AA64ISAR0_EL1 = (0xd5380600 >>> 5) & 0xffff;

describe('the features', () => {
  test.each(['FEAT_FP', 'FEAT_AdvSIMD', 'FEAT_LSE'])('the table names %s', (name) => {
    expect(byName.has(name)).toBe(true);
  });

  test('the base set is FEAT_FP and FEAT_AdvSIMD', () => {
    expect(core.baseFeatures).toBe(byName.get('FEAT_FP')!.mask | byName.get('FEAT_AdvSIMD')!.mask);
  });

  test('every feature of the default set is in the table', () => {
    const table = core.features().reduce((set, f) => set | f.mask, 0n);
    expect(core.defaultFeatures & ~table).toBe(0n);
  });
});

describe('an engine', () => {
  // One CASB of FEAT_LSE, run on an engine with the features: the hwcaps and ID_AA64ISAR0_EL1 of the engine, and the event of the run.
  function atomics(features?: bigint | string[]) {
    const engine = core.newEngine({ features });
    try {
      engine.mapDirect(CODE, 65536n, RWX);
      engine.write(CODE, words(CASB_W0_W0_X1));
      const cpu = engine.newCpu();
      cpu.state.pc = CODE;
      cpu.state.setX(1, CODE + 0x8000n);
      const event = cpu.run({ budget: 1n, exact: true });
      return { features: engine.features, hwcap: engine.hwcaps().hwcap, isar0: cpu.sysregRead(ID_AA64ISAR0_EL1), event, text: cpu.eventText() };
    } finally {
      engine.free();
    }
  }

  test('has every feature of the core by default', () => {
    expect(atomics().features).toBe(core.defaultFeatures);
  });

  test('by default reports FP, ASIMD, ATOMICS and CPUID in the hwcaps', () => {
    expect(atomics().hwcap & (HWCAP_FP_ASIMD_CPUID | HWCAP_ATOMICS)).toBe(HWCAP_FP_ASIMD_CPUID | HWCAP_ATOMICS);
  });

  test('with FEAT_LSE reports it in the hwcaps and in ID_AA64ISAR0_EL1, and runs its instructions', () => {
    expect(atomics(['FEAT_FP', 'FEAT_AdvSIMD', 'FEAT_LSE'])).toMatchObject({ hwcap: HWCAP_FP_ASIMD_CPUID | HWCAP_ATOMICS, isar0: 2n << 20n, event: { kind: 'yield', reason: 'budget' } });
  });

  test('with the base set alone reports no atomics, and an instruction of FEAT_LSE is undefined, by the name of the feature', () => {
    expect(atomics(core.baseFeatures)).toMatchObject({ hwcap: HWCAP_FP_ASIMD_CPUID, isar0: 0n, event: { kind: 'fault', fault: 'undefined' }, text: 'FEAT_LSE is disabled for this engine' });
  });

  test.each([
    ['an empty list', []],
    ['a list without the base', ['FEAT_FP']],
  ])('%s is a RangeError', (_, features) => {
    expect(() => core.newEngine({ features })).toThrow(RangeError);
  });

  test.each([
    ['a name the core does not have', () => ['FEAT_FP', 'FEAT_AdvSIMD', 'FEAT_NONE']],
    ['a bit of the first word that no feature has', () => core.defaultFeatures | (1n << 63n)],
    ['a bit of the second word', () => core.defaultFeatures | (1n << 64n)],
  ])('%s is ERR_ARMUSER_UNIMPL', (_, features) => {
    expect(() => core.newEngine({ features: features() })).toThrow(expect.objectContaining(unimplemented));
  });
});

describe('the levels of the architecture', () => {
  test('are the sixteen from v8.0 to v9.5, v9.0 after v8.9', () => {
    const levels = core.levels();
    expect([levels.length, levels[0], levels[9], levels[10], levels.at(-1)]).toEqual([16, 'v8.0', 'v8.9', 'v9.0', 'v9.5']);
  });

  test('v8.0 is the base set, and lacks nothing', () => {
    expect(core.level('v8.0')).toEqual({ features: core.baseFeatures, missing: [] });
  });

  test('v8.3 lacks pointer authentication', () => {
    expect(core.level('v8.3').missing).toEqual(['FEAT_PAuth']);
  });

  test('the set of v8.4 holds the set of v8.3 and more', () => {
    const v83 = core.level('v8.3').features, v84 = core.level('v8.4').features;
    expect([v83 & ~v84, v84 > v83]).toEqual([0n, true]);
  });

  test('an engine takes the set of a level', () => {
    const { features } = core.level('v8.4'), engine = core.newEngine({ features });
    try {
      expect(engine.features).toBe(features);
    } finally {
      engine.free();
    }
  });

  test.each(['v8', 'V8.0', 'v9.6', '', 'v8.0\0x'])('the name %j is a RangeError', (name) => {
    expect(() => core.level(name)).toThrow(RangeError);
  });
});
