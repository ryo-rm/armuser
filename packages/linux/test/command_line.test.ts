// The command of the package, `armuser [options] ELF args...`: the file that "bin" of the package names, started by the Node that runs the tests, on the
// module the package ships. The guests are a few hand-assembled instructions, written to files of a directory of this machine.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { Profile } from 'pprof-format';
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { drive, start } from '@armuser/linux';
import { nodeHost } from '@armuser/linux/host-node';
import { SVC, movk, movz, tinyElf } from '../../../tests/support/guest.ts';
import { WHO, whoSaid } from './who_guest.ts';

const USAGE = /^(armuser: [^\n]*\n)?usage: /;

// write(1, "hi\n", 3); exit_group(7). The adr at word 1 points 28 bytes ahead, at the text after word 7.
const HELLO_EXIT_7 = tinyElf([movz(0, 1), 0x100000e1, movz(2, 3), movz(8, 64), SVC, movz(0, 7), movz(8, 94), SVC], 'hi\n');
// mremap(0x10000, 0, 4096, 0): an old size of 0, which the layer does not have.
const UNSUPPORTED = tinyElf([movz(0, 0), movk(0, 1, 1), movz(1, 0), movz(2, 4096), movz(3, 0), movz(8, 216), SVC]);
const KILL_SELF_WITH_SIGTERM = tinyElf([movz(8, 172), SVC, movz(1, 15), movz(8, 129), SVC]);   // kill(getpid(), SIGTERM)
const STORE_TO_8 = tinyElf([movz(20, 0x1234), movz(9, 8), 0xf900013f]);   // x20 = 0x1234; str xzr, [x9]: SIGSEGV, whose default action dumps core
const EXIT_GROUP_0 = [movz(0, 0), movz(8, 94), SVC];
// Writes each string of the argument list, or of the environment, to descriptor 1, with its end: x9 walks the pointers that begin at the stack pointer.
const strings = (environment: boolean): Buffer => tinyElf([
  0x910003e9,                                                          // mov x9, sp
  ...(environment ? [0xf940012a, 0x9100094a, 0x8b0a0d29] : [0x91002129]),   // x9 = &envp[0] (sp + 8 * (argc + 2)), or &argv[0] (sp + 8)
  0xf8408521,                                                          // loop: ldr x1, [x9], #8
  0xb4000121,                                                          // cbz x1, end
  movz(2, 0),
  0x38626823,                                                          // length: ldrb w3, [x1, x2]
  0x91000442,                                                          // add x2, x2, #1
  0x35ffffc3,                                                          // cbnz w3, length: the length includes the end
  movz(0, 1), movz(8, 64), SVC,                                        // write(1, x1, x2)
  0x17fffff7,                                                          // b loop
  ...EXIT_GROUP_0,                                                     // end
]);
// open("/file.txt"), read up to 16 bytes, write them to descriptor 1, exit_group(0). The path is the text after the last word.
const CAT_FILE = tinyElf([
  0x92800c60, 0x10000201, movz(2, 0), movz(8, 56), SVC,                // openat(AT_FDCWD, "/file.txt", O_RDONLY)
  0xd10083ff, 0x910003e1, movz(2, 16), movz(8, 63), SVC,               // sub sp, sp, #32; read(fd, sp, 16)
  0xaa0003e2, movz(0, 1), movz(8, 64), SVC,                            // write(1, sp, n)
  ...EXIT_GROUP_0,
], '/file.txt\0');
// mmap of 100 MiB, anonymous and private, and a store to each of its pages; exit_group(0).
const TOUCH_100_MIB = tinyElf([movz(0, 0), movz(1, 0), movk(1, 0x640, 1), movz(2, 3), movz(3, 0x22), 0x92800004, movz(5, 0), movz(8, 222), SVC,
  0xaa0003e2, 0x8b010003,                                              // x2 = the mapping; x3 = its end
  0x3900005f, 0x91400442, 0xeb03005f, 0x54ffffa3,                      // loop: strb wzr, [x2]; add x2, x2, #4096; cmp x2, x3; b.lo loop
  ...EXIT_GROUP_0]);
