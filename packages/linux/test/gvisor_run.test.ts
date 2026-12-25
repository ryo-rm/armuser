import { expect, test } from 'vitest';
import { judge } from './gvisor_run.ts';

const ran = (name: string): string => `[ RUN      ] ${name}\n`;
const ok = (name: string): string => `${ran(name)}[       OK ] ${name} (0 ms)\n`;
const failed = (name: string): string => `${ran(name)}x.cc:1: Failure\n[  FAILED  ] ${name} (0 ms)\n`;

test.for([1, 139, null])('a process that ends with %s after every case passed is refused', (status) => {
  expect(() => judge('a_test', ['S.A'], status, ok('S.A'))).toThrow(`a_test ended with ${status} after its last case`);
});

test('a process that passed no case may end with 1', () => {
  const out = `${ran('S.A')}[  SKIPPED ] S.A (0 ms)\n`;
  expect(judge('a_test', ['S.A'], 1, out)).toEqual({ begun: ['S.A'], passed: [] });
});

test('a process that fails a case may end with 1', () => {
  expect(judge('a_test', ['S.A', 'S.B'], 1, ok('S.A') + failed('S.B'))).toEqual({ begun: ['S.A', 'S.B'], passed: ['S.A'] });
});

test('a process that ends with cases left to begin keeps the verdicts it gave', () => {
  expect(judge('a_test', ['S.A', 'S.B'], 139, ok('S.A'))).toEqual({ begun: ['S.A'], passed: ['S.A'] });
});

test('a case that ends its own process with 0 passes', () => {
  expect(judge('fault_test', ['FaultTest.InRange'], 0, ran('FaultTest.InRange')).passed).toEqual(['FaultTest.InRange']);
});

test('a case that ends its own process after a failed assertion does not pass', () => {
  expect(judge('fault_test', ['FaultTest.InRange'], 0, `${ran('FaultTest.InRange')}fault.cc:64: Failure\n`).passed).toEqual([]);
});

test('any other case without a verdict does not pass', () => {
  expect(judge('a_test', ['S.A'], 0, ran('S.A')).passed).toEqual([]);
});
