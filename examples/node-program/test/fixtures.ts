/// <reference lib="dom" />
import { once } from 'node:events';
import fs from 'node:fs';
import type { AddressInfo } from 'node:net';
import path from 'node:path';
import { expect } from 'vitest';
import { drive, run, start, type DriveHooks, type FirstTouch, type Host } from '@armuser/linux';
import { nodeHost } from '@armuser/linux/host-node';
import { childRunner, type RunChild } from '../../../tests/support/child.ts';
import { PEER, RESOLVER, startDns } from '../../../tests/support/dns.ts';
import { linuxModuleTest as base } from '../../../tests/support/fixtures.ts';
import { ending } from '../../../tests/support/hosts.ts';
import { capitalsServer, close } from '../../../tests/support/net.ts';
import { BUSYBOX_STATIC, LIBGCC, LIBSTDCXX, MUSL, RUBY_PACKAGES, pinned } from '../../../tests/support/pinned.ts';
import { armuser as runCommand, commandPath } from './command.ts';
import { installDebian, linkApplets, unpackApks, writeFixtures } from './roots.ts';
import { ENV as RUBY_ENV, MiB, SERVER_RB, fetchGuest, measureRuby } from './ruby.ts';

const DEBIAN = [
  'debian-libc6-2.41-12_deb13u5.deb', 'debian-libgcc-s1-14.2.0-19.deb', 'debian-coreutils-9.7-3.deb', 'debian-grep-3.11-4_b1.deb',
  'debian-sed-4.9-2_deb13u1.deb', 'debian-busybox-1_1.37.0-6_b9.deb', 'debian-dash-0.5.12-12.deb', 'debian-libacl1-2.3.2-2_b1.deb',
  'debian-libattr1-1_2.5.2-3.deb', 'debian-libselinux1-3.8.1-1.deb', 'debian-libgmp10-2_6.3.0_dfsg-3.deb', 'debian-libpcre2-8-0-10.46-1_deb13u3.deb',
  'debian-libcap2-1_2.75-10_deb13u1_b3.deb', 'debian-xz-utils-5.8.1-1_deb13u2.deb', 'debian-liblzma5-5.8.1-1_deb13u2.deb', 'debian-gawk-1_5.2.1-2_b2.deb',
  'debian-libsigsegv2-2.14-1_b2.deb', 'debian-libmpfr6-4.2.2-1.deb', 'debian-libreadline8t64-8.2-6.deb', 'debian-libtinfo6-6.5_20250216-2.deb',
  'debian-libssl3t64-3.5.9-1_deb13u1.deb', 'debian-zlib1g-1_1.3.dfsg_really1.3.1-1_deb13u1.deb', 'debian-libzstd1-1.5.7_dfsg-1.deb',
  'debian-diffutils-1_3.10-4.deb', 'debian-findutils-4.10.0-3.deb', 'debian-tar-1.35_dfsg-3.1.deb', 'debian-gzip-1.13-1_deb13u1.deb',
  'debian-libcrypt1-4.4.38-1.deb', 'debian-perl-base-5.40.1-6_deb13u1.deb',
];