// mmap of the first page of "/file.txt" for reading, a count of 2^20 down to 0, then write(1, the mapping, 8); exit_group(0). The path is the text
// after the last word, 25 words after the adr.
const PRINT_MAPPED_FILE = tinyElf([
  0x92800c60, 0x10000321, movz(2, 0), movz(8, 56), SVC,                // openat(AT_FDCWD, "/file.txt", O_RDONLY)
  0xaa0003e4, movz(0, 0), movz(1, 0x1000), movz(2, 1), movz(3, 2), movz(5, 0), movz(8, 222), SVC,   // mmap(0, 4096, PROT_READ, MAP_PRIVATE, fd, 0)
  0xaa0003f3, movz(10, 0), movk(10, 0x10, 1),                          // x19 = the mapping; x10 = 2^20
  0xf100054a, 0x54ffffe1,                                              // loop: subs x10, x10, #1; b.ne loop
  0xaa1303e1, movz(0, 1), movz(2, 8), movz(8, 64), SVC,                // write(1, x19, 8)
  ...EXIT_GROUP_0,
], '/file.txt\0');

// The core as a kernel of Linux writes it: the note ARMUSER renamed, which other readers skip, and the pages of the mapping of path left out (p_filesz 0),
// as a kernel leaves out the pages a process only read from a file.
function asLinuxWrites(core: Uint8Array, path: string): Uint8Array {
  const out = core.slice(), v = new DataView(out.buffer), phoff = Number(v.getBigUint64(32, true)), mapped: bigint[] = [];
  for (let i = 0; i < v.getUint16(56, true); i++) {
    const ph = phoff + 56 * i;
    if (v.getUint32(ph, true) !== 4) continue;
    const start = Number(v.getBigUint64(ph + 8, true)), end = start + Number(v.getBigUint64(ph + 32, true));
    for (let at = start; at < end;) {
      const namesz = v.getUint32(at, true), descsz = v.getUint32(at + 4, true), desc = at + 12 + ((namesz + 3) & ~3);
      const name = Buffer.from(out.subarray(at + 12, at + 12 + namesz)).toString('latin1');
      if (name === 'ARMUSER\0') out[at + 12] = 'X'.charCodeAt(0);
      if (name === 'CORE\0' && v.getUint32(at + 8, true) === 0x46494c45) {   // NT_FILE
        const count = Number(v.getBigUint64(desc, true));
        const names = Buffer.from(out.subarray(desc + 16 + 24 * count, desc + descsz)).toString('latin1').split('\0');
        for (let k = 0; k < count; k++) if (names[k] === path) mapped.push(v.getBigUint64(desc + 16 + 24 * k, true));
      }
      at = desc + ((descsz + 3) & ~3);
    }
  }
  expect(mapped.length).toBe(1);
  for (let i = 0; i < v.getUint16(56, true); i++) {
    const ph = phoff + 56 * i;
    if (v.getUint32(ph, true) === 1 && v.getBigUint64(ph + 16, true) === mapped[0]) v.setBigUint64(ph + 32, 0n, true);
  }
  return out;
}

const commandTest = base.extend('armuser', ({ runChild }) => {
  const manifestUrl = new URL(import.meta.resolve('@armuser/linux/package.json'));
  const manifest = JSON.parse(fs.readFileSync(manifestUrl, 'utf8')) as { bin: { armuser: string } };
  const command: string = fileURLToPath(new URL(manifest.bin.armuser, manifestUrl));
  return async (args: string[], env: Record<string, string> = {}) => {
    const { status, stdout, stderr } = await runChild(process.execPath, [command, ...args], { env: { ARMUSER_MODULE: undefined, ...env }, allowFailure: true });
    return { status, stdout, stderr };
  };
});

