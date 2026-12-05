// The memory report and the record of first touches after a snapshot and a restore: a session that was restored reports what the one that was snapshotted did.
import fs from 'node:fs';
import { describe, expect, test } from 'vitest';
import { drive, restore, start, type Session } from '@armuser/linux';
import { moduleFingerprint as fingerprint } from '@armuser/linux/fingerprint';
import { HOST_KINDS, hostFactory } from '../../../tests/support/hosts.ts';
import { built } from '../../../tests/support/built.ts';
import { shippedModule } from './module.ts';

describe.each(HOST_KINDS)('on the %s host', (kind) => {
  test('the report and the record of a session that exited are the same after a snapshot and a restore', async () => {
    const touch = fs.readFileSync(built('touch'));
    const host = () => hostFactory(kind)({ stdin: Buffer.from('hello'), stdout: () => {}, stderr: () => {} });
    const module = await shippedModule();
    const sessions: Session[] = [];
    try {
      const session = await start({ module, fingerprint, elf: touch, argv: ['touch'], host: host(), firstTouchFrames: 16 });
      sessions.push(session);
      expect((await drive(session)).kind).toBe('exit');
      const [report, touched] = [session.memoryReport(), session.firstTouch()];
      const snapshot = session.snapshot();
      const back = await restore({ module, fingerprint, host: host(), snapshot });
      sessions.push(back);
      expect(back.memoryReport().processes).toEqual(report.processes);
      expect(back.firstTouch()).toEqual(touched);
    } finally {
      for (const session of sessions) session.free();
    }
  });
});