const PACKAGES = [
  'alpine-busybox-1.37.0-r32.apk', MUSL, 'alpine-xz-5.8.5-r0.apk', 'alpine-xz-libs-5.8.5-r0.apk', LIBGCC,
  LIBSTDCXX, 'alpine-perl-5.42.3-r0.apk', 'alpine-libbz2-1.0.8-r6.apk', 'alpine-zlib-1.4-r0.apk', 'alpine-python3-3.14.11-r0.apk',
  'alpine-libssl3-3.5.10-r0.apk', 'alpine-libcrypto3-3.5.10-r0.apk', 'alpine-libexpat-2.11.0-r0.apk', 'alpine-libffi-3.8.2-r0.apk',
  'alpine-mpdecimal-4.0.1-r0.apk', 'alpine-libncursesw-6.6_p20260516-r0.apk', 'alpine-ncurses-terminfo-base-6.6_p20260516-r0.apk',
  'alpine-libpanelw-6.6_p20260516-r0.apk', 'alpine-readline-8.3.3-r1.apk', 'alpine-sqlite-libs-3.53.4-r0.apk', 'alpine-ruby-3.4.13-r0.apk',
  'alpine-busybox-binsh-1.37.0-r32.apk', 'alpine-gmp-6.3.0-r4.apk', 'alpine-ruby-libs-3.4.13-r0.apk', 'alpine-yaml-0.2.5-r2.apk',
  'alpine-libucontext-1.5.1-r0.apk', 'alpine-lua5.4-5.4.8-r0.apk', 'alpine-lua5.4-libs-5.4.8-r0.apk', 'alpine-nodejs-24.22.3-r0.apk',
  'alpine-ada-libs-4.0.0-r0.apk', 'alpine-brotli-libs-1.2.1-r0.apk', 'alpine-c-ares-1.34.9-r0.apk', 'alpine-icu-libs-78.1-r0.apk',
  'alpine-icu-data-en-78.1-r0.apk', 'alpine-nghttp2-libs-1.70.0-r0.apk', 'alpine-simdjson-4.2.4-r0.apk', 'alpine-simdutf-9.0.0-r0.apk',
  'alpine-zstd-libs-1.6.0-r1.apk', 'alpine-php85-8.5.13-r0.apk', 'alpine-php85-common-8.5.13-r0.apk', 'alpine-argon2-libs-20190702-r5.apk',
  'alpine-libedit-20260508.3.1-r1.apk', 'alpine-pcre2-10.49-r0.apk', 'alpine-libxml2-2.13.9-r5.apk', 'alpine-sqlite-3.53.4-r0.apk', 'alpine-git-2.54.1-r0.apk',
  'alpine-libcurl-8.23.0-r0.apk', 'alpine-ca-certificates-bundle-20261020-r0.apk', 'alpine-libidn2-2.3.8-r0.apk', 'alpine-libunistring-1.4.2-r0.apk',
  'alpine-libpsl-0.21.5-r3.apk',
];
export type Runtime = 'lua' | 'perl' | 'python' | 'ruby' | 'php' | 'node' | 'sqlite' | 'git';
const MEMORY: Record<Runtime, number> = { lua: 64, perl: 128, python: 256, ruby: 256, php: 128, node: 1536, sqlite: 64, git: 128 };
const BINARY: Record<Runtime, string> = { lua: 'lua5.4', perl: 'perl', python: 'python3', ruby: 'ruby', php: 'php', node: 'node', sqlite: 'sqlite3', git: 'git' };
const ENV = ['PATH=/usr/bin:/bin', 'HOME=/root', 'TMPDIR=/tmp', 'USER=root'];

