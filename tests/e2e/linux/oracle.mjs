// The system-call test programs of this directory, and the real kernel as their judge.
// Each program makes system calls and prints what it saw as text that does not vary between runs (sys.h). expected/NAME.txt holds what the program
// printed on an AArch64 Linux kernel, then "exit STATUS". The e2e test runs the same binary on the Linux layer and compares.
//
//   node tests/e2e/linux/oracle.mjs record WORKDIR [PROGRAM...]
// builds the programs and runs each one on the Linux kernel of KERNEL_URL below, booted by qemu-system-aarch64 with an initial
// RAM disk that holds the pinned static busybox, a script and the directory tree the test gives the layer. Each program runs as root, without an
// environment, in a fresh copy of the tree, with a file as its standard output. The machine has no network but its loopback interface and powers off at the end. The step
// writes expected/NAME.txt and expected/KERNEL (the kernel release). It needs qemu-system-aarch64, bsdtar, cmake, and the packages of the e2e tests in build/ext
// (their CTest fixtures download them: ctest --preset wasm32 -R '^fetch_'). The kernel is a Debian package from snapshot.debian.org, which keeps every version it ever served, so a recording can be made again. ARMUSER_LLVM_BIN is the directory of the clang and lld of Emscripten (default: em-config LLVM_ROOT).
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { BUSYBOX_STATIC, pinned } from '../../support/pinned.ts';

const here = import.meta.dirname;
// The kernel package (Debian linux-image, GPL-2.0-only: a test input), from the snapshot archive. Only this script needs it: it downloads it with the script of the CTest fixtures.
const KERNEL_URL = 'https://snapshot.debian.org/archive/debian/20260228T083928Z/pool/main/l/linux/linux-image-6.18.15%2Bdeb14-cloud-arm64-unsigned_6.18.15-1_arm64.deb';
const KERNEL_SHA256 = '806e768e74ea0331be28edbb4403c304af5a6ca9210cd1b8f838efa35595a36a';
const KERNEL = 'linux-image-6.18.15-cloud-arm64_6.18.15-1_arm64.deb', KERNEL_IMAGE = './boot/vmlinuz-6.18.15+deb14-cloud-arm64';
// The programs whose peer the layer does not play itself (datagrams between the processes of a run): the kernel records them with their own child
// as the peer, and packages/linux/test/resolve.test.ts runs them on the layer with a peer outside the run. packages/linux/test/integration/linux.test.mjs does not run them.
// smaps reads /proc/self/smaps, which the layer does not have: packages/linux/test/diagnostics_report.test.ts runs it there and describes its mappings from the memory report.
// sigoutside sends its subject signals from a process outside the pid namespace of the subject (it reads /proc of the machine for that): packages/linux/test/send_signal.test.ts runs the subject alone on the layer, with the embedder as the sender.
const outsidePrograms = ['datagram', 'sigoutside', 'smaps'];
// Built from the source of another program: build.cmake says how.
const variants = ['auxv_dyn'];
// Every C and C++ file of this directory is a program, but the outside ones and cxxplug, the library that cxx loads with dlopen.
export const programs = [...fs.readdirSync(here).filter((f) => /\.(c|cpp)$/.test(f)).map((f) => f.replace(/\.(c|cpp)$/, ''))
  .filter((name) => name !== 'cxxplug' && !outsidePrograms.includes(name)), ...variants].sort();
const allPrograms = [...programs, ...outsidePrograms];
// KERNEL names the one kernel that every recorded file comes from. A recording of some programs on another kernel would leave a mixed set that looks uniform.
function refuseMixedKernels(kernel, everyProgram, recorded) {
  if (!everyProgram && recorded !== null && recorded !== kernel) throw new Error(`this machine runs ${kernel}, the recorded files come from ${recorded}: record every program again, or none`);
}
// The machine that records runs the host's own CPU under a hypervisor: hvf on macOS, KVM on Linux. Never tcg, whose emulated CPU would answer for a
// real one. The ID registers (idreg.txt) are the CPU's, so they come from Apple silicon only, and another host records the other programs.
function qemuMachine(selected) {
  if (process.arch === 'arm64' && process.platform === 'darwin') return ['-machine', 'virt', '-accel', 'hvf', '-cpu', 'max'];
  if (process.arch === 'arm64' && process.platform === 'linux') {
    if (selected.includes('idreg')) throw new Error('idreg records the ID registers of Apple silicon: name the programs to record without it');
    return ['-machine', 'virt', '-accel', 'kvm', '-cpu', 'host'];
  }
  throw new Error('the kernel recordings come from an AArch64 host under hvf or KVM: this host is not one');
}
export const expectedFile = (name) => path.join(here, 'expected', `${name}.txt`);

