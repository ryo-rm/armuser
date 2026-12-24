// The dynamic Alpine busybox starts the server. The static busybox serves requests and is the executable of the memory measurements.
// Both are in the root that `npm run assets` and `npm run snapshot` prepare for the worker.
import { childRunner } from '../../../tests/support/child.ts';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { UNUSUAL_NAMES } from './names.ts';
import { BUSYBOX_STATIC, MUSL, pinned } from '../../../tests/support/pinned.ts';

const example = fileURLToPath(new URL('..', import.meta.url));
const repo = path.resolve(example, '..', '..');
const PORT = '8080';
// A file whose name holds the characters that end the path of a URL: its asset is still the file.
const ODD_NAME = 'odd#name?.html';
// busybox nc runs the script for each connection, with the request on its standard input and its standard output as the response.
const RESPOND = `#!/bin/sh
read -r method target version
while read -r line; do [ \${#line} -le 1 ] && break; done
[ "$target" = / ] && target=/index.html
case "$target" in
  /odd) printf 'HTTP/1.0 200 OK\\r\\n\\r\\n'; cat '/www/${ODD_NAME}';;
  /each) printf 'HTTP/1.0 200 OK\\r\\n\\r\\n'; for f in /www/*; do printf '%s=%s' "\${f#/www/}" "$(cat "$f")"; echo; done;;
  /boot-fd) printf 'HTTP/1.0 200 OK\\r\\n\\r\\n'; cat <&8;;
  /count) n=$(cat /tmp/count 2>/dev/null || echo 0); n=$((n + 1)); echo $n > /tmp/count; printf 'HTTP/1.0 200 OK\\r\\n\\r\\ncount %d\\n' $n;;
  /seq) printf 'HTTP/1.0 200 OK\\r\\n\\r\\n'; exec seq 1 3000;;
  *) if [ -f "/www$target" ]; then printf 'HTTP/1.0 200 OK\\r\\nContent-Type: text/html\\r\\n\\r\\n'; cat "/www$target"; else printf 'HTTP/1.0 404 Not Found\\r\\n\\r\\n'; fi;;
esac
`;

export default async function setup() {
  const runChild = childRunner();
  const work = path.join(repo, 'build', 'examples', path.basename(example)), root = path.join(work, 'root');
  fs.rmSync(path.join(example, 'assets'), { recursive: true, force: true });
  fs.rmSync(work, { recursive: true, force: true });
  for (const dir of ['bin', 'usr/bin', 'lib', 'srv', 'www', 'tmp']) fs.mkdirSync(path.join(root, dir), { recursive: true });
  await runChild('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', work, 'bin/busybox.static']);
  fs.copyFileSync(path.join(work, 'bin', 'busybox.static'), path.join(root, 'bin', 'busybox'));
  await runChild('tar', ['-xzf', pinned('alpine-busybox-1.37.0-r35.apk'), '-C', work, 'bin/busybox']);
  fs.copyFileSync(path.join(work, 'bin', 'busybox'), path.join(root, 'usr', 'bin', 'busybox'));
  await runChild('tar', ['-xzf', pinned(MUSL), '-C', root, 'lib/ld-musl-aarch64.so.1']);
  // Exercise an interpreter reached through a guest symlink, as in a root whose libraries are in /usr.
  fs.renameSync(path.join(root, 'lib', 'ld-musl-aarch64.so.1'), path.join(root, 'lib', 'libc.so'));
  fs.symlinkSync('libc.so', path.join(root, 'lib', 'ld-musl-aarch64.so.1'));
  for (const applet of ['cat', 'nc', 'seq', 'sh']) fs.symlinkSync('busybox', path.join(root, 'bin', applet));
  fs.writeFileSync(path.join(root, 'srv', 'respond'), RESPOND, { mode: 0o755 });
  fs.writeFileSync(path.join(root, 'www', 'index.html'), '<h1>served by a shell script</h1>\n');
  fs.writeFileSync(path.join(root, 'www', ODD_NAME), '<p>odd name</p>\n');
  for (const [name, content] of Object.entries(UNUSUAL_NAMES)) fs.writeFileSync(path.join(root, 'www', name), content);
  fs.writeFileSync(path.join(root, 'www', 'changed'), 'before boot\n');
  fs.writeFileSync(path.join(root, 'www', 'original'), 'moved at boot\n');
  fs.writeFileSync(path.join(root, 'www', 'obsolete'), 'removed at boot\n');
  await runChild('npm', ['run', 'assets', '--', root], { cwd: example });
  // This server prepares its files before it listens and keeps one open at the second line.
  const boot = `set -e
echo 'created at boot' > /www/created
echo 'after boot' > /www/changed
/bin/busybox mv /www/original /www/moved
/bin/busybox rm /www/obsolete
printf 'first line\\nsecond line\\n' > /tmp/input
exec 8< /tmp/input
read -r first <&8
exec nc -lk -p "$1" -e /srv/respond`;
  await runChild('npm', ['run', 'snapshot', '--', PORT, '/usr/bin/busybox', 'sh', '-c', boot, 'sh', PORT], { cwd: example });
}
