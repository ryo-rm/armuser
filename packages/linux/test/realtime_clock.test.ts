// The realtime clock of the memory host: a fixed start that time passes from by the guest's own readings and sleeps, or the clock of the runtime, read each time.
import { describe, expect, test } from 'vitest';
import { memoryHost } from '@armuser/linux/host-memory';

const SECOND = 1000000000n;

describe('MemoryHostOptions.realtimeNs', () => {
  test('a number of nanoseconds is the start: the clock stands there but for the readings and the sleeps of the guest', () => {
    const host = memoryHost({ realtimeNs: 100n * SECOND });
    const first = host.clock(0);
    expect(first).toBeGreaterThanOrEqual(100n * SECOND);
    expect(host.clock(0) - first).toBeLessThan(1000000n);
  });

  test('a function is called at each reading, and the time it gives is what the guest reads', () => {
    let now = 100n * SECOND;
    const host = memoryHost({ realtimeNs: () => now });
    const first = host.clock(0);
    now += 5n * SECOND;
    const second = host.clock(0);
    expect(second - first).toBeGreaterThanOrEqual(5n * SECOND);
    expect(second - first).toBeLessThan(5n * SECOND + 1000000n);
  });

  test('a function leaves the monotonic clock virtual: it moves by the readings of the guest, not by the function', () => {
    let now = 100n * SECOND;
    const host = memoryHost({ realtimeNs: () => now });
    const first = host.clock(1);
    now += 5n * SECOND;
    expect(host.clock(1) - first).toBeLessThan(1000000n);
  });

  test('a sleep of the guest adds to what the function says', () => {
    let now = 100n * SECOND;
    const host = memoryHost({ realtimeNs: () => now });
    const first = host.clock(0);
    host.sleep!(2n * SECOND);
    expect(host.clock(0) - first).toBeGreaterThanOrEqual(2n * SECOND);
  });
});
