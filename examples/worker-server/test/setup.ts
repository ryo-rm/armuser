// The dynamic Alpine busybox starts the server. The static busybox serves requests and is the executable of the memory measurements.
// Both are in the root that `npm run assets` and `npm run snapshot` prepare for the worker.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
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

export default function setup() {
  const work = path.join(repo, 'build', 'examples', path.basename(example)), root = path.join(work, 'root');
  fs.rmSync(work, { recursive: true, force: true });
  for (const dir of ['bin', 'usr/bin', 'lib', 'srv', 'www', 'tmp']) fs.mkdirSync(path.join(root, dir), { recursive: true });
  execFileSync('tar', ['-xzf', pinned(BUSYBOX_STATIC), '-C', work, 'bin/busybox.static'], { stdio: 'ignore' });
  fs.copyFileSync(path.join(work, 'bin', 'busybox.static'), path.join(root, 'bin', 'busybox'));
  execFileSync('tar', ['-xzf', pinned('alpine-busybox-1.37.0-r32.apk'), '-C', work, 'bin/busybox'], { stdio: 'ignore' });
  fs.copyFileSync(path.join(work, 'bin', 'busybox'), path.join(root, 'usr', 'bin', 'busybox'));
  execFileSync('tar', ['-xzf', pinned(MUSL), '-C', root, 'lib/ld-musl-aarch64.so.1'], { stdio: 'ignore' });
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
  const assets = execFileSync('npm', ['run', 'assets', '--', root], { cwd: example, encoding: 'utf8' });
  if (!/^assets: \d+ files/m.test(assets)) throw new Error(`npm run assets printed: ${assets}`);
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
  const snapshot = execFileSync('npm', ['run', 'snapshot', '--', PORT, '/usr/bin/busybox', 'sh', '-c', boot, 'sh', PORT], { cwd: example, encoding: 'utf8' });
  if (!/^GET \/ from the snapshot: HTTP\/1\.0 200 OK$/m.test(snapshot)) throw new Error(`npm run snapshot printed: ${snapshot}`);
  checkAssetNames();
  checkFailedPreparation(work);
}

// Every upload accepts an asset name made of these characters, whatever the guest calls its file.
function checkAssetNames(): void {
  const names = fs.readdirSync(path.join(example, 'assets'), { recursive: true, encoding: 'utf8' }).filter(name => /[^A-Za-z0-9_./-]/.test(name));
  assert.deepEqual(names, [], 'asset names that an upload may refuse');
}

// A failed rebuild must leave the last deployable directory intact, including the guest's descriptor and its files.
function checkFailedPreparation(work: string): void {
  const cwd = path.join(work, 'rebuild'), assets = path.join(cwd, 'assets');
  fs.mkdirSync(cwd);
  fs.cpSync(path.join(example, 'assets'), assets, { recursive: true });
  const guest = fs.readFileSync(path.join(assets, 'guest.json'), 'utf8');
  const names = fs.readdirSync(assets);
  const oversized = path.join(cwd, 'oversized');
  fs.mkdirSync(oversized);
  fs.writeFileSync(path.join(oversized, 'first'), 'copy this before the oversized file');
  const large = path.join(oversized, 'last');
  fs.closeSync(fs.openSync(large, 'w'));
  fs.truncateSync(large, 25 * 1024 * 1024 + 1);
  const script = path.join(example, 'scripts', 'assets.mjs');
  for (const [args, error] of [
    [[script, path.join(cwd, 'missing')], /ENOENT/],
    [[script, oversized], /last exceeds the Workers asset limit of 25 MiB/],
    [[path.join(example, 'scripts', 'snapshot.mjs'), PORT, '/usr/bin/busybox', 'sh', '-c',
      'set -e; /usr/bin/busybox dd if=/dev/zero of=/www/large bs=1048576 count=26; exec nc -lk -p 8080 -e /srv/respond'], /file-\d+\.bin exceeds the Workers asset limit of 25 MiB/],
  ] as const) {
    const run = spawnSync(process.execPath, args, { cwd, encoding: 'utf8' });
    assert.equal(run.status, 1, run.stderr);
    assert.match(run.stderr, error);
    assert.deepEqual(fs.readdirSync(assets), names);
    assert.equal(fs.readFileSync(path.join(assets, 'guest.json'), 'utf8'), guest);
    assert.ok(fs.statSync(path.join(assets, JSON.parse(guest).snapshot, 'head.bin')).size > 0);
    assert.deepEqual(fs.readdirSync(cwd).sort(), ['assets', 'oversized']);
  }
}
