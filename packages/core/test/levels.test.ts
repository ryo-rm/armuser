// The levels of the architecture (armu_level_features, armu_level_missing) against Arm's feature description, the pinned Features.json: the feature table
// of the core holds the level that allows and the level that mandates each feature, and the core names the EL0-visible mandatory features it lacks.
// mandatory.ts reads the rule from the file.
import fs from 'node:fs';
import { beforeAll, describe, expect, test } from 'vitest';
import { loadCore, type Core, type Feature } from '@armuser/core';
import { implications } from '../../../tools/features_ast.ts';
import { FEATURES_JSON, pinned } from '../../../tests/support/pinned.ts';
import { BASE, mandatory, type Mandatory } from './mandatory.ts';
import { moduleBytes } from './module.ts';

// The features that EL0 can see and that the core does not implement (a list kept by hand: the file does not say who sees a feature). Its levels come from the file.
const ABSENT = ['FEAT_PAuth', 'FEAT_LSE2', 'FEAT_BTI', 'FEAT_SPECRES', 'FEAT_PAuth2', 'FEAT_ECV', 'FEAT_AFP', 'FEAT_HBC',
  'FEAT_MOPS', 'FEAT_CSSC', 'FEAT_SPECRES2', 'FEAT_CPA', 'FEAT_LUT', 'FEAT_FAMINMAX'];
// The levels as core.levels() names them: the test of features.test.ts holds the list to its ends, and the first test here to this one.
const LEVELS = ['v8.0', 'v8.1', 'v8.2', 'v8.3', 'v8.4', 'v8.5', 'v8.6', 'v8.7', 'v8.8', 'v8.9', 'v9.0', 'v9.1', 'v9.2', 'v9.3', 'v9.4', 'v9.5'];

let core: Core, table: Feature[], rules: Mandatory;
beforeAll(async () => {
  core = await loadCore({ module: moduleBytes() });
  table = core.features();
  rules = mandatory(implications(JSON.parse(fs.readFileSync(pinned(FEATURES_JSON), 'utf8')).parameters));
});

const has = (f: Feature) => (core.defaultFeatures & f.mask) !== 0n;
const names = (set: bigint) => table.filter((f) => set & f.mask).map((f) => f.name);

test('the levels of the core are the sixteen of the architecture', () => {
  expect(core.levels()).toEqual(LEVELS);
});

describe.each(LEVELS)('%s', (level) => {
  test('its set is the base and the features of the core that the file makes mandatory there', () => {
    expect(names(core.level(level).features)).toEqual(table.filter((f) => BASE.includes(f.name) || (rules.at(f.name, level) && has(f))).map((f) => f.name));
  });

  test('it names the mandatory features that the core lacks', () => {
    const lacking = [...table.filter((f) => rules.at(f.name, level) && !has(f)).map((f) => f.name), ...ABSENT.filter((f) => rules.at(f, level))];
    expect([...core.level(level).missing].sort()).toEqual(lacking.sort());
  });
});

describe('the features', () => {
  // Every feature of the hand-kept list is visible somewhere: its mandatory level exists in the file.
  test.each(ABSENT)('%s, which the core lacks, is mandatory at some level of the file', (feature) => {
    expect(rules.ever(feature)).toBe(true);
  });

  test('v9.5 holds exactly the features of the core that the file ever makes mandatory, and the base', () => {
    expect(names(core.level('v9.5').features)).toEqual(table.filter((f) => BASE.includes(f.name) || (rules.ever(f.name) && has(f))).map((f) => f.name));
  });
});
