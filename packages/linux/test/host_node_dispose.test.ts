// dispose of the Node host: what a run leaves open is closed, and the streams given as standard streams are the embedder's again.
import fs from 'node:fs';
import { beforeEach, describe, expect, test } from 'vitest';
import { nodeHost, type NodeHost } from '@armuser/linux/host-node';
import { useScratch } from './scratch.ts';

const EBADF = 9;
// The descriptors of this process, where the system lists them.
const descriptors = () => fs.readdirSync('/dev/fd').length;
const listed = fs.existsSync('/dev/fd');

describe('dispose of the Node host', () => {
  const scratch = useScratch();
  let stdin: ReadableStream, stdout: WritableStream, h: NodeHost, file: number, before: number | undefined;
  beforeEach(() => {
    stdin = new ReadableStream();
    stdout = new WritableStream();
    before = listed ? descriptors() : undefined;
    h = nodeHost({ root: scratch.dir, stdin, stdout, udp: [{ address: '127.0.0.1' }] });
    file = h.open(Buffer.from('/f'), 1 | 0o100, 0o644);
    const dir = h.open(Buffer.from('/'), 0o40000, 0);
    const datagram = h.openDatagram!(1), name = new Uint8Array(18);
    name.set([0xff, 0xff, 127, 0, 0, 1, 0, 9], 10);
    expect([file, dir, datagram].every((fd) => fd >= 3)).toBe(true);
    expect(h.sendto!(datagram, name, Buffer.from('x'))).toBe(1);
  });

  test('the host holds a lock on each stream until then', () => { expect([stdin.locked, stdout.locked]).toEqual([true, true]); });
  test('it releases the locks', () => {
    h.dispose();
    expect([stdin.locked, stdout.locked]).toEqual([false, false]);
  });
  test('it closes the descriptors of this process that the run opened', (ctx) => {
    if (before === undefined) ctx.skip('the system lists no descriptors');
    expect(descriptors()).toBeGreaterThan(before!);
    h.dispose();
    expect(descriptors()).toBe(before);
  });
  test('the host fds are gone', () => {
    h.dispose();
    expect(h.write(file, Buffer.from('x'))).toBe(-EBADF);
  });
  test('a second call has nothing left to close', () => {
    h.dispose();
    expect(() => h.dispose()).not.toThrow();
  });
});
