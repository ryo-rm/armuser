// The declarations of each entry declare the names its module exports, no more and no fewer.
import { expectTypeOf, test } from 'vitest';
import type { ENTRY_NAMES } from './entry_names.ts';

type Names<K extends keyof typeof ENTRY_NAMES> = (typeof ENTRY_NAMES)[K][number];

test('each entry declares the values its module exports', () => {
  expectTypeOf<keyof typeof import('@armuser/core')>().toEqualTypeOf<Names<'@armuser/core'>>();
  expectTypeOf<keyof typeof import('@armuser/core/cpu_state')>().toEqualTypeOf<Names<'@armuser/core/cpu_state'>>();
  expectTypeOf<keyof typeof import('@armuser/core/module_version')>().toEqualTypeOf<Names<'@armuser/core/module_version'>>();
});
