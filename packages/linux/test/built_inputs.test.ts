// A file that the wasm32 build did not write is named with the target that builds it (tests/support/built.ts).
import { expect, test } from 'vitest';
import { built } from '../../../tests/support/built.ts';

test('a file that was not built is named with the target that builds it', () => {
  expect(() => built('no-such-guest')).toThrow(/armuser_guests/);
});
