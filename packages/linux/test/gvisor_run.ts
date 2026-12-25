// A file holds the whole output however the run ends, and the runChild fixture gives none.
// fallow-ignore-next-line policy-violation:test-fixtures/run-child
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const command = fileURLToPath(new URL('../dist/host-node/run.js', import.meta.url));
const lists = fileURLToPath(new URL('../../../tests/e2e/gvisor/', import.meta.url));
// The tests find their helpers from where upstream's runner puts a program.
const RUNFILES = 'rf/_main/test/syscalls/linux';
const ENV = ['PATH=/bin:/sbin:/usr/bin:/usr/sbin', 'HOME=/root', 'LANG=C', 'TERM=dumb', 'TMPDIR=/tmp', 'TEST_TMPDIR=/tmp', 'TEST_SRCDIR=/rf', 'RUNFILES_DIR=/rf'];
const HANG_MS = 1_800_000;
// Their own code ends the process with 0, so no verdict is printed.
const ENDS_ITSELF = new Set(['fault_test FaultTest.InRange']);

function required(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is not set: run these tests with ctest --preset wasm32 -L gvisor-syscalls`);
  return value;
}

export const directory = (): string => required('ARMUSER_GVISOR_DIR');

export function programs(): string[] {
  const found = fs.readdirSync(path.join(directory(), 'build', 'bin')).filter((name) => name.endsWith('_test')).sort();
  if (found.length === 0) throw new Error('no test program was built');
  return found;
}

export function listed(name: 'passing' | 'passing-darwin' | 'passing-linux' | 'unstable'): string[] {
  return fs.readFileSync(path.join(lists, `${name}.txt`), 'utf8').split('\n').map((line) => line.replace(/#.*/, '').trim()).filter((line) => line !== '');
}

// A guest may leave a directory that its owner cannot list or change.
function remove(dir: string): void {
  const open = (at: string): void => {
    fs.chmodSync(at, 0o700);
    for (const entry of fs.readdirSync(at, { withFileTypes: true })) if (entry.isDirectory()) open(path.join(at, entry.name));
  };
  open(dir);
  fs.rmSync(dir, { recursive: true, force: true });
}

async function invoke(program: string, args: string[]): Promise<{ status: number | null; out: string }> {
  const runs = path.join(directory(), 'runs');
  fs.mkdirSync(runs, { recursive: true });
  // A copy of the tree shares its blocks only under the build directory, not under the one of the tempDir fixture.
  // fallow-ignore-next-line policy-violation:test-fixtures/temp-dir
  const work = fs.mkdtempSync(path.join(runs, `${program}-`));
  try {
    const root = path.join(work, 'root');
    fs.cpSync(path.join(directory(), 'root'), root, { recursive: true, verbatimSymlinks: true, mode: fs.constants.COPYFILE_FICLONE });
    for (const dir of ['tmp', 'var/tmp', 'dev/shm']) fs.chmodSync(path.join(root, dir), 0o1777);
    const elf = path.join(root, RUNFILES, program);
    fs.copyFileSync(path.join(directory(), 'build', 'bin', program), elf, fs.constants.COPYFILE_FICLONE);
    const out = path.join(work, 'out'), fd = fs.openSync(out, 'w');
    let status: number | null;
    try {
      status = await new Promise((resolve, reject) => {
        const child = spawn(process.execPath, [command, '--root', root, ...ENV.flatMap((e) => ['--env', e]), '--memory', '1G', '--argv0', `/${RUNFILES}/${program}`, elf, ...args],
          { stdio: ['ignore', fd, fd] });
        const hung = setTimeout(() => { child.kill('SIGKILL'); reject(new Error(`${program} ${args.join(' ').slice(0, 2000)}: still running after ${HANG_MS / 1000} s`)); }, HANG_MS);
        child.on('error', reject);
        child.on('close', (code) => { clearTimeout(hung); resolve(code); });
      });
    } finally {
      fs.closeSync(fd);
    }
    return { status, out: fs.readFileSync(out, 'utf8') };
  } finally {
    remove(work);
  }
}

export async function casesOf(program: string): Promise<string[]> {
  const { status, out } = await invoke(program, ['--gtest_list_tests']);
  if (status !== 0) throw new Error(`${program} --gtest_list_tests ended with ${status}:\n${out.slice(-2000)}`);
  const cases: string[] = [];
  let suite = '';
  for (const line of out.split('\n').map((l) => l.replace(/#.*/, '').trimEnd())) {
    if (/^[\w/]+\.$/.test(line)) suite = line;
    else if (suite !== '' && /^ {2}[\w/]+$/.test(line)) cases.push(suite + line.trim());
  }
  return cases.filter((name) => !/(^|[./])DISABLED_/.test(name));
}

// What one process's output says of the cases asked of it: those it began, and those of them that passed.
export function judge(program: string, asked: string[], status: number | null, out: string): { begun: string[]; passed: string[] } {
  const wanted = new Set(asked);
  const begun = [...new Set([...out.matchAll(/\[ RUN {6}\] ([\w./]+)/g)].map((m) => m[1]).filter((name) => wanted.has(name)))];
  const verdicts = new Map<string, string>();
  for (const [, verdict, name] of out.matchAll(/\[ +(OK|FAILED|SKIPPED) +\] ([\w./]+)/g)) if (!verdicts.has(name)) verdicts.set(name, verdict);
  const endedItself = (name: string): boolean => status === 0 && !verdicts.has(name) && ENDS_ITSELF.has(`${program} ${name}`)
    && !/: Failure$/m.test(out.slice(out.indexOf(`[ RUN      ] ${name}`)));
  const passed = begun.filter((name) => verdicts.get(name) === 'OK' || endedItself(name));
  // Nothing but the status tells of a crash or a stop after the last verdict. With no case passed, nothing rests on it:
  // a program whose global set-up fails skips every case and ends with 1.
  if (status !== 0 && passed.length > 0 && begun.length === wanted.size && begun.every((name) => verdicts.has(name) && verdicts.get(name) !== 'FAILED')) {
    throw new Error(`${program} ended with ${status} after its last case:\n${out.slice(-2000)}`);
  }
  return { begun, passed };
}

export async function passingCases(program: string, cases: string[]): Promise<string[]> {
  const passed: string[] = [];
  for (let left = cases; left.length > 0;) {
    const { status, out } = await invoke(program, [`--gtest_filter=${left.join(':')}`]);
    const judged = judge(program, left, status, out);
    passed.push(...judged.passed);
    // Without this, a run that begins no case would repeat for ever.
    const done = new Set(judged.begun.length > 0 ? judged.begun : [left[0]]);
    left = left.filter((name) => !done.has(name));
  }
  return passed;
}

// What a guest does with a file depends on the file system under its root.
export function expectedCases(): string[] {
  return [...listed('passing'), ...listed(process.platform === 'darwin' ? 'passing-darwin' : 'passing-linux')];
}

export function shard(): [number, number] {
  const [index, count] = required('ARMUSER_GVISOR_SHARD').split('/').map(Number);
  return [index, count];
}
