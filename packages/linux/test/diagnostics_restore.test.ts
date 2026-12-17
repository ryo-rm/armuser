// The memory report and the record of first touches after a snapshot and a restore: a session that was restored reports what the one that was snapshotted did.
import { describe, expect } from 'vitest';
import { linuxTest as test } from './fixtures.ts';
import { drive, restore, start } from '@armuser/linux';
import { moduleFingerprint as fingerprint } from '@armuser/linux/fingerprint';
import { HOST_KINDS } from '../../../tests/support/hosts.ts';

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  test('the report and the record of a session that exited are the same after a snapshot and a restore', async ({ module, touch, hostsFor }) => {
    const host = () => hostsFor(kind)({ stdin: Buffer.from('hello'), stdout: () => {}, stderr: () => {} });
    using session = await start({ module, fingerprint, elf: touch, argv: ['touch'], host: host(), firstTouchFrames: 16 });
    expect((await drive(session)).kind).toBe('exit');
    const [report, touched] = [session.memoryReport(), session.firstTouch()];
    const snapshot = session.snapshot();
    using back = await restore({ module, fingerprint, host: host(), snapshot });
    expect(back.memoryReport().processes).toEqual(report.processes);
    expect(back.firstTouch()).toEqual(touched);
  });
});
