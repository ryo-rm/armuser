// cmake/fetch.cmake, tools/drop_builtin_mem.sh and tests/difftest/report.ts: the failures a user meets without a network, with a changed file, with a wrong path or with a baseline the gate cannot read.
// The CTest entry `scripts` runs it with the other tests that read text only.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { pathToFileURL } from 'node:url';

const repo = path.resolve(import.meta.dirname, '../..');
let dir, url, sha, out;
const size = 8 * 1024 * 1024;
before(() => {
  dir = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-scripts-'));
  const data = Buffer.alloc(size, 7);
  fs.writeFileSync(path.join(dir, 'data'), data);
  url = pathToFileURL(path.join(dir, 'data')).href;
  sha = createHash('sha256').update(data).digest('hex');
  out = path.join(dir, 'out');
});
after(() => fs.rmSync(dir, { recursive: true, force: true }));

test('the kernel recorder rejects duplicate program names before building', () => {
  const work = path.join(dir, 'recording');
  const r = spawnSync(process.execPath, [path.join(import.meta.dirname, 'linux/oracle.mjs'), 'record', work, 'auxv', 'auxv'], {
    encoding: 'utf8', env: { ...process.env, ARMUSER_LLVM_BIN: path.join(dir, 'no-llvm') },
  });
  assert.equal(r.status, 1, r.stdout + r.stderr);
  assert.match(r.stderr, /duplicate program/);
  assert.ok(!fs.existsSync(work));
});

const fetchArgs = (file, from, hash) => [`-DFILE=${file}`, `-DURL=${from}`, `-DSHA256=${hash}`, '-P', path.join(repo, 'cmake', 'fetch.cmake')];
const fetchSync = (file, from, hash) => spawnSync('cmake', fetchArgs(file, from, hash), { encoding: 'utf8' });
// What the directory holds besides the lock files that serialize the runs.
const files = () => fs.readdirSync(out).filter((f) => !f.endsWith('.lock')).sort();

// Several fixtures of a cold cache (ctest -j) fetch the same file at once: every run must verify, and none may see another's partial file.
test('the fetch script runs concurrently on one empty directory and every run verifies', async () => {
  fs.rmSync(out, { recursive: true, force: true });
  fs.mkdirSync(out);
  const runs = Array.from({ length: 8 }, () => new Promise((resolve) => {
    const p = spawn('cmake', fetchArgs(path.join(out, 'one'), url, sha), { stdio: ['ignore', 'pipe', 'pipe'] });
    let log = '';
    p.stdout.on('data', (d) => { log += d; });
    p.stderr.on('data', (d) => { log += d; });
    p.on('close', (status) => resolve({ status, log }));
  }));
  for (const r of await Promise.all(runs)) assert.equal(r.status, 0, r.log);
  assert.deepEqual(files(), ['one'], 'no partial file is left');
  assert.equal(createHash('sha256').update(fs.readFileSync(path.join(out, 'one'))).digest('hex'), sha);
});

test('a file whose hash differs fails, names both hashes and leaves nothing', () => {
  fs.rmSync(out, { recursive: true, force: true });
  fs.mkdirSync(out);
  const other = sha.replace(/^./, (c) => (c === '0' ? '1' : '0'));
  const r = fetchSync(path.join(out, 'one'), url, other);
  assert.notEqual(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stderr, new RegExp(`${sha}[\\s\\S]*${other}`));
  assert.deepEqual(files(), []);
});

test('a URL that cannot be read fails and leaves nothing', () => {
  fs.rmSync(out, { recursive: true, force: true });
  fs.mkdirSync(out);
  const r = fetchSync(path.join(out, 'one'), pathToFileURL(path.join(dir, 'missing')).href, sha);
  assert.notEqual(r.status, 0, r.stdout + r.stderr);
  assert.deepEqual(files(), []);
});

test('a cached file with another hash is fetched again', () => {
  fs.rmSync(out, { recursive: true, force: true });
  fs.mkdirSync(out);
  fs.writeFileSync(path.join(out, 'one'), 'stale');
  const r = fetchSync(path.join(out, 'one'), url, sha);
  assert.equal(r.status, 0, r.stdout + r.stderr);
  assert.equal(fs.statSync(path.join(out, 'one')).size, size);
});

test('drop_builtin_mem.sh with an llvm directory that has no llvm-nm fails, and leaves no member list', () => {
  const archive = path.join(dir, 'lib.a');
  fs.writeFileSync(archive, '!<arch>\n');
  const r = spawnSync('/bin/sh', [path.join(repo, 'tools', 'drop_builtin_mem.sh'), path.join(dir, 'nowhere'), archive], { encoding: 'utf8' });
  assert.notEqual(r.status, 0, r.stdout + r.stderr);
  assert.match(r.stderr, /llvm-nm/);
  assert.ok(!fs.existsSync(`${archive}.members`));
});

test('drop_builtin_mem.sh with no llvm directory given fails', () => {
  const r = spawnSync('/bin/sh', [path.join(repo, 'tools', 'drop_builtin_mem.sh'), '', path.join(dir, 'lib.a')], { encoding: 'utf8' });
  assert.notEqual(r.status, 0, r.stdout + r.stderr);
});

// A baseline the gate cannot read must not let it pass: one without the columns it compares by is as unreadable as a missing file.
test('report.ts with a baseline that lacks the status column fails the gate', () => {
  const results = path.join(dir, 'results.tsv'), base = path.join(dir, 'base.tsv');
  fs.writeFileSync(results, 'form\tkind\ttrials\tpass\tfail\treject\tcases\tskipped_native_fault\tfirst_fail_or_reject_reason\nADD x\tsingle\t60\t60\t0\t0\t60\t0\t\n');
  fs.writeFileSync(base, 'form\tkind\nADD x\tsingle\n');
  const r = spawnSync(process.execPath, [path.join(repo, 'tests', 'difftest', 'report.ts'), results, path.join(dir, 'gate'), base], { encoding: 'utf8' });
  assert.equal(r.status, 1, r.stdout + r.stderr);
  assert.match(r.stdout, /lacks the column status/);
  assert.doesNotMatch(r.stdout, /GATE GREEN/);
});