describe('the command line', () => {
  base('is named armuser once installed', ({ manifest: { bin } }) => {
    expect(Object.keys(bin)).toEqual(['armuser']);
  });

  base('runs a static guest with no module path', async ({ runChild, exampleDir: work, manifest: { bin } }) => {
    const { status, stdout } = await runChild(process.execPath, [fileURLToPath(new URL(`../${bin.armuser}`, import.meta.url)), '--root', path.join(work, 'DIR'), path.join(work, 'program')], { allowFailure: true, env: { ARMUSER_MODULE: undefined } });
    expect([status, stdout.split('\n')[0]]).toEqual([0, 'counter 80000 ids 1 2 3 4']);
  });

  const test = commandTest.extend('files', ({ tempDir }) => {
    const file = (name: string) => path.join(tempDir, name);
    const root = file('root');
    fs.mkdirSync(root);
    fs.writeFileSync(path.join(root, 'file.txt'), 'one\ntwo\n');
    const guests: Record<string, Uint8Array> = { hello: HELLO_EXIT_7, unsupported: UNSUPPORTED, kill: KILL_SELF_WITH_SIGTERM, fault: STORE_TO_8, argv: strings(false), env: strings(true), cat: CAT_FILE, touch: TOUCH_100_MIB };
    for (const [name, elf] of Object.entries(guests)) fs.writeFileSync(file(name), elf);
    fs.writeFileSync(file('not-an-elf'), 'hello\n');
    return { file, root };
  });

  describe('runs a guest', () => {
    test('whose files are the directory of --root', async ({ armuser, files: { file, root } }) => {
      expect(await armuser(['--root', root, file('cat')])).toEqual({ status: 0, stdout: 'one\ntwo\n', stderr: '' });
    });

    test('places a large anonymous mapping in the direct block only with --direct-mmap', async ({ armuser, files: { file, root }, program }) => {
      const smaps = file('smaps');
      fs.writeFileSync(smaps, await program('smaps'));
      for (const direct of [false, true]) {
        const result = await armuser(['--root', root, ...(direct ? ['--direct-mmap'] : []), smaps, 'regions']);
        expect(result.status).toBe(0);
        const area = /^region area (0x[0-9a-f]+) /m.exec(result.stdout);
        expect(area).toBeTruthy();
        expect(Number(area![1]) < 65536 + (64 << 20)).toBe(direct);
      }
    });

    test('and ends with the exit status of the guest', async ({ armuser, files: { file } }) => {
      expect(await armuser([file('hello')])).toEqual({ status: 7, stdout: 'hi\n', stderr: '' });
    });

    test('that a stop ended with status 125 and the reason on stderr', async ({ armuser, files: { file } }) => {
      expect(await armuser([file('unsupported')])).toEqual({ status: 125, stdout: '', stderr: 'armuser: unimplemented mremap with an old size of 0\n' });
    });

    test('that a signal killed with 128 plus the number of the signal', async ({ armuser, files: { file } }) => {
      expect(await armuser([file('kill')])).toEqual({ status: 143, stdout: '', stderr: 'armuser: the program was killed by SIGTERM\n' });
    });

    test('and writes the core file of --core when a signal that dumps core kills it, and no file for one that does not', async ({ armuser, files: { file } }) => {
      const core = file('core');
      expect(await armuser(['--core', core, file('fault')])).toEqual({ status: 139, stdout: '', stderr: `armuser: the program was killed by SIGSEGV (core written to ${core})\n` });
      const bytes = fs.readFileSync(core);
      expect([bytes.subarray(0, 4).toString('latin1'), bytes.readUInt16LE(16), bytes.readUInt16LE(18)]).toEqual(['\x7fELF', 4, 183]);   // ET_CORE, EM_AARCH64
      expect(bytes.includes(Buffer.from([0x34, 0x12, 0, 0, 0, 0, 0, 0]))).toBe(true);   // x20 in NT_PRSTATUS
      fs.rmSync(core);
      expect((await armuser(['--core', core, file('kill')])).status).toBe(143);
      expect(fs.existsSync(core)).toBe(false);
    });

    test('from the core file of --from-core in place of ELF, which goes on where the core was written', async ({ armuser, files: { file } }) => {
      const core = file('fault.core');
      expect((await armuser(['--core', core, file('fault')])).status).toBe(139);
      // The core is of the store that faulted: the run starts at it, with x20 as it was, and faults again.
      const again = file('again.core');
      expect(await armuser(['--core', again, '--from-core', core])).toEqual({ status: 139, stdout: '', stderr: `armuser: the program was killed by SIGSEGV (core written to ${again})\n` });
      expect(fs.readFileSync(again).includes(Buffer.from([0x34, 0x12, 0, 0, 0, 0, 0, 0]))).toBe(true);
      expect((await armuser(['--from-core', core, file('fault')])).status).toBe(125);
      expect(await armuser(['--from-core', file('hello')])).toMatchObject({ status: 126 });
      // --core naming the file of --from-core, by its name or by another link, would empty the file the run reads its pages from: refused, the file kept.
      const before = fs.readFileSync(core);
      const link = file('fault-link.core');
      fs.linkSync(core, link);
      for (const name of [core, link]) {
        expect(await armuser(['--core', name, '--from-core', core])).toEqual({ status: 125, stdout: '', stderr: `armuser: --core ${name} names the file of --from-core\n` });
        expect(fs.readFileSync(core).equals(before)).toBe(true);
      }
    });

    test('from a core of Linux, whose pages of a mapped file are read from the file of --root that the core names', async ({ armuser, files: { file, root }, module }) => {
      let whole: Buffer;
      {
        using host = nodeHost({ root });
        using session = await start({ module, elf: PRINT_MAPPED_FILE, argv: ['guest'], host });
        expect(await drive(session, { budget: 10000 })).toMatchObject({ kind: 'yield' });
        const pieces: Buffer[] = [];
        const size = Number(session.writeCore(100, (offset, bytes) => void (pieces[Number(offset)] = Buffer.from(bytes))));
        whole = Buffer.alloc(size);
        pieces.forEach((bytes, offset) => bytes.copy(whole, offset));
      }
      const core = file('linux.core');
      fs.writeFileSync(core, asLinuxWrites(whole, '/file.txt'));
      expect(await armuser(['--root', root, '--from-core', core])).toEqual({ status: 0, stdout: 'one\ntwo\n', stderr: '' });
    });
  });

  describe('gives the guest', () => {
    test('the variables of --env, in order', async ({ armuser, files: { file } }) => {
      expect(await armuser(['--env', 'A=1', '--env', 'PATH=/bin:/usr/bin', file('env')])).toEqual({ status: 0, stdout: 'A=1\0PATH=/bin:/usr/bin\0', stderr: '' });
    });

    test('no environment without --env', async ({ armuser, files: { file } }) => {
      expect(await armuser([file('env')])).toEqual({ status: 0, stdout: '', stderr: '' });
    });

    test('the path of the file as its name without --argv0', async ({ armuser, files: { file } }) => {
      expect(await armuser([file('argv')])).toEqual({ status: 0, stdout: `${file('argv')}\0`, stderr: '' });
    });

    test('the name of --argv0', async ({ armuser, files: { file } }) => {
      expect(await armuser(['--argv0', 'env', file('argv')])).toEqual({ status: 0, stdout: 'env\0', stderr: '' });
    });

    test('the words after the file, flags included', async ({ armuser, files: { file } }) => {
      expect(await armuser([file('argv'), '-n', 'x'])).toEqual({ status: 0, stdout: `${file('argv')}\0-n\0x\0`, stderr: '' });
    });

    // A value that begins with a dash is the value of the option before it ("-sh" is the name of a login shell).
    test.for([[['--argv0', '-sh'], '-sh\0', 'argv'], [['--argv0=-sh'], '-sh\0', 'argv'], [['--env', '-A=1'], '-A=1\0', 'env']] as const)('%j: a value that begins with a dash', async ([options, stdout, guest], { armuser, files: { file } }) => {
      expect(await armuser([...options, file(guest)])).toEqual({ status: 0, stdout, stderr: '' });
    });

    test('an option written as --option=value', async ({ armuser, files: { file, root } }) => {
      expect(await armuser([`--root=${root}`, '--env=A=1', file('env')])).toEqual({ status: 0, stdout: 'A=1\0', stderr: '' });
    });
  });

  describe('--memory', () => {
    test('without it is 64 MiB', async ({ armuser, files: { file } }) => {
      expect(await armuser([file('touch')])).toEqual({ status: 137, stdout: '', stderr: 'armuser: the program was killed by SIGKILL\n' });
    });

    test.for(['256M', '256m', '268435456', '262144K', '1G'])('%s holds 100 MiB that a guest uses', async (size, { armuser, files: { file } }) => {
      expect(await armuser(['--memory', size, file('touch')])).toEqual({ status: 0, stdout: '', stderr: '' });
    });

    // The size is bytes, or a number with K, M or G of 1024; 1 MiB to 1 TiB, in whole MiB.
    test.for([['--memory', '0'], ['--memory', 'x'], ['--memory', '1048577M'], ['--memory', '4294967360M'], ['--memory', '1.5'], ['--memory', '-1M'], ['--memory', '64X'],
      ['--memory-mib', '256'], ['--env', 'NOEQUALS'], ['--env', '=v']] as const)('%s %s is refused with the usage', async ([option, value], { armuser, files: { file } }) => {
      const result = await armuser([option, value, file('hello')]);
      expect(result.status).toBe(125);
      expect(result.stderr).toMatch(USAGE);
    });
  });

  describe('--profile', () => {
    test('writes the profile with the names of the functions, and without them with --profile-raw', async ({ armuser, files: { file }, threadsPath }) => {
      for (const [raw, named] of [[[], true], [['--profile-raw'], false]] as const) {
        const out = file(`threads${named ? '' : '-raw'}.pb`);
        expect((await armuser(['--profile', out, ...raw, threadsPath, 'compute'])).status).toBe(0);
        const profile = Profile.decode(fs.readFileSync(out));
        const names = profile.function.map((fn) => profile.stringTable.strings[Number(fn.name)]);
        if (named) expect(names).toContain('compute');
        else expect(names).toEqual([]);
      }
    });

    test('writes the profile when the run throws after it ended', async ({ armuser, files: { file } }) => {
      const out = file('fault.pb');
      const result = await armuser(['--core', file('no-such-dir/core'), '--profile', out, file('fault')]);
      expect(result.status).toBe(125);
      expect(Profile.decode(fs.readFileSync(out)).sample.length).toBeGreaterThan(0);
    });

    test.for([['--profile-period', '5'], ['--profile-raw']] as const)('%s without --profile is refused with the usage', async (options, { armuser, files: { file } }) => {
      const result = await armuser([...options, file('hello')]);
      expect(result.status).toBe(125);
      expect(result.stderr).toMatch(USAGE);
    });
  });

  test('--first-touch names functions of a program with a GNU build id outside the root', async ({ armuser, files: { file, root }, touchPath }) => {
    const out = file('touch.folded');
    expect((await armuser(['--root', root, '--first-touch', out, touchPath])).status).toBe(0);
    expect(fs.readFileSync(out, 'utf8')).toMatch(/^_start;start_c;main;warm_cache;fill 28672$/m);
  });

  describe('--first-touch-frames', () => {
    test.for(['abc', '0', '129', '1.5'])('%s is refused with the usage instead of recording nothing', async (frames, { armuser, files: { file } }) => {
      const result = await armuser(['--first-touch', file('touch.folded'), '--first-touch-frames', frames, file('hello')]);
      expect(result.status).toBe(125);
      expect(result.stderr).toMatch(/^usage: /);
    });
  });

  describe('prints', () => {
    test('its usage for --help', async ({ armuser }) => {
      const result = await armuser(['--help']);
      expect(result.status).toBe(0);
      expect(result.stdout).toMatch(/^usage: armuser .*--module FILE\] \[--jit THRESHOLD\|default\] .*\[--jit-stats\] \[--core FILE\] \[--user UID\[:GID\]\] \[--cwd DIR\] \(ELF args\.\.\. \| --from-core FILE\)\n( {7}armuser --root DIR --write-assets OUT\n)?$/);
    });

    test('what was wrong and then the usage for an unknown option', async ({ armuser, files: { file } }) => {
      const result = await armuser(['--no-such-option', file('hello')]);
      expect(result.status).toBe(125);
      expect(result.stderr).toMatch(/^armuser: [^\n]*'--no-such-option'[^\n]*\nusage: /);
    });
  });

  describe('--module', () => {
    const missing = '/no/such/module.wasm';

    test('runs a plain module from a path or a file URL containing escaped characters', async ({ armuser, files: { file }, modulePath }) => {
      const module = file('linux %20 #1.wasm');
      fs.copyFileSync(modulePath, module);
      for (const name of [module, pathToFileURL(module).href]) {
        expect(await armuser(['--module', name, file('hello')])).toEqual({ status: 7, stdout: 'hi\n', stderr: '' });
      }
    });

    test('wins over the variable ARMUSER_MODULE', async ({ armuser, files: { file }, modulePath }) => {
      expect(await armuser(['--module', modulePath, file('hello')], { ARMUSER_MODULE: missing })).toEqual({ status: 7, stdout: 'hi\n', stderr: '' });
    });

    test('names a module that is not there, and so does ARMUSER_MODULE', async ({ armuser, files: { file } }) => {
      const result = await armuser([file('hello')], { ARMUSER_MODULE: missing });
      expect(result.status).toBe(125);
      expect(result.stderr).toMatch(/^armuser: the module \/no\/such\/module.wasm: no such file or directory\n/);
    });
  });

  describe('--user and --cwd', () => {
    const userTest = test.extend('whoPath', ({ files: { root, file } }) => {
      for (const dir of ['etc', 'work']) fs.mkdirSync(path.join(root, dir));
      fs.writeFileSync(path.join(root, 'etc/passwd'), 'app:x:100:101::/work:/bin/sh\n');
      fs.writeFileSync(path.join(root, 'etc/group'), 'extra:x:55:app\n');
      fs.writeFileSync(file('who'), WHO);
      return file('who');
    });

    // The ids of these tests are below 128, so the bytes that the guest writes come through a string as they are.
    userTest.for<[string, number, number]>([['100:101', 100, 101], ['100', 100, 0]])(
      'starts --user %s with those ids and no supplementary group, in the directory of --cwd', async ([user, uid, gid], { armuser, files: { root }, whoPath }) => {
        const { status, stdout, stderr } = await armuser(['--root', root, '--user', user, '--cwd', '/work', whoPath]);
        expect({ status, stderr }).toEqual({ status: 0, stderr: '' });
        expect(whoSaid([Buffer.from(stdout)])).toEqual({ cwd: '/work', uid, gid, groups: [] });
      });

    userTest.for(['app', '100:extra', '100:', ':101', '1:2:3', '4294967295', '0:4294967295', '4294967296', '0:4294967296'])('refuses --user %s with the usage', async (user, { armuser, files: { root }, whoPath }) => {
      const result = await armuser(['--root', root, '--user', user, whoPath]);
      expect(result.status).toBe(125);
      expect(result.stderr).toMatch(USAGE);
    });
  });

  // A file or a directory that the command line names and that is not there is the user's mistake: one line and a status, never a stack trace.
  describe('names in one line', () => {
    test.for<[string, number, (file: (name: string) => string) => string[]]>([
      ['a root that is not there with 125', 125, (file) => ['--root', file('no-such-root'), file('hello')]],
      ['a root that is a file with 125', 125, (file) => ['--root', file('hello'), file('hello')]],
      ['a program that is not there with 127', 127, (file) => [file('no-such-program')]],
      ['a directory given as the program with 126', 126, (file) => [file('root')]],
      ['a program that is no ELF file with 126', 126, (file) => [file('not-an-elf')]],
      ['a first-touch report that cannot be written with 125', 125, (file) => ['--first-touch', file('missing/report'), file('hello')]],
    ])('%s', async ([_, status, args], { armuser, files: { file } }) => {
      const result = await armuser(args(file));
      expect(result.status).toBe(status);
      expect(result.stderr).toMatch(/^armuser: [^\n]+\n$/);
    });
  });
});
