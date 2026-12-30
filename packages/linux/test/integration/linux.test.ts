import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { Worker } from 'node:worker_threads';
import { afterAll, beforeAll, test } from 'vitest';
import { drive, fingerprint, restore, run, start, type Host, type ProcessExit, type DriveHooks } from '@armuser/linux';
import { moduleOptions } from '@armuser/linux/host-node';
import { memoryHost } from '@armuser/linux/host-memory';
import { movz, SVC, tinyElf } from '../../../../tests/support/guest.ts';
import { ending, hostFactory } from '../../../../tests/support/hosts.ts';
import { build, expectedFile, makeRoot, programs } from '../../../../tests/e2e/linux/oracle.ts';
import { BOOTTIME } from '../step_guests.ts';

const moduleUrl = process.env.ARMUSER_MODULE;
const workDir = path.join(process.env.ARMUSER_E2E_DIR ?? '', 'linux');

const jit = moduleUrl?.endsWith('_jit.wasm') ? { threshold: 64 } : undefined;
const kind = process.env.ARMUSER_HOST ?? 'node';
assert.ok(kind === 'node' || kind === 'memory', 'ARMUSER_HOST must be node or memory');
const counts = (process.env.ARMUSER_WORKERS ?? '0').split(',').map(value => {
  assert.ok(/^\d+$/.test(value) && Number(value) <= 64, `invalid worker count: ${value}`);
  return Number(value);
});
const matrix = new Map<string, string>();
const entries = fs.readFileSync(new URL('../../../../tests/e2e/linux/matrix.txt', import.meta.url), 'utf8');
for (const line of entries.split(/\r?\n/).filter(Boolean)) {
  const match = /^(red-workers|interleaved)\t([^\t]+)\t[^\t]+$/.exec(line);
  assert.ok(match?.[1] && match[2], `invalid Linux matrix entry: ${line}`);
  matrix.set(match[2], match[1]);
}

const workers: Worker[] = [];
beforeAll(() => {
  assert.ok(moduleUrl && process.env.ARMUSER_E2E_DIR, 'set ARMUSER_MODULE and ARMUSER_E2E_DIR (ctest does)');
  build(programs, path.join(workDir, 'build'));
  while (workers.length < Math.max(...counts)) workers.push(new Worker(new URL(import.meta.resolve('@armuser/linux/worker'))));
}, 120_000);
afterAll(async () => { await Promise.all(workers.map(worker => worker.terminate())); });

// A writable shared mapping of a file needs its identity (NodeHostOptions.fileIdentity). One run keeps its files, so device and inode name them.
const fileIdentity = (fd: number) => {
  const st = fs.fstatSync(fd, { bigint: true });
  return 1n + ((st.dev << 48n) ^ st.ino) % 0xffff_ffff_ffff_fffen;
};

// The directory of the named semaphores, which these hosts cannot make under the /dev they serve.
const namedSemaphores = new Set(['pshared']);
const virtualTime = new Set(['timers']);
function withVirtualTime(host: Host & DriveHooks) {
  let elapsed = 0n;
  host.clock = (id) => {
    if (id !== 0 && id !== 1) return -22n;
    elapsed += 1000n;
    return id === 0 ? 1735689600000000000n + elapsed : elapsed + 1000000000n;
  };
  host.sleep = (ns) => { elapsed += BigInt(ns); return 0; };
  return host;
}

test('processExit reports the guest clock reading used as the exit code', async () => {
  const host = memoryHost();
  host.clock = () => 31_000_000_000n;
  const exits: ProcessExit[] = [];
  host.processExit = (event) => { exits.push(event); };
  const result = await run({ ...moduleOptions(moduleUrl), elf: BOOTTIME, argv: ['/bin/time'], host, monotonicPassthrough: true });
  assert.deepEqual(result, { kind: 'exit', code: 31 });
  assert.deepEqual(exits, [{
    size: 72, pid: 100, tid: 0, wstatus: 31 << 8, signalCode: 0, faultAddress: 0n,
    senderPid: 0, senderUid: 0, comm: 'time', threadComm: '',
  }]);
});

