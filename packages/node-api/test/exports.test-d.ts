// The declarations of the entry declare the names its module exports, no more and no fewer.
import { expectTypeOf, test } from 'vitest';
import type { ENTRY_NAMES } from './entry_names.ts';

test('the entry declares the values its module exports', () => {
  expectTypeOf<keyof typeof import('@armuser/node-api')>().toEqualTypeOf<(typeof ENTRY_NAMES)['@armuser/node-api'][number]>();
});