// The build of the programs and the tree they see as "/" are the scripts build.cmake and root.cmake, which the CTest entries of the native preset run too.
const repo = path.join(here, '..', '..', '..');
const script = (file, ...defs) => {
  const r = spawnSync('cmake', [...defs.map(([k, v]) => `-D${k}=${v}`), '-P', path.join(here, file)], { encoding: 'utf8' });
  if (r.status !== 0) throw new Error(`${file} failed: ${r.error ?? r.stderr}`);
};

// Builds the named programs with the clang and lld that come with Emscripten.
export function build(names, outDir) {
  const bin = process.env.ARMUSER_LLVM_BIN ?? execFileSync('em-config', ['LLVM_ROOT'], { encoding: 'utf8' }).trim();
  script('build.cmake', ['LLVM_BIN', bin], ['EXT', path.join(repo, 'build', 'ext')], ['SRC', here], ['OUT', outDir], ['NAMES', names.join(',')]);
}

// Makes the directory tree a program sees as "/": a few files, a directory, symbolic links, an empty directory to write in, and the programs.
export function makeRoot(root, buildDir) {
  script('root.cmake', ['ROOT', root], ['BUILD', buildDir], ['EXT', path.join(repo, 'build', 'ext')], ['PROGRAMS', programs.join(',')]);
}

// The nodes of /dev that the program dev finds in its root: the device numbers of Linux (Documentation/admin-guide/devices.txt).
const DEVICES = [['null', 1, 3], ['zero', 1, 5], ['full', 1, 7], ['random', 1, 8], ['urandom', 1, 9], ['tty', 5, 0]];

