// The programs of BusyBox that learn about the machine from /proc and /sys, unmodified, on the files the layer answers.
import fs from 'node:fs';
import path from 'node:path';
import { describe, expect } from 'vitest';
import { linuxTest as base } from './fixtures.ts';
import { run, type KillCall } from '@armuser/linux';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import { MemoryFs, memoryHost } from '@armuser/linux/host-memory';
import { BUSYBOX_STATIC, pinned } from '../../../tests/support/pinned.ts';
import { elf as armElf, words } from '../../../tests/support/arm_guest.ts';

// An ELF32 program that writes what it reads of /proc/cpuinfo: openat, read into 4096 bytes of its stack, write, exit.
function armCat(): Uint8Array {
  const image = armElf.slice();
  words(image, 256, [0xe3e00063, 0xe28f1038, 0xe3a02000, 0xe3007142, 0xef000000, 0xe24dda01, 0xe1a0100d, 0xe3a02a01, 0xe3a07003, 0xef000000,
    0xe1a02000, 0xe3a00001, 0xe3a07004, 0xef000000, 0xe3a00000, 0xe3a07001, 0xef000000]);
  image.set(new TextEncoder().encode('/proc/cpuinfo\0'), 324);
  return image;
}

const test = base
  .extend('busybox', async ({ tempDir, runChild }) => {
    await runChild('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', tempDir, 'bin/busybox.static']);
    return new Uint8Array(fs.readFileSync(path.join(tempDir, 'bin', 'busybox.static')));
  })
  .extend('applet', ({ module, busybox }) => async (...argv: string[]) => {
    const chunks: string[] = [];
    const sink = (b: Uint8Array): void => { chunks.push(new TextDecoder().decode(b)); };
    const files = new MemoryFs();
    files.add('/bin', 'dir');
    files.add('/bin/busybox', 'file', { bytes: busybox, mode: 0o755 });
    const host = memoryHost({ fs: files, stdout: sink, stderr: sink });
    const outcome = await run({ module, fingerprint: moduleFingerprint, elf: busybox, argv: ['busybox', ...argv], host });
    return { outcome, output: chunks.join('') };
  });

const succeeded = { kind: 'exit', code: 0 };

describe('busybox reads /proc', () => {
  test('ps, pidof and kill see a process supplied by the host', async ({ module, busybox }) => {
    const files = new MemoryFs();
    files.add('/proc', 'dir');
    files.add('/proc/1000', 'dir');
    const enc = new TextEncoder();
    files.add('/proc/1000/stat', 'file', { bytes: enc.encode(`1000 (server) S 1 1000 1000 0 -1 ${'0 '.repeat(44)}\n`) });
    files.add('/proc/1000/cmdline', 'file', { bytes: enc.encode('server\0--local\0') });
    const calls: KillCall[] = [];
    for (const argv of [['ps'], ['pidof', 'server'], ['kill', '-0', '1000'], ['kill', '-9', '1000']]) {
      const chunks: string[] = [];
      const host = memoryHost({ fs: files, stdout: (b) => { chunks.push(new TextDecoder().decode(b)); } });
      host.kill = (call) => {
        calls.push(call);
        return call.pid === 1000 ? 0 : -3;
      };
      expect(await run({ module, fingerprint: moduleFingerprint, elf: busybox, argv: ['busybox', ...argv], host, uid: 0xfffffffe })).toMatchObject(succeeded);
      if (argv[0] === 'ps') expect(chunks.join('')).toMatch(/\b1000\s+.*server --local\n/);
      if (argv[0] === 'pidof') expect(chunks.join('')).toBe('1000\n');
    }
    expect(calls).toEqual([0, 9].map((sig) => ({
      pid: 1000, sig, senderPid: 100, senderUid: 0xfffffffe, senderEuid: 0xfffffffe, senderCapKill: false,
    })));
  });

  test.for([
    { argv: ['ps'], shape: /^\s*PID\s+USER\s+TIME\s+COMMAND\n\s*100\s+\S+\s+\d+:\d\d busybox ps\n$/ },
    { argv: ['top', '-bn1'], shape: /^Mem: \d+K used, \d+K free, .*\nCPU: .*\nLoad average: .*\n\s*PID\s+PPID\s+USER\s+STAT.*\n\s*100\s+1\s+.*busybox top -bn1\n+$/ },
    { argv: ['free'], shape: /total\s+used\s+free.*\nMem:\s+[1-9]\d*\s+\d+\s+\d+.*\nSwap:\s+0\s+0\s+0\n$/ },
    { argv: ['df'], shape: /^Filesystem\s+1K-blocks\s+Used\s+Available Use% Mounted on\n(.*\n)*.*\s\/\n/ },
    { argv: ['uptime'], shape: /up 0 min.*load average: 0\.00, 0\.00, 0\.00\n$/ },
    { argv: ['nproc'], shape: /^1\n$/ },
    { argv: ['cat', '/proc/cpuinfo'], shape: /^processor\t: 0\n(.*\n)*Features\t: fp asimd .*\n/ },
  ])('$argv', async ({ argv, shape }, { applet }) => {
    const { outcome, output } = await applet(...argv);
    expect({ outcome, output }).toMatchObject({ outcome: succeeded, output: expect.stringMatching(shape) });
  });

  test('ls -l names what the descriptors of a process hold', async ({ applet }) => {
    expect(await applet('ls', '-l', '/proc/self/fd/')).toMatchObject({ outcome: succeeded, output: expect.stringMatching(/ 1 -> pipe:\[\d+\]\n/) });
  });

  test('a 32-bit program reads the cpuinfo of an AArch32 process', async ({ module }) => {
    const chunks: string[] = [];
    const host = memoryHost({ stdout: (b) => { chunks.push(new TextDecoder().decode(b)); } });
    const outcome = await run({ module, fingerprint: moduleFingerprint, elf: armCat(), argv: ['cat'], host });
    expect({ outcome, output: chunks.join('') }).toMatchObject({ outcome: succeeded,
      output: expect.stringMatching(/^processor\t: 0\nmodel name\t: ARMv8 Processor rev \d+ \(v8l\)\nBogoMIPS\t: .*\nFeatures\t: half thumb fastmult vfp edsp neon .*\n/) });
  });
});
