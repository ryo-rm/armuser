import fs from 'node:fs';
import path from 'node:path';
import { expect, test } from 'vitest';
import { directory, expectedCases, listed, passingCases, shard } from '../gvisor_run.ts';

const cases = Map.groupBy(fs.readFileSync(path.join(directory(), 'cases.txt'), 'utf8').trim().split('\n'), (line) => line.split(' ')[0]);
// Largest programs first, so that the shards take about equal time.
const units = [...cases.keys()].sort((a, b) => cases.get(b).length - cases.get(a).length || a.localeCompare(b)).flatMap((program) => {
  const lines = cases.get(program);
  return Array.from({ length: Math.ceil(lines.length / 100) }, (_, i) => ({ program, part: i + 1, lines: lines.slice(i * 100, i * 100 + 100) }));
});
const [index, count] = shard();
const mine = units.filter((_, i) => i % count === index - 1);
const unstable = new Set(listed('unstable'));
const expected = new Set(expectedCases());
fs.mkdirSync(path.join(directory(), 'passed'), { recursive: true });

test.for(mine)('$program $part', { timeout: 14_400_000 }, async ({ program, part, lines }) => {
  const passed = new Set((await passingCases(program, lines.map((line) => line.split(' ')[1]))).map((name) => `${program} ${name}`));
  fs.writeFileSync(path.join(directory(), 'passed', `${program}.${part}.txt`), [...passed].map((line) => `${line}\n`).join(''));
  expect({
    listedButNotPassing: lines.filter((line) => expected.has(line) && !passed.has(line)),
    passingButNotListed: [...passed].filter((line) => !expected.has(line) && !unstable.has(line)),
  }).toEqual({ listedButNotPassing: [], passingButNotListed: [] });
});
