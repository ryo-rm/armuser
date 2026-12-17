// The package inside workerd, as a worker uses it for a small memory: a busybox `nc` server is started, a compact snapshot of it is stored in parts (the
// parts a request touched first, first), and a guest restored from those parts, with its pages fetched when it touches them, serves requests in turn.
import { describe, expect } from 'vitest';
import { serverTest as test } from './fixtures';

const BOUND = { peakAtStart: 4 << 20, wasmAtStart: 24 << 20, stored: 2 << 20, atRestore: 3 << 20, pagesTouched: 100, wasmAtEnd: 9 << 20 };

describe('a busybox server restored from the parts of its snapshot', () => {
  test('serves the requests in turn, and what it wrote stays for the next', ({ measurement: { first, second } }) => {
    expect([first, second]).toEqual(['HTTP/1.0 200 OK\r\n\r\ncount 1\n', 'HTTP/1.0 200 OK\r\n\r\ncount 2\n']);
  });

  test('fetched some parts of the snapshot, not all of them', ({ measurement: { fetched, parts } }) => {
    expect(fetched).toBeGreaterThan(0);
    expect(fetched).toBeLessThan(parts);
  });

  test.for(Object.keys(BOUND) as (keyof typeof BOUND)[])('holds %s within its bound', (name, { measurement: { measured } }) => {
    expect(measured[name]).toBeLessThanOrEqual(BOUND[name]);
  });
});
