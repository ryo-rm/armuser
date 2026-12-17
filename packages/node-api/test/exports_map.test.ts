import type { RunChild } from '../../../tests/support/child.ts';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect } from 'vitest';
import { nodeTest as test } from './fixtures.ts';

const packageDir = fileURLToPath(new URL('..', import.meta.url));

const resolveIn = async (runChild: RunChild, ...flags: string[]) => (await runChild(process.execPath, [...flags, '--input-type=module', '-e', 'console.log(import.meta.resolve(\'@armuser/node-api\'))'], { cwd: packageDir })).stdout.trim();
const shipped = (url: string): string => path.relative(packageDir, fileURLToPath(url));

describe('Node', () => {
  test('takes the entry that reads the files from disk', async ({ runChild }) => {
    expect(shipped(await resolveIn(runChild))).toBe('dist/index.node.js');
  });

  test('takes the entry for workers when it is given the condition workerd, whether or not it also has node', async ({ runChild }) => {
    expect(shipped(await resolveIn(runChild, '--conditions=workerd'))).toBe('dist/index.js');
  });
});
