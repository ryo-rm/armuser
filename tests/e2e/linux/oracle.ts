// The system-call test programs of this directory, and the real kernel as their judge.
// Each program makes system calls and prints what it saw as text that does not vary between runs (sys.h). expected/NAME.txt holds what the program
// printed on an AArch64 Linux kernel, then "exit STATUS". The e2e test runs the same binary on the Linux layer and compares.
//
//   pnpm record:linux WORKDIR [PROGRAM...]
// builds the programs and runs each one on the Linux kernel of KERNEL_URL below, booted by qemu-system-aarch64 with an initial
// RAM disk that holds the pinned static busybox, a script and the directory tree the test gives the layer. Each program runs as root, without an
// environment, in a fresh copy of the tree, with a file as its standard output. The machine has no network but its loopback interface and powers off at the end. The step
// writes expected/NAME.txt and expected/KERNEL (the kernel release). It needs qemu-system-aarch64, bsdtar, cmake, and the packages of the e2e tests in build/ext
// (their CTest fixtures download them: ctest --preset wasm32 -R '^fetch_'). The kernel is a Debian package from snapshot.debian.org, which keeps every version it ever served, so a recording can be made again. ARMUSER_LLVM_BIN is the directory of the clang and lld of Emscripten (default: em-config LLVM_ROOT).
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { once } from 'node:events';
import { createInterface } from 'node:readline';
import fs from 'node:fs';
import path from 'node:path';
import { BUSYBOX_STATIC, pinned } from '../../support/pinned.ts';

const here = import.meta.dirname;
// The kernel package (Debian linux-image, GPL-2.0-only: a test input), from the snapshot archive. Only this script needs it: it downloads it with the script of the CTest fixtures.
const KERNEL_URL = 'https://snapshot.debian.org/archive/debian/20260228T083928Z/pool/main/l/linux/linux-image-6.18.15%2Bdeb14-cloud-arm64-unsigned_6.18.15-1_arm64.deb';
const KERNEL_SHA256 = '806e768e74ea0331be28edbb4403c304af5a6ca9210cd1b8f838efa35595a36a';
const KERNEL = 'linux-image-6.18.15-cloud-arm64_6.18.15-1_arm64.deb', KERNEL_IMAGE = './boot/vmlinuz-6.18.15+deb14-cloud-arm64';
// The programs whose peer the layer does not play itself (datagrams between the processes of a run): the kernel records them with their own child
// as the peer, and packages/linux/test/resolve.test.ts runs them on the layer with a peer outside the run. packages/linux/test/integration/linux.test.ts does not run them.
// sigoutside sends its subject signals from a process outside the pid namespace of the subject (it reads /proc of the machine for that): packages/linux/test/send_signal.test.ts runs the subject alone on the layer, with the host as the sender.
// optsweep records even protocols that the layer refuses. The option tests use its kernel matrix.
const outsidePrograms = ['datagram', 'sigoutside', 'optsweep'];
// Built from the source of another program: CMakeLists.txt says how.
const variants = ['auxv_dyn', 'mainattr_static'];
// Every C and C++ file of this directory is a program, but the outside ones and cxxplug, the library that cxx loads with dlopen.
export const programs = [...fs.readdirSync(here).filter((f) => /\.(c|cpp)$/.test(f)).map((f) => f.replace(/\.(c|cpp)$/, ''))
  .filter((name) => name !== 'cxxplug' && !outsidePrograms.includes(name)), ...variants].sort();
const allPrograms = [...programs, ...outsidePrograms];
// KERNEL names the one kernel that every recorded file comes from. A recording of some programs on another kernel would leave a mixed set that looks uniform.
function refuseMixedKernels(kernel: string, everyProgram: boolean, recorded: string | null) {
  if (!everyProgram && recorded !== null && recorded !== kernel) throw new Error(`this machine runs ${kernel}, the recorded files come from ${recorded}: record every program again, or none`);
}
// The machine that records runs the host's own CPU under a hypervisor: hvf on macOS, KVM on Linux. Never tcg, whose emulated CPU would answer for a
// real one. The ID registers (idreg.txt) are the CPU's, so they come from Apple silicon only, and another host records the other programs.
export function qemuMachine(selected: string[]): string[] {
  if (process.arch === 'arm64' && process.platform === 'darwin') return ['-machine', 'virt', '-accel', 'hvf', '-cpu', 'max'];
  if (process.arch === 'arm64' && process.platform === 'linux') {
    if (selected.includes('idreg')) throw new Error('idreg records the ID registers of Apple silicon: name the programs to record without it');
    return ['-machine', 'virt', '-accel', 'kvm', '-cpu', 'host'];
  }
  throw new Error('the kernel recordings come from an AArch64 host under hvf or KVM: this host is not one');
}
export const expectedFile = (name: string) => path.join(here, 'expected', `${name}.txt`);