test('kill passes the sender credentials and rejects invalid host answers before conversion to i32', async () => {
  const elf = tinyElf([
    movz(0, 1000), movz(1, 0), movz(2, 0), movz(8, 147), SVC,  // setresuid(1000, 0, 0)
    movz(0, 1000), movz(1, 9), movz(8, 129), SVC,              // kill(1000, 9)
    0xcb0003e0, movz(8, 94), SVC,                              // neg x0, x0 and exit_group(errno)
  ]);
  const options = moduleOptions(moduleUrl);
  for (const [answer, errno] of [[-1, 1], [undefined, 5], [null, 5], [false, 5], ['0', 5], [NaN, 5], [-0.5, 5], [0.5, 5], [2 ** 32, 5]] as const) {
    const host = memoryHost();
    host.kill = (call) => {
      assert.deepEqual(call, { pid: 1000, sig: 9, senderPid: 100, senderUid: 1000, senderEuid: 0, senderCapKill: true });
      return answer as number;
    };
    const result = await run({ ...options, elf, argv: ['kill'], host });
    assert.deepEqual(result, { kind: 'exit', code: errno }, `host returned ${String(answer)}`);
  }
});

for (const count of counts) {
  for (const name of programs) {
    if (count && matrix.get(name) === 'interleaved') continue;
    const check = count && matrix.get(name) === 'red-workers' ? test.fails : test;
    check(`${name} (${count} workers): the layer answers as Linux does`, async () => {
      assert.ok(fs.existsSync(expectedFile(name)), `no recorded output of ${name}: pnpm record:linux WORKDIR`);
      const expected = fs.readFileSync(expectedFile(name), 'latin1');
      const buildDir = path.join(workDir, 'build'), root = path.join(workDir, `root-${name}`);
      makeRoot(root, buildDir, name);
      if (namedSemaphores.has(name)) fs.mkdirSync(path.join(root, 'dev', 'shm'), { recursive: true });
      const out: Buffer[] = [];
      const sink = (b: Uint8Array) => out.push(Buffer.from(b));
      const made = hostFactory(kind, root, { fileIdentity })({ stdin: new Uint8Array(0), stdout: sink, stderr: sink });
      if (name === 'rofs') {
        const stat = made.stat.bind(made);
        made.stat = (path, flags, out) => {
          const r = stat(path, flags, out);
          if (r === 0 && /^\/dir(?:\/|$)/.test(new TextDecoder().decode(path))) out[72] = 1; // ST_RDONLY
          return r;
        };
      }
      using session = await start({ ...moduleOptions(moduleUrl), jit, elf: fs.readFileSync(path.join(buildDir, name)), argv: [`/bin/${name}`], host: kind === 'node' && virtualTime.has(name) ? withVirtualTime(made) : made });
      if (count) await session.attachWorkers(workers.slice(0, count));
      const r = await drive(session);
      if (jit) assert.ok(session.jitStats().insns > 0);
      const got = Buffer.concat(out).toString('latin1') + ending(r);
      assert.equal(got, expected);
    });
  }
}

if (moduleUrl?.endsWith('.wasm')) {
  test('a hot loop keeps the moved bytes through a switch and a snapshot', async () => {
    const options = moduleOptions(moduleUrl);
    assert.ok('module' in options);
    const { module } = options;
    const loaded = { module, fingerprint: await fingerprint(module), jit };
    const elf = fs.readFileSync(path.join(workDir, 'build', 'lowhot'));
    const out: Buffer[] = [];
    const host = () => memoryHost({ stdout: b => out.push(Buffer.from(b)) });
    using original = await start({ ...loaded, host: host(), elf, argv: ['/bin/lowhot'] });
    assert.equal(original.step(200000).kind, 'yield');
    assert.equal(out.length, 0);
    if (jit) assert.ok(Number(original.jitStats().insns) > 0);
    while (!out.length) assert.equal(original.step(10000).kind, 'yield');
    const warm = jit ? Number(original.jitStats().insns) : 0;
    while (!Buffer.concat(out).includes('fresh =')) {
      assert.equal(original.step(50000).kind, 'yield');
    }
    if (jit) assert.ok(Number(original.jitStats().insns) > warm + 300000);
    using resumed = await restore({ ...loaded, host: host(), snapshot: original.snapshot() });
    const result = await drive(resumed);
    assert.equal(Buffer.concat(out).toString('latin1') + ending(result), fs.readFileSync(expectedFile('lowhot'), 'latin1'));
  });
}
