import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { boot, qemuMachine } from '../e2e/linux/oracle.ts';

const [work, root, revision, suite, input, ...env] = process.argv.slice(2);
const ltp = suite === 'ltp';
const script = ltp ? env.shift() : '';
const programs = ltp ? 'opt/ltp/testcases/bin' : 'rf';
const disk = path.join(work, 'disk');
fs.rmSync(disk, { recursive: true, force: true });
fs.cpSync(root, path.join(disk, 'w'), { recursive: true, verbatimSymlinks: true });
fs.mkdirSync(path.join(disk, 'bin'));
fs.copyFileSync(path.join(root, 'bin/busybox'), path.join(disk, 'bin/busybox'));
// Bind the programs into each fresh root. Copying them per case would write terabytes.
fs.mkdirSync(path.dirname(path.join(disk, programs)), { recursive: true });
fs.renameSync(path.join(disk, 'w', programs), path.join(disk, programs));
fs.mkdirSync(path.join(disk, 'w', programs));

if (ltp) fs.copyFileSync(path.join(import.meta.dirname, 'ltp/completion.txt'), path.join(disk, 'completion.txt'));
else fs.copyFileSync(path.join(import.meta.dirname, 'gvisor/list.awk'), path.join(disk, 'list.awk'));
const gvisorCases = `
for p in /${input}/*_test; do
  name=\${p##*/}
  env -i ${env.join(' ')} "$p" --gtest_list_tests >/list
  awk -f /list.awk /list >/cases
  while read -r test; do
    run "$name:$test" "$p" --gtest_filter="$test"
  done </cases
done`;
const ltpCases = `
while read -r name words; do
  run "$name" /bin/sh -c 'cd /tmp && exec /bin/sh -c "$0" "$@"' '${script}' $words
  if [ "$(cat /proc/sys/kernel/tainted)" != 0 ]; then break; fi
done </cases`;

fs.writeFileSync(path.join(disk, 'init'), `#!/bin/busybox sh
set -e
export PATH=/bin
trap 'echo ABORT; /bin/busybox poweroff -f' EXIT
/bin/busybox --install -s /bin
mkdir -p /proc /dev /r
mount -t devtmpfs dev /dev
mount -t proc proc /proc
echo 1 > /proc/sys/kernel/printk
# LTP checks whether a child dumped core.
${ltp ? '' : 'ulimit -c 0'}
run() {
  id=$1
  shift
  echo "RUN $id"
  mount -t tmpfs root /r
  cp -a /w/. /r/
  mount -o bind /${programs} /r/${programs}
  mount -o remount,bind,ro /r/${programs}
  mount -t proc proc /r/proc
  mount -t devtmpfs dev /r/dev
  mkdir -p /r/dev/shm /r/dev/pts
  mount -t tmpfs -o mode=1777 shm /r/dev/shm
  mount -t devpts devpts /r/dev/pts
  # init has process group zero. Each case needs its own group and a fresh set of TCP ports.
  status=0
  timeout -s KILL ${ltp ? 900 : 120} setsid unshare -n sh -c '
    ifconfig lo 127.0.0.1 up && mount -t sysfs sysfs /r/sys || exit 126
    exec env -i ${env.join(' ')} chroot /r "$@"
  ' sh "$@" </dev/null >/out 2>&1 || status=$?
  if [ "$status" -ge 124 ] || grep -Eq '^unshare:|Test timeouted|Test killed' /out; then
    echo "Aborted $id (exit $status)"
    cat /out
    exit 1
  fi
  verdict=
  if [ "${suite}" = ltp ]; then
    prefix='([^[:space:]:]+:[0-9]+:[[:blank:]]+|^[^[:space:]]+[[:blank:]]+[0-9]+[[:blank:]]+|[^[:space:]]+[[:blank:]]+[0-9]+[[:blank:]]{2,})'
    case "$status" in
      [0-7]|3[2-9]) ;;
      *) echo "Invalid LTP exit $status"; exit 1 ;;
    esac
    if grep -Eq "$prefix(TFAIL|TBROK|TWARN)[[:blank:]]*:" /out; then verdict=fail
    elif grep -Eq "$prefix"TCONF'[[:blank:]]*:' /out; then verdict=skip
    elif [ "$status" = 0 ]; then
      program=\${id%_64}
      marker=$(sed -n "s/^$program //p" /completion.txt)
      if [ -n "$marker" ]; then
        if tail -n 1 /out | grep -Eq "^$program[[:blank:]]+0[[:blank:]]+TINFO[[:blank:]]*:[[:blank:]]+$marker$"; then verdict=pass; fi
      elif grep -Eq "$prefix"TPASS'[[:blank:]]*:' /out; then verdict=pass
      fi
    fi
  else
    pattern=$(echo "$test" | sed 's/[.]/[.]/g')
    if [ "$status" = 1 ] && grep -Eq "^\\[  FAILED  \\] $pattern([ ,]|$)" /out; then verdict=fail
    elif [ "$status" = 0 ]; then
      if grep -Eq "^\\[  SKIPPED \\] $pattern([ ,]|$)" /out; then verdict=skip
      elif [ "$id" = fault_test:FaultTest.InRange ] && [ "$(tail -n 1 /out)" = "[ RUN      ] $test" ]; then verdict=pass
      elif grep -Eq "^\\[       OK \\] $pattern([ ,]|$)" /out; then verdict=pass
      fi
    fi
  fi
  if [ -z "$verdict" ]; then echo "Missing verdict for $id"; cat /out; exit 1; fi
  kill -9 -1
  umount -l /r
  echo "VERDICT $id $verdict"
}
${ltp ? ltpCases : gvisorCases}
echo "RESULT $(uname -srm)"
trap - EXIT
poweroff -f
`, { mode: 0o755 });

const cases = ltp ? fs.readFileSync(input, 'utf8').trim().split('\n') : [];
const names = cases.map((line) => line.split(/\s+/)[0]);
if (ltp && (!names[0] || new Set(names).size !== names.length)) throw new Error('empty or duplicate LTP cases');
const lines: string[] = [];
let kernel: string | undefined;
do {
  // Resume on a clean machine when an LTP case taints the kernel.
  if (ltp) fs.writeFileSync(path.join(disk, 'cases'), cases.slice(lines.length).join('\n') + '\n');
  const output = boot(work, disk, qemuMachine([]), { memory: ltp ? '8192' : '4096', cpus: 4, timeout: 6 * 3600_000 });
  kernel = /^RESULT (Linux \S+ aarch64)$/m.exec(output)?.[1];
  const results = [...output.matchAll(/^VERDICT ([\w:./]+) (pass|skip|fail)$/gm)];
  if (!kernel || !results.length || /^(ABORT|KILLED)\b/m.test(output)) throw new Error(`incomplete recording:\n${output.slice(-1000)}`);
  for (const [, name, verdict] of results) {
    if (ltp && name !== names[lines.length]) throw new Error(`unexpected case: ${name}`);
    lines.push(`${name} ${verdict}`);
  }
} while (lines.length < cases.length);
lines.sort();
if (!ltp) {
  const listed = lines.map((line) => line.split(' ')[0].replace(':', ' ')).sort();
  const hash = createHash('sha256').update(listed.join('\n')).digest('hex');
  if (hash !== 'fdfd9b1bc0f0347fc0318ed5fe15458755e04ddc1f6acad039ee78bcfb250ec6') throw new Error(`unexpected case set: ${listed.length} ${hash}`);
}
fs.writeFileSync(path.join(import.meta.dirname, suite, 'kernel.txt'), `# ${revision} on ${kernel}\n${lines.join('\n')}\n`);