const repo = path.join(here, '..', '..', '..');
// Builds the named programs with the clang and lld that come with Emscripten.
export function build(names: string[], outDir: string): void {
  const bin = process.env.ARMUSER_LLVM_BIN ?? execFileSync('em-config', ['LLVM_ROOT'], { encoding: 'utf8' }).trim();
  execFileSync('ctest', ['--build-and-test', here, outDir, '--build-generator', 'Unix Makefiles', '--build-options',
    `-DLLVM_BIN=${bin}`, `-DEXT=${path.join(repo, 'build', 'ext')}`, `-DNAMES=${names.join(',')}`], { stdio: 'inherit' });
}

// Makes the directory tree a program sees as "/": a few files, a directory, symbolic links, an empty directory to write in, and the programs.
export function makeRoot(root: string, buildDir: string, program = ''): void {
  execFileSync('cmake', [`-DROOT=${root}`, `-DBUILD=${buildDir}`, `-DPROGRAM=${program}`, `-DEXT=${path.join(repo, 'build', 'ext')}`, `-DPROGRAMS=${programs.join(',')}`, '-P', path.join(here, 'root.cmake')]);
}

// The nodes of /dev that the program dev finds in its root: the device numbers of Linux (Documentation/admin-guide/devices.txt).
const DEVICES = [['null', 1, 3], ['zero', 1, 5], ['full', 1, 7], ['random', 1, 8], ['urandom', 1, 9], ['tty', 5, 0], ['ptmx', 5, 2]];

function bootArgs(workDir: string, disk: string, machine: string[], { memory = '512', cpus = 1 } = {}): string[] {
  execFileSync('cmake', [`-DFILE=${path.join(repo, 'build', 'ext', KERNEL)}`, `-DURL=${KERNEL_URL}`, `-DSHA256=${KERNEL_SHA256}`, '-P', path.join(repo, 'cmake', 'fetch.cmake')], { stdio: 'inherit' });
  // A Debian package is an ar archive whose data.tar.xz holds the files; bsdtar reads both.
  const image = execFileSync('bsdtar', ['-xOf', pinned(KERNEL), 'data.tar.xz'], { maxBuffer: 1 << 28 });
  execFileSync('bsdtar', ['-xf', '-', '-C', workDir, '-s', ',.*/,boot/,', KERNEL_IMAGE], { input: image });
  // Every file of the RAM disk belongs to root, whoever builds it.
  const cpio = path.join(workDir, 'disk.cpio');
  execFileSync('bsdtar', ['--format', 'newc', '--uid', '0', '--gid', '0', '-cf', cpio, '-C', disk, '.']);
  return [...machine, '-smp', String(cpus), '-m', memory, '-nographic', '-no-reboot', '-nic', 'none',
    '-kernel', path.join(workDir, 'boot', path.basename(KERNEL_IMAGE)), '-initrd', cpio, '-append', 'console=ttyAMA0 quiet panic=-1'];
}

// The RAM disk supplies /init, which must power off the machine after writing its results to the console.
export function boot(workDir: string, disk: string, machine: string[], { timeout = 300000, ...options }: { memory?: string; cpus?: number; timeout?: number } = {}): string {
  const args = bootArgs(workDir, disk, machine, options);
  const log = path.join(workDir, 'console.log');
  const fd = fs.openSync(log, 'w');
  const r = spawnSync('qemu-system-aarch64', args,
    { stdio: ['ignore', fd, 'pipe'], maxBuffer: 1 << 26, timeout, killSignal: 'SIGKILL' });
  fs.closeSync(fd);
  if (r.status !== 0) throw new Error(`qemu-system-aarch64 failed: ${r.error ?? r.stderr}`);
  return fs.readFileSync(log, 'latin1').replace(/\r/g, '');
}

