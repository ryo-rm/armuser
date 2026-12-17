import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL } from 'node:url';
import { expect } from 'vitest';
import { coreTest as test } from './fixtures.ts';

test('the fetch script runs concurrently on one empty directory and every run verifies', { timeout: 30_000 }, async ({ tempDir, runChild }) => {
  const source = path.join(tempDir, 'data'), out = path.join(tempDir, 'out');
  const data = Buffer.alloc(8 * 1024 * 1024, 7);
  fs.writeFileSync(source, data);
  const sha = createHash('sha256').update(data).digest('hex');
  fs.mkdirSync(out);
  const file = path.join(out, 'one');
  const args = [`-DFILE=${file}`, `-DURL=${pathToFileURL(source).href}`, `-DSHA256=${sha}`, '-P', path.resolve(import.meta.dirname, '../../../cmake/fetch.cmake')];
  const runs = await Promise.all(Array.from({ length: 8 }, () => runChild('cmake', args)));
  for (const run of runs) expect(run.status, run.stderr).toBe(0);
  expect(fs.readdirSync(out).filter((f) => !f.endsWith('.lock'))).toEqual(['one']);
  expect(createHash('sha256').update(fs.readFileSync(file)).digest('hex')).toBe(sha);
});
