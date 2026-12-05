// The error classes of the package. No module is needed.
import { expect, test } from 'vitest';
import { ArmuserError, HostError } from '@armuser/linux';

test('a HostError is an ArmuserError with the code ERR_ARMUSER_HOST and the message it was given', () => {
  const e = new HostError('no errno');
  expect(e).toBeInstanceOf(ArmuserError);
  expect({ code: e.code, message: e.message }).toEqual({ code: 'ERR_ARMUSER_HOST', message: 'no errno' });
});
