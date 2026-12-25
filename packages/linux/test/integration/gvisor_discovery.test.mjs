import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { beforeAll, expect, test } from 'vitest';
import { casesOf, directory, listed, programs } from '../gvisor_run.ts';

let cases;

beforeAll(async () => {
  cases = [];
  for (const program of programs()) cases.push(...(await casesOf(program)).map((name) => `${program} ${name}`));
  cases.sort();
  fs.writeFileSync(path.join(directory(), 'cases.txt'), `${cases.join('\n')}\n`);
}, 3_600_000);

test('the programs list the pinned cases', () => {
  expect(`${cases.length} ${createHash('sha256').update(cases.join('\n')).digest('hex')}`).toBe(process.env.ARMUSER_GVISOR_CASES);
});

test('every name of the lists is a case, once', () => {
  const names = ['passing', 'passing-darwin', 'passing-linux', 'unstable'].flatMap(listed);
  const known = new Set(cases);
  expect(names.filter((name) => !known.has(name))).toEqual([]);
  expect(names.filter((name, i) => names.indexOf(name) !== i)).toEqual([]);
});
