// A run that records the first touch of every page (include/armuser/linux.h, "First touch") runs a real program whole: the static busybox 1.37.0 of the pinned
// Alpine package, whose shell forks a subshell, prints and exits as it does without the record.
import { describe, expect } from 'vitest';
import { programTest as test } from './fixtures.ts';

describe('busybox with the record of first touches', { timeout: 120000 }, () => {
  test('prints and exits as it does without the record, across a fork', ({ firstTouch: { outcome, stdout } }) => {
    expect(outcome).toMatchObject({ kind: 'exit', code: 0 });
    expect(stdout).toBe('hello\nsub\n42\n');
  });

  test('records the pages a shell touches and drops no event', ({ firstTouch: { touched } }) => {
    expect(touched!.pages).toBeGreaterThan(30);
    expect(touched!.droppedEvents).toBe(0);
  });
});