async function rubyRoot(rubyApks: string[], tempDir: string, runChild: RunChild) {
  const root = path.join(tempDir, 'root');
  for (const d of ['tmp', 'etc', 'work']) fs.mkdirSync(path.join(root, d), { recursive: true });
  await unpackApks(rubyApks, root, runChild);
  fs.writeFileSync(path.join(root, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\n`);
  const elf = fs.readFileSync(path.join(root, 'usr', 'bin', 'ruby'));
  const script = (name: string, source: string) => fs.writeFileSync(path.join(root, 'work', name), source);
  return { root, elf, script };
}

export const programTest = base
  .extend('commandPath', { scope: 'worker' }, commandPath)
  .extend('armuser', ({ commandPath, runChild }) => runCommand.bind(undefined, runChild, commandPath))
  .extend('staticApk', { scope: 'worker' }, () => pinned(BUSYBOX_STATIC))
  .extend('staticBusybox', async ({ staticApk, tempDir, runChild }) => {
    await runChild('tar', ['-xzf', staticApk, '-C', tempDir, 'bin/busybox.static']);
    return path.join(tempDir, 'bin', 'busybox.static');
  })
  .extend('busyboxRoot', ({ tempDir, staticBusybox }) => {
    const root = path.join(tempDir, 'root');
    writeFixtures(root);
    const busybox = path.join(root, 'bin', 'busybox');
    fs.mkdirSync(path.dirname(busybox));
    fs.copyFileSync(staticBusybox, busybox);
    fs.chmodSync(busybox, 0o755);
    linkApplets(root, ['seq', 'sh', 'sort', 'head']);
    return { root, busybox };
  })
  .extend('dynamicApks', { scope: 'worker' }, () => ['alpine-busybox-1.37.0-r32.apk', MUSL, 'alpine-xz-5.8.5-r0.apk', 'alpine-xz-libs-5.8.5-r0.apk'].map(pinned))
  .extend('dynamicRoot', async ({ dynamicApks, tempDir, runChild }) => {
    const root = path.join(tempDir, 'root');
    writeFixtures(root);
    await unpackApks(dynamicApks, root, runChild);
    linkApplets(root, ['sh', 'seq', 'sort', 'head', 'hexdump', 'sha256sum']);
    return { root, busybox: path.join(root, 'bin', 'busybox') };
  })
  .extend('firstTouch', async ({ loaded: linux, staticBusybox, signal }) => {
    let touched: FirstTouch | null = null;
    const out: Buffer[] = [];
    using host = nodeHost({ stdin: new Uint8Array(0), stdout: (chunk) => { out.push(Buffer.from(chunk)); }, stderr: () => {} });
    const outcome = await run({ ...linux, elf: fs.readFileSync(staticBusybox), signal, host, firstTouchFrames: 8,
      argv: ['busybox', 'sh', '-c', 'echo hello; (echo sub); echo $((6 * 7))'], ended: (session) => { touched = session.firstTouch(); } });
    return { outcome, stdout: Buffer.concat(out).toString(), touched: touched as FirstTouch | null };
  })
  .extend('debianArchives', { scope: 'worker' }, () => {
    const archives = fs.readdirSync(new URL('../../../build/ext/', import.meta.url)).filter(name => /^debian-.*\.deb$/.test(name));
    const unexpected = archives.filter(name => !DEBIAN.includes(name));
    if (!archives.length || unexpected.length) throw new Error(`Unexpected Debian archives: ${unexpected.join(', ') || 'none found'}`);
    return DEBIAN.map(pinned);
  })
  .extend('glibcRoot', async ({ debianArchives, tempDir, runChild }) => {
    const root = path.join(tempDir, 'root');
    writeFixtures(root);
    await installDebian(debianArchives, root, runChild);
    return root;
  })
  .extend('glibc', ({ glibcRoot: root, armuser }) => (name: string, args: string[]) =>
    armuser(root, ['--argv0', `/usr/bin/${name}`, path.join(root, 'usr', 'bin', name), ...args]))
  .extend('dash', ({ glibc }) => (script: string) => glibc('dash', ['-c', script]))
  .extend('runtimeApks', { scope: 'worker' }, () => PACKAGES.map(pinned))
  .extend('runtime', async ({ runtimeApks, tempDir, runChild, armuser }) => {
    const root = path.join(tempDir, 'root');
    for (const d of ['tmp', 'dev', 'etc', 'work', 'root', 'bin']) fs.mkdirSync(path.join(root, d), { recursive: true });
    await unpackApks(runtimeApks, root, runChild);
    linkApplets(root, ['sh', 'cat', 'echo', 'ls', 'rm', 'mkdir', 'sleep', 'env', 'tr', 'sort', 'head', 'wc', 'true', 'false', 'grep', 'sed', 'cp', 'mv', 'test', 'printf']);
    fs.writeFileSync(path.join(root, 'etc', 'passwd'), 'root:x:0:0:root:/root:/bin/sh\n');
    fs.writeFileSync(path.join(root, 'etc', 'group'), 'root:x:0:\n');
    fs.writeFileSync(path.join(root, 'etc', 'hosts'), '127.0.0.1 localhost\n::1 localhost\n');
    const guest = (runtime: Runtime, args: string[], { input = '', env = ENV, timeout = 28000 }: { input?: string; env?: string[]; timeout?: number } = {}): ReturnType<typeof armuser> =>
      armuser(root, ['--argv0', `/usr/bin/${BINARY[runtime]}`, ...env.flatMap((e) => ['--env', e]), '--memory', `${MEMORY[runtime]}M`, path.join(root, 'usr', 'bin', BINARY[runtime]), ...args], { input, timeout });
    const scratch = (name: string): string => {
      fs.mkdirSync(path.join(root, 'work', name), { recursive: true });
      return `/work/${name}`;
    };

    return { root, guest, scratch };
  })
  .extend('database', async ({ runtime: { root, scratch, guest } }) => {
    const dir = scratch('sqlite-creates');
    const sql = "create table t(a integer primary key, b text, c real);\ninsert into t(b, c) values ('x', 1.5), ('y', 2.5), ('z', 3.25);\n"
      + 'select count(*), sum(c), group_concat(b) from t;\nselect b from t where c > 2 order by c desc;\n';
    const result = await guest('sqlite', [`${dir}/t.db`], { input: sql });
    return { dir: path.join(root, dir), result };
  })
  .extend('repository', async ({ runtime: { guest, root, scratch } }) => {
    const dir = scratch('git');
    const env = [...ENV, 'GIT_CONFIG_NOSYSTEM=1', 'GIT_AUTHOR_NAME=A U Thor', 'GIT_AUTHOR_EMAIL=author@example.com', 'GIT_COMMITTER_NAME=A U Thor', 'GIT_COMMITTER_EMAIL=author@example.com',
      'GIT_AUTHOR_DATE=1000000000 +0000', 'GIT_COMMITTER_DATE=1000000000 +0000'];
    const git = async (...args: string[]): Promise<string> => {
      const result = await guest('git', ['-C', `${dir}/repo`, '-c', 'init.defaultBranch=main', ...args], { env });
      expect({ ...result, stderr: result.stderr.replace(/^hint:.*\n/gm, '') }).toEqual({ status: 0, stdout: result.stdout, stderr: '' });
      return result.stdout;
    };
    fs.mkdirSync(path.join(root, dir, 'repo'));
    await git('init');
    fs.writeFileSync(path.join(root, dir, 'repo', 'hello.txt'), 'hello\n');
    await git('add', 'hello.txt');
    await git('commit', '-m', 'first');
    return { git, file: path.join(root, dir, 'repo', 'hello.txt') };
  })
  .extend('capitalsPort', async ({ onTestFinished }) => {
    const server = capitalsServer();
    const ready = once(server, 'listening');
    server.listen(0, '127.0.0.1');
    await ready;
    onTestFinished(() => close(server));
    return (server.address() as AddressInfo).port;
  })
  .extend('routes', async ({ capitalsPort, onTestFinished }) => {
    const dns = await startDns();
    onTestFinished(dns.stop);
    const to = (port: number) => ({ host: '127.0.0.1', port });
    return { udp: [{ address: RESOLVER, port: 53, to: to(dns.udpPort) }], tcp: [{ address: RESOLVER, port: 53, to: to(dns.tcpPort) }, { address: PEER, port: 7004, to: to(capitalsPort) }] };
  })
  .extend('resolveGuest', ({ routes, loaded: linux, signal }) => async (elf: Uint8Array, argv: string[], root: string) => {
    const out: Buffer[] = [];
    const sink = (chunk: Uint8Array) => { out.push(Buffer.from(chunk)); };
    using host = nodeHost({ ...routes, root, stdin: new Uint8Array(0), stdout: sink, stderr: sink });
    const outcome = await run({ ...linux, elf, argv, memoryBytes: 128 * 2 ** 20, host, signal });
    return Buffer.concat(out).toString('latin1') + ending(outcome);
  })
  .extend('nslookup', async ({ tempDir, staticBusybox, resolveGuest }) => {
    const root = path.join(tempDir, 'busybox');
    fs.mkdirSync(path.join(root, 'etc'), { recursive: true });
    fs.writeFileSync(path.join(root, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\n`);
    return resolveGuest(fs.readFileSync(staticBusybox), ['nslookup', 'db.example.test'], root);
  })
  .extend('debianBusybox', async ({ debianArchives, tempDir, runChild }) => {
    const glibc = path.join(tempDir, 'glibc');
    fs.mkdirSync(path.join(glibc, 'etc'), { recursive: true });
    await installDebian(debianArchives, glibc, runChild);
    fs.writeFileSync(path.join(glibc, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\n`);
    return { glibc, elf: fs.readFileSync(path.join(glibc, 'usr', 'bin', 'busybox')) };
  })
  .extend('rubyApks', { scope: 'worker' }, () => RUBY_PACKAGES.map(pinned))
  .extend('ruby', ({ rubyApks, tempDir, runChild }) => rubyRoot(rubyApks, tempDir, runChild))
  .extend('rubyCommand', ({ ruby: { elf }, loaded: linux, signal }) => {
    const out: Buffer[] = [];
    const sink = (chunk: Uint8Array) => { out.push(Buffer.from(chunk)); };
    const io = { stdin: new Uint8Array(0), stdout: sink, stderr: sink };
    const runRuby = async (name: string, host: Host & DriveHooks, args: string[] = []) => {
      const outcome = await run({ ...linux, elf, argv: ['/usr/bin/ruby', `/work/${name}`, ...args], env: RUBY_ENV, memoryBytes: 256 * MiB, host, signal });
      return Buffer.concat(out).toString('latin1') + ending(outcome);
    };
    return { io, runRuby };
  })
  .extend('rubyNames', async ({ routes, ruby: { root, script }, rubyCommand: { io, runRuby } }) => {
    script('names.rb', `
require "socket"
puts Addrinfo.getaddrinfo("db.example.test", 7004, nil, :STREAM).map(&:ip_address).sort.inspect
puts Addrinfo.getaddrinfo("many.example.test", 7004, :INET, :STREAM).size
s = TCPSocket.new("four.example.test", 7004)
s.write("hello from ruby\\n")
s.close_write
print s.read
s.close
s = TCPSocket.new("db.example.test", 7004)
s.write("both families\\n")
s.close_write
print s.read
s.close
begin
  TCPSocket.new("nowhere.example.test", 7004)
rescue SocketError => e
  puts e.class
end
`);
    using host = nodeHost({ ...io, root, ...routes });
    return await runRuby('names.rb', host);
  })
  .extend('rubyServer', async ({ ruby: { root, elf, script }, loaded: linux, signal, onTestFinished }) => {
    script('server.rb', SERVER_RB);
    const out: Buffer[] = [];
    const sink = (chunk: Uint8Array) => { out.push(Buffer.from(chunk)); };
    const resources = new AsyncDisposableStack();
    onTestFinished(() => resources.disposeAsync());
    const host = resources.use(nodeHost({ root, stdin: new Uint8Array(0), stdout: sink, stderr: sink }));
    const session = resources.use(await start({ ...linux, elf, argv: ['/usr/bin/ruby', '/work/server.rb'], env: RUBY_ENV, memoryBytes: 256 * MiB, host }));
    const stop = new AbortController();
    const ended = drive(session, { signal: AbortSignal.any([signal, stop.signal]) }).then(result => Buffer.concat(out).toString('latin1') + ending(result));
    resources.defer(async () => {
      stop.abort();
      try { await ended; } catch (error) { if (!(error instanceof Error && error.name === 'AbortError')) throw error; }
    });
    const answer = await fetchGuest(session, 8080, '/hello', 'abc');
    const first = { status: answer.status, type: answer.headers.get('content-type'), body: await answer.text() };
    return { session, ended, first };
  })
  .extend('exitedRuby', async ({ rubyServer }) => {
    await fetchGuest(rubyServer.session, 8080, '/quit');
    await rubyServer.ended;
    return rubyServer;
  })
  .extend('rubyMeasurement', { scope: 'file' }, async ({ rubyApks, loaded: linux, fileTempDir }) => {
    const { root, elf, script } = await rubyRoot(rubyApks, fileTempDir, childRunner());
    script('server.rb', SERVER_RB);
    return measureRuby(root, elf, linux);
  });