function record(workDir, selected) {
  const buildDir = path.join(workDir, 'build'), disk = path.join(workDir, 'disk');
  build(allPrograms, buildDir);
  fs.rmSync(disk, { recursive: true, force: true });
  makeRoot(path.join(disk, 'w'), buildDir);
  for (const name of outsidePrograms) fs.copyFileSync(path.join(buildDir, name), path.join(disk, 'w', 'bin', name));
  execFileSync('cmake', [`-DFILE=${path.join(repo, 'build', 'ext', KERNEL)}`, `-DURL=${KERNEL_URL}`, `-DSHA256=${KERNEL_SHA256}`, '-P', path.join(repo, 'cmake', 'fetch.cmake')], { stdio: 'inherit' });
  // A Debian package is an ar archive whose data.tar.xz holds the files; bsdtar reads both.
  const image = execFileSync('bsdtar', ['-xOf', pinned(KERNEL), 'data.tar.xz'], { maxBuffer: 1 << 28 });
  execFileSync('bsdtar', ['-xf', '-', '-C', workDir, '-s', ',.*/,boot/,', KERNEL_IMAGE], { input: image });
  execFileSync('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', workDir, 'bin/busybox.static'], { stdio: 'ignore' });
  fs.mkdirSync(path.join(disk, 'bin'));
  fs.copyFileSync(path.join(workDir, 'bin', 'busybox.static'), path.join(disk, 'bin', 'busybox'));
  // The script is process 1, so a program is not: the kernel treats the signals of process 1 specially. The output goes to the console as base64,
  // because a terminal rewrites line ends.
  fs.writeFileSync(path.join(disk, 'init'), `#!/bin/busybox sh
b=/bin/busybox
umask 022
# The machine has io_uring switched off (the layer has none): io_uring_setup answers the way a kernel of that setting does.
$b mkdir -p /proc
$b mount -t proc proc /proc
echo 2 > /proc/sys/kernel/io_uring_disabled
# Hard and symbolic links without the protection that some distributions switch on by default: off is the kernel's own default, and the layer's.
echo 0 > /proc/sys/fs/protected_hardlinks
echo 0 > /proc/sys/fs/protected_symlinks
# The only network is the loopback interface, which the layer has too.
$b ifconfig lo 127.0.0.1 up
for p in ${selected.join(' ')}; do
  # identity sets the nice value of every process of its user, root, which on a machine is every process: each program starts from 0 again.
  for q in $($b ls /proc); do case $q in *[!0-9]*) ;; *) $b renice 0 -p $q ;; esac; done > /dev/null 2>&1
  $b cp -a /w /r
  if [ $p = dev ]; then
    $b mkdir -m 755 /r/dev
${DEVICES.map(([n, major, minor]) => `    $b mknod -m 666 /r/dev/${n} c ${major} ${minor}`).join('\n')}
    $b ln -s /proc/self/fd /r/dev/fd
    $b ln -s /proc/self/fd/0 /r/dev/stdin
    $b ln -s /proc/self/fd/1 /r/dev/stdout
    $b ln -s /proc/self/fd/2 /r/dev/stderr
  fi
  # dev, memfd, shared, sharedfile, shm, smaps, procfs, proctree and sigoutside read /proc, and procfs and proctree files of /sys, which the root of the program has to hold.
  if [ $p = dev ] || [ $p = shared ] || [ $p = sharedfile ] || [ $p = memfd ] || [ $p = shm ] || [ $p = smaps ] || [ $p = procfs ] || [ $p = proctree ] || [ $p = sigoutside ]; then
    $b mkdir -m 555 /r/proc
    $b mount -t proc proc /r/proc
  fi
  if [ $p = procfs ] || [ $p = proctree ]; then
    $b mkdir -m 555 /r/sys
    $b mount -t sysfs sysfs /r/sys
  fi
  $b env -i $b chroot /r /bin/$p > /out 2>&1
  echo "exit $?" >> /out
  if [ $p = dev ] || [ $p = shared ] || [ $p = sharedfile ] || [ $p = memfd ] || [ $p = shm ] || [ $p = smaps ] || [ $p = procfs ] || [ $p = proctree ] || [ $p = sigoutside ]; then $b umount /r/proc; fi
  if [ $p = procfs ] || [ $p = proctree ]; then $b umount /r/sys; fi
  $b rm -rf /r
  echo "BEGIN $p"
  $b base64 /out
  echo "END $p"
done
echo "KERNEL $($b uname -srm)"
$b poweroff -f
`, { mode: 0o755 });
  // Every file of the RAM disk belongs to root, whoever builds it.
  const cpio = path.join(workDir, 'disk.cpio');
  execFileSync('bsdtar', ['--format', 'newc', '--uid', '0', '--gid', '0', '-cf', cpio, '-C', disk, '.']);
  const r = spawnSync('qemu-system-aarch64', [...qemuMachine(selected), '-m', '512', '-nographic', '-no-reboot', '-nic', 'none',
    '-kernel', path.join(workDir, 'boot', path.basename(KERNEL_IMAGE)), '-initrd', cpio, '-append', 'console=ttyAMA0 quiet panic=-1'],
  { stdio: ['ignore', 'pipe', 'pipe'], maxBuffer: 1 << 26, timeout: 300000, killSignal: 'SIGKILL' });
  if (r.status !== 0) throw new Error(`qemu-system-aarch64 failed: ${r.error ?? r.stderr}`);
  const console_ = r.stdout.toString('latin1').replace(/\r/g, '');
  const kernel = /^KERNEL (Linux \S+ aarch64)$/m.exec(console_)?.[1];
  if (!kernel) throw new Error('the machine did not reach the end of its script on an AArch64 Linux kernel');
  const outputs = selected.map((name) => {
    const m = new RegExp(`^BEGIN ${name}\n([A-Za-z0-9+/=\n]*)END ${name}$`, 'm').exec(console_);
    const out = Buffer.from(m?.[1] ?? '', 'base64');
    if (!/\nexit \d+\n$/.test(out.toString('latin1'))) throw new Error(`no output or no exit status from ${name}`);
    return out;
  });
  fs.mkdirSync(path.join(here, 'expected'), { recursive: true });
  const kernelFile = path.join(here, 'expected', 'KERNEL');
  refuseMixedKernels(kernel, selected.length === allPrograms.length, fs.existsSync(kernelFile) ? fs.readFileSync(kernelFile, 'utf8').trim() : null);
  selected.forEach((name, i) => fs.writeFileSync(expectedFile(name), outputs[i]));
  fs.writeFileSync(path.join(here, 'expected', 'KERNEL'), `${kernel}\n`);
  process.stdout.write(`recorded ${selected.length} programs on ${kernel}\n`);
}
if (import.meta.main) {
  if (process.argv[2] !== 'record' || !process.argv[3]) {
    process.stderr.write('usage: node tests/e2e/linux/oracle.mjs record WORKDIR [PROGRAM...]\n');
    process.exit(64);
  }
  const selected = process.argv.slice(4);
  const unknown = selected.filter((name) => !allPrograms.includes(name));
  if (unknown.length) throw new Error(`not a program: ${unknown.join(' ')}`);
  if (new Set(selected).size !== selected.length) throw new Error('duplicate program in recording selection');
  record(path.resolve(process.argv[3]), selected.length ? selected : allPrograms);
}
