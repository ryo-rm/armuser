// A run that records the first touch of every page (include/armuser/linux.h, "First touch") runs a real program whole: the static busybox 1.37.0 of the pinned
// Alpine package, whose shell forks a subshell, prints and exits as it does without the record.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { run, type FirstTouch, type Outcome } from '@armuser/linux';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
import { BUSYBOX_STATIC, pinned } from '../../../tests/support/pinned.ts';

describe('busybox with the record of first touches', () => {
  let work: string, outcome: Outcome, stdout: string, touched: FirstTouch | null = null;

  beforeAll(async () => {
    work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-first-touch-'));
    execFileSync('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', work, 'bin/busybox.static'], { stdio: 'ignore' });
    const out: Buffer[] = [];
    const host = nodeHost({ stdin: new Uint8Array(0), stdout: (chunk) => { out.push(Buffer.from(chunk)); }, stderr: () => {} });
    outcome = await run({ ...moduleOptions(), elf: fs.readFileSync(path.join(work, 'bin', 'busybox.static')), host, firstTouchFrames: 8,
      argv: ['busybox', 'sh', '-c', 'echo hello; (echo sub); echo $((6 * 7))'], ended: (session) => { touched = session.firstTouch(); } });
    stdout = Buffer.concat(out).toString();
  }, 120000);
  afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

  test('prints and exits as it does without the record, across a fork', () => {
    expect(outcome).toMatchObject({ kind: 'exit', code: 0 });
    expect(stdout).toBe('hello\nsub\n42\n');
  });

  test('records the pages a shell touches and drops no event', () => {
    expect(touched!.pages).toBeGreaterThan(30);
    expect(touched!.droppedEvents).toBe(0);
  });
});
