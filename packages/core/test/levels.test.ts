// The levels of the architecture (armu_level_features, armu_level_missing) against Arm's feature description, the pinned Features.json: the feature table
// of the core holds the level that allows and the level that mandates each feature, and the core names the EL0-visible mandatory features it lacks.
// mandatory.ts reads the rule from the file.
import { describe, expect } from 'vitest';
import type { Feature } from '@armuser/core';
import { coreTest as test } from './fixtures.ts';
import { BASE } from './mandatory.ts';

// The features that EL0 can see and that the core does not implement (a list kept by hand: the file does not say who sees a feature). Its levels come from the file.
const ABSENT = ['FEAT_PAuth', 'FEAT_LSE2', 'FEAT_BTI', 'FEAT_SPECRES', 'FEAT_PAuth2', 'FEAT_ECV', 'FEAT_AFP', 'FEAT_HBC',
  'FEAT_MOPS', 'FEAT_CSSC', 'FEAT_SPECRES2', 'FEAT_CPA', 'FEAT_LUT', 'FEAT_FAMINMAX'];
// The levels as core.levels() names them: the test of features.test.ts holds the list to its ends, and the first test here to this one.
const LEVELS = ['v8.0', 'v8.1', 'v8.2', 'v8.3', 'v8.4', 'v8.5', 'v8.6', 'v8.7', 'v8.8', 'v8.9', 'v9.0', 'v9.1', 'v9.2', 'v9.3', 'v9.4', 'v9.5'];

const names = (table: Feature[], set: bigint) => table.filter((f) => set & f.mask).map((f) => f.name);

test('the levels of the core are the sixteen of the architecture', ({ core }) => {
  expect(core.levels()).toEqual(LEVELS);
});

describe.each(LEVELS)('%s', (level) => {
  test('its set is the base and the features of the core that the file makes mandatory there', ({ core, featureTable: table, mandatoryRules: rules }) => {
    expect(names(table, core.level(level).features)).toEqual(table.filter((f) => BASE.includes(f.name) || (rules.at(f.name, level) && (core.defaultFeatures & f.mask) !== 0n)).map((f) => f.name));
  });

  test('it names the mandatory features that the core lacks', ({ core, featureTable: table, mandatoryRules: rules }) => {
    const lacking = [...table.filter((f) => rules.at(f.name, level) && (core.defaultFeatures & f.mask) === 0n).map((f) => f.name), ...ABSENT.filter((f) => rules.at(f, level))];
    expect([...core.level(level).missing].sort()).toEqual(lacking.sort());
  });
});

describe('the features', () => {
  // Every feature of the hand-kept list is visible somewhere: its mandatory level exists in the file.
  test.for(ABSENT)('%s, which the core lacks, is mandatory at some level of the file', (feature, { mandatoryRules: rules }) => {
    expect(rules.ever(feature)).toBe(true);
  });

  test('v9.5 holds exactly the features of the core that the file ever makes mandatory, and the base', ({ core, featureTable: table, mandatoryRules: rules }) => {
    expect(names(table, core.level('v9.5').features)).toEqual(table.filter((f) => BASE.includes(f.name) || (rules.ever(f.name) && (core.defaultFeatures & f.mask) !== 0n)).map((f) => f.name));
  });
});
