// The declarations of each entry declare the names its module exports, no more and no fewer.
import { expectTypeOf, test } from 'vitest';
import type { ENTRY_NAMES } from './entry_names.ts';

type Names<K extends keyof typeof ENTRY_NAMES> = (typeof ENTRY_NAMES)[K][number];

test('each entry declares the values its module exports', () => {
  expectTypeOf<keyof typeof import('@armuser/linux')>().toEqualTypeOf<Names<'@armuser/linux'>>();
  expectTypeOf<keyof typeof import('@armuser/linux/snapshot')>().toEqualTypeOf<Names<'@armuser/linux/snapshot'>>();
  expectTypeOf<keyof typeof import('@armuser/linux/diagnostics')>().toEqualTypeOf<Names<'@armuser/linux/diagnostics'>>();
  expectTypeOf<keyof typeof import('@armuser/linux/host-node')>().toEqualTypeOf<Names<'@armuser/linux/host-node'>>();
  expectTypeOf<keyof typeof import('@armuser/linux/host-memory')>().toEqualTypeOf<Names<'@armuser/linux/host-memory'>>();
  expectTypeOf<keyof typeof import('@armuser/linux/devices')>().toEqualTypeOf<Names<'@armuser/linux/devices'>>();
  expectTypeOf<keyof typeof import('@armuser/linux/assets')>().toEqualTypeOf<Names<'@armuser/linux/assets'>>();
  expectTypeOf<keyof typeof import('@armuser/linux/worker')>().toEqualTypeOf<Names<'@armuser/linux/worker'>>();
  expectTypeOf<keyof typeof import('@armuser/linux/ffi')>().toEqualTypeOf<Names<'@armuser/linux/ffi'>>();
  expectTypeOf<keyof typeof import('@armuser/linux/fingerprint')>().toEqualTypeOf<Names<'@armuser/linux/fingerprint'>>();
});
