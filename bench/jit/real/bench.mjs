// node bench.mjs WORKLOAD CONFIG TAG -> one run of a real program under the Linux layer; prints a JSON line and appends it to $OUT/results.jsonl
// (OUT defaults to the current directory). CONFIG: stock (build/wasm32/armuser_linux.wasm), off (the JIT module without --jit), on (the JIT
// module with --jit $THRESHOLD or --jit default; also any name starting with "on"); MODULE overrides the JIT module's path. The counters of compiled code are
// the line --jit-stats prints last on stderr.
// The guest root ($ROOT) is the pinned Alpine aarch64 packages of tests/e2e/inputs.cmake (musl, lua5.4, python3, perl, sqlite, xz and the
// libraries they link), each unpacked with tar -xzf PKG -C $ROOT --exclude '.*', plus this directory's work/ copied to $ROOT/work with
// in.txt.xz decompressed (xz -dk).
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
const here = path.dirname(fileURLToPath(import.meta.url));
const S = process.env.OUT ?? process.cwd();
const W = path.resolve(here, '../../..');
const ROOT = process.env.ROOT;
if (!ROOT) throw new Error('set ROOT to the guest root');
const WL = {
  lua: ['64M', '/usr/bin/lua5.4', ['/work/loop.lua', process.env.N_LUA ?? '3000000']],
  python: ['256M', '/usr/bin/python3', ['/work/loop.py', process.env.N_PY ?? '1000000']],
  sqlite: ['64M', '/usr/bin/sqlite3', [':memory:', '.read /work/q.sql']],
  xz: ['256M', '/usr/bin/xz', ['-T1', '-6', '-c', '/work/in.txt']],
  perl: ['128M', '/usr/bin/perl', ['/work/loop.pl', process.env.N_PL ?? '1000000']],
};
const [name, cfg, tag = ''] = process.argv.slice(2);
const [mem, elf, args] = WL[name];
const mod = cfg === 'stock' ? `${W}/build/wasm32/armuser_linux.wasm` : (process.env.MODULE ?? `${W}/build/jit/armuser_linux_jit.wasm`);
const timesFile = `${S}/stats/${name}-${cfg}-${tag}.times.json`;
fs.mkdirSync(`${S}/stats`, { recursive: true });
fs.rmSync(timesFile, { force: true });
const { ARMUSER_MODULE: _c, ...base } = process.env;
const env = { ...base, ARMU_JIT_TIMES: timesFile };
const jit = cfg === 'stock' ? [] : [...(cfg.startsWith('on') ? ['--jit', process.env.THRESHOLD ?? 'default'] : []), '--jit-stats'];
const argv = [...(process.env.PROF ? ['--cpu-prof', '--cpu-prof-dir', process.env.PROF] : []), '--import', process.env.PRELOAD ?? `${here}/preload.mjs`, `${W}/packages/linux/dist/host-node/run.js`, '--root', ROOT, '--module', mod, ...jit, '--memory', mem,
  '--argv0', elf, '--env', 'PATH=/usr/bin:/bin', '--env', 'HOME=/root', ...(process.env.GUEST_ENV ? ['--env', process.env.GUEST_ENV] : []), `${ROOT}${elf}`, ...args];
const t0 = process.hrtime.bigint();
const r = spawnSync(process.execPath, argv, { env, maxBuffer: 1 << 30, timeout: 590000, killSignal: 'SIGKILL' });
const ms = Number(process.hrtime.bigint() - t0) / 1e6;
const read = (f) => fs.existsSync(f) ? fs.readFileSync(f, 'utf8').trim().split('\n').map((l) => JSON.parse(l)) : null;
const last = r.stderr.toString().trim().split('\n').at(-1) ?? '';
const out = { name, cfg, tag, ms: Math.round(ms), status: r.status, signal: r.signal, error: r.error?.message, outBytes: r.stdout.length,
  sha: createHash('sha256').update(r.stdout).digest('hex').slice(0, 16), stderr: r.stderr.toString().slice(0, 300), stats: jit.length !== 0 && last.startsWith('{') ? JSON.parse(last) : null, times: read(timesFile) };
if (name !== 'xz') out.stdout = r.stdout.toString().slice(0, 200);
fs.appendFileSync(`${S}/results.jsonl`, JSON.stringify(out) + '\n');
console.log(JSON.stringify({ ...out, stats: out.stats ? 'present' : null }));
