// The rule of mandatory.ts on a few constraints written out, so that the expectation of levels.test.ts is itself tested.
import { describe, expect, test } from 'vitest';
import type { Node } from '../../../tools/features_ast.ts';
import { mandatory } from './mandatory.ts';

const name = (value: string): Node => ({ _type: 'AST.Identifier', value });
const and = (...names: string[]): Node => names.map(name).reduce((left, right) => ({ _type: 'AST.BinaryOp', op: '&&', left, right }));
const implies = (left: Node, right: Node): Node => ({ _type: 'AST.BinaryOp', op: '==>', left, right });

const rules = mandatory([
  implies(name('v8Ap1'), name('FEAT_A')),
  implies(and('v8Ap2', 'FEAT_FP'), and('FEAT_B', 'FEAT_C')),
  implies(and('v8Ap2', 'FEAT_A'), name('FEAT_D')),
  implies(name('v8Ap2'), name('v8Ap1')),
  implies(name('v9Ap0'), and('v8Ap2', 'FEAT_E')),
]);

describe('mandatory', () => {
  test('a version alone on the left makes the feature mandatory at that level', () => {
    expect(rules.at('FEAT_A', 'v8.1')).toBe(true);
  });

  test('a feature is not mandatory at a level below its version', () => {
    expect(rules.at('FEAT_B', 'v8.1')).toBe(false);
  });

  test('a version with a base feature on the left makes each feature of a conjunction on the right mandatory', () => {
    expect([rules.at('FEAT_B', 'v8.2'), rules.at('FEAT_C', 'v8.2')]).toEqual([true, true]);
  });

  test('a version with another feature on the left makes nothing mandatory', () => {
    expect(rules.ever('FEAT_D')).toBe(false);
  });

  test('a level has the mandatory features of the versions its version implies', () => {
    expect(rules.at('FEAT_A', 'v8.2')).toBe(true);
  });

  test('the implied versions are followed through more than one constraint', () => {
    expect([rules.at('FEAT_A', 'v9.0'), rules.at('FEAT_E', 'v9.0')]).toEqual([true, true]);
  });

  test('a feature no constraint names is never mandatory', () => {
    expect(rules.ever('FEAT_Z')).toBe(false);
  });
});