async function record(workDir: string, selected: string[]): Promise<void> {
  const buildDir = path.join(workDir, 'build'), disk = path.join(workDir, 'disk');
  build(allPrograms, buildDir);
  fs.rmSync(disk, { recursive: true, force: true });
  makeRoot(path.join(disk, 'w'), buildDir);
  for (const name of outsidePrograms) fs.copyFileSync(path.join(buildDir, name), path.join(disk, 'w', 'bin', name));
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
  if [ "$p" = jobshell ]; then
    $b cp /bin/busybox /r/bin/busybox
    $b ln -s busybox /r/bin/cat
  fi
  case $p in dev|pty|ptyline|ptysession|jobpty|jobshell)
    $b mkdir -m 755 /r/dev
    $b mkdir /r/dev/pts
    $b mount -t devpts -o mode=0620 devpts /r/dev/pts
${DEVICES.map(([n, major, minor]) => `    $b mknod -m 666 /r/dev/${n} c ${major} ${minor}`).join('\n')}
    $b ln -s /proc/self/fd /r/dev/fd
    $b ln -s /proc/self/fd/0 /r/dev/stdin
    $b ln -s /proc/self/fd/1 /r/dev/stdout
    $b ln -s /proc/self/fd/2 /r/dev/stderr
    ;;
  esac
  case $p in caps|dev|exclusive|gaps|lock|layout|mainattr_static|lowedge|memfd|shared|sharedfile|shm|smaps|streamrecv|procfs|procnet|proctree|sigoutside|jobrun|jobread|jobkill|jobthreads|joboverlap|pty|ptyline|ptysession|jobpty|jobshell)
    $b mkdir -m 555 /r/proc
    $b mount -t proc proc /r/proc
    ;;
  esac
  if [ "$p" = procfs ] || [ "$p" = proctree ] || [ "$p" = rofs ]; then
    $b mkdir -m 555 /r/sys
    $b mount -t sysfs -o ro sysfs /r/sys
  fi
  if [ "$p" = rofs ]; then
    $b mount -o bind /r/dir /r/dir
    $b mount -o remount,bind,ro /r/dir /r/dir
  fi
  $b env -i $b chroot /r /bin/$p > /out 2>&1
  echo "exit $?" >> /out
  if [ "$p" = rofs ]; then $b umount /r/dir; fi
  if [ -d /r/proc ]; then $b umount /r/proc; fi
  if [ -d /r/sys ]; then $b umount /r/sys; fi
  case $p in dev|pty|ptyline|ptysession|jobpty|jobshell) $b umount /r/dev/pts ;; esac
  $b rm -rf /r
  echo "BEGIN $p"
  $b base64 /out
  echo "END $p"
done
echo "KERNEL $($b uname -srm)"
# Poweroff can discard serial output until the host acknowledges the final line.
read -r ack && [ "$ack" = received ] || exit 1
$b poweroff -f
`, { mode: 0o755 });
  const guest = spawn('qemu-system-aarch64', bootArgs(workDir, disk, qemuMachine(selected)),
    { stdio: ['pipe', 'pipe', 'inherit'], timeout: 300000, killSignal: 'SIGKILL' });
  const lines: string[] = [];
  const consoleLines = createInterface({ input: guest.stdout, crlfDelay: Infinity });
  let kernel: string | undefined;
  consoleLines.on('line', (line) => {
    lines.push(line);
    const marker = /^KERNEL (Linux \S+ aarch64)$/.exec(line);
    if (marker && !kernel) {
      kernel = marker[1];
      guest.stdin.end('received\n');
    }
  });
  const [status, signal] = await once(guest, 'close');
  if (status !== 0) throw new Error(`qemu-system-aarch64 failed: ${signal ?? status}`);
  const console_ = lines.join('\n');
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
  if (!process.argv[2]) {
    process.stderr.write('usage: pnpm record:linux WORKDIR [PROGRAM...]\n');
    process.exit(64);
  }
  const selected = process.argv.slice(3);
  const unknown = selected.filter((name) => !allPrograms.includes(name));
  if (unknown.length) throw new Error(`not a program: ${unknown.join(' ')}`);
  if (new Set(selected).size !== selected.length) throw new Error('duplicate program in recording selection');
  await record(path.resolve(process.argv[2]), selected.length ? selected : allPrograms);
}
