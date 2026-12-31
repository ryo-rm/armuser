import fs from 'node:fs';
import { expect } from 'vitest';
import { spawn } from '@armuser/linux/host-memory';
import { built } from '../../../tests/support/pinned.ts';
import { linuxTest } from './fixtures.ts';
import { collect, rootWith, text } from './spawn_guests.ts';

const range = Uint8Array.from({ length: 131074 }, (_, i) => i % 251);
const test = linuxTest.extend('command', ({ module }) => (mode: string, ...args: string[]) => {
  const fsRoot = rootWith(fs.readFileSync(built('streams')));
  fsRoot.add('/data', 'file', { bytes: mode === 'range' ? range : new TextEncoder().encode('end') });
  return spawn({ module, fs: fsRoot, stderr: 'pipe', argv: ['/bin/prog', mode, ...args] });
});
const exit = { kind: 'exit', code: 0 };

test.for(['poll', 'sleep', 'thread'])('%s completes while stdout stays full', async (mode, { command }) => {
  await using child = command(mode);
  expect(await child.outcome).toEqual(exit);
  expect((await collect(child.stdout)).length).toBe(65536);
});

test('poll, epoll and select see the closed reader', async ({ command }) => {
  await using child = command('poll', 'closed');
  await child.stdout.cancel();
  expect(await child.outcome).toEqual(exit);
});

test('poll wakes for room without a preceding failed write', async ({ command }) => {
  await using child = command('drain');
  expect((await collect(child.stdout)).length).toBe(65536);
  expect(await child.outcome).toEqual(exit);
});

test('copy_file_range resumes after each full pipe and advances only the explicit offset', async ({ command }) => {
  await using child = command('range');
  expect(Buffer.from(await collect(child.stdout)).equals(range.subarray(1))).toBe(true);
  expect(await child.outcome).toEqual(exit);
});

test('writev counts the prefix of the second element that filled the pipe', async ({ command }) => {
  await using child = command('writev');
  const count = Buffer.from(await collect(child.stderr)).readBigInt64LE();
  expect((await collect(child.stdout)).length).toBe(Number(count));
  expect(await child.outcome).toEqual(exit);
});

for (const mode of ['sendfile', 'copy_file_range', 'splice']) {
  test(`${mode} waits for room and copies the original bytes`, async ({ command }) => {
    await using child = command(mode);
    const bytes = await collect(child.stdout);
    expect(await child.outcome).toEqual(exit);
    expect(text(bytes.subarray(65536))).toBe('end');
  });
  test.for(['default', 'block', 'ignore'])(`${mode} to a closed pipe with SIGPIPE disposition %s`, async (action, { command }) => {
    await using child = command(mode, action);
    await child.stdout.cancel();
    expect(await child.outcome).toMatchObject(action === 'default' ? { kind: 'signal', signal: 'SIGPIPE' } : exit);
  });
}
