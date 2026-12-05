// errnoOf of the Node host: how a Node file error becomes an errno or a named stop.
import { describe, expect, test } from 'vitest';
import { HostError, errnoOf } from '@armuser/linux/host-node';

const failing = (code: string, syscall?: string) => () => { throw Object.assign(new Error(code), { code, syscall }); };

describe('errnoOf', () => {
  test.each([['ENOENT', -2], ['EXDEV', -18], ['EBUSY', -16], ['EMLINK', -31], ['ENOTSUP', -95], ['EOPNOTSUPP', -95]])('a Node file error %s becomes the negated Linux errno %d', (code, errno) => {
    expect(errnoOf(failing(code!))).toBe(errno);
  });
  test('a Node error code with no Linux errno ends the run by name', () => {
    const call = () => errnoOf(failing('EWHATEVER', 'open'));
    expect(call).toThrow(HostError);
    expect(call).toThrow('the host has no errno for the file error EWHATEVER (open)');
  });
  test('an error that is not a file error is a bug and propagates unchanged', () => {
    expect(() => errnoOf(() => { throw new TypeError('bug'); })).toThrow(TypeError);
  });
  test('a result passes through', () => { expect(errnoOf(() => 5)).toBe(5); });
});
