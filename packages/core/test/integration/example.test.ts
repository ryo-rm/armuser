import { readFileSync } from 'node:fs';
import { expect } from 'vitest';
import { test } from '../../../../tests/support/fixtures.ts';

test('the example exits successfully and prints its complete expected output', async ({ runChild }) => {
  const [program, ...args] = process.env.ARMUSER_EXAMPLE!.split('\n');
  const { stdout } = await runChild(program, args, { encoding: 'buffer' });
  expect(stdout).toEqual(readFileSync(process.env.ARMUSER_EXPECTED!));
});
