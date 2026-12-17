// dispose of the Node host: what a run leaves open is closed, and the streams given as standard streams are the embedder's again.
import fs from 'node:fs';
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { nodeHost } from '@armuser/linux/host-node';

const EBADF = 9;
// The descriptors of this process, where the system lists them.
const descriptors = () => fs.readdirSync('/dev/fd').length;
const listed = fs.existsSync('/dev/fd');

describe('dispose of the Node host', () => {
  const test = base.extend('opened', ({ hostRoot, resources }) => {
    const stdin = new ReadableStream();
    const stdout = new WritableStream();
    const before = listed ? descriptors() : undefined;
    const h = resources.use(nodeHost({ root: hostRoot, stdin, stdout, udp: [{ address: '127.0.0.1' }] }));
    const file = h.open(Buffer.from('/f'), 1 | 0o100, 0o644);
    const dir = h.open(Buffer.from('/'), 0o40000, 0);
    const datagram = h.openDatagram!(1), name = new Uint8Array(18);
    name.set([0xff, 0xff, 127, 0, 0, 1, 0, 9], 10);
    expect([file, dir, datagram].every((fd) => fd >= 3)).toBe(true);
    expect(h.sendto!(datagram, name, Buffer.from('x'))).toBe(1);
    return { stdin, stdout, before, h, file };
  });

  test('the host holds a lock on each stream until then', ({ opened: { stdin, stdout } }) => { expect([stdin.locked, stdout.locked]).toEqual([true, true]); });
  test('it releases the locks', ({ opened: { stdin, stdout, h } }) => {
    h.dispose();
    expect([stdin.locked, stdout.locked]).toEqual([false, false]);
  });
  test('it closes the descriptors of this process that the run opened', ({ opened: { before, h }, skip }) => {
    skip(before === undefined, 'the system lists no descriptors');
    expect(descriptors()).toBeGreaterThan(before!);
    h.dispose();
    expect(descriptors()).toBe(before);
  });
  test('the host fds are gone', ({ opened: { file, h } }) => {
    h.dispose();
    expect(h.write(file, Buffer.from('x'))).toBe(-EBADF);
  });
  test('a second call has nothing left to close', ({ opened: { h } }) => {
    h.dispose();
    expect(() => h.dispose()).not.toThrow();
  });
});

base('using releases the Node host stream locks at scope exit', () => {
  const stdout = new WritableStream();
  const open = () => {
    using host = nodeHost({ stdout });
    expect(stdout.locked).toBe(true);
    return host;
  };
  const host = open();
  expect(stdout.locked).toBe(false);
  host[Symbol.dispose]();
  host.dispose();
});
