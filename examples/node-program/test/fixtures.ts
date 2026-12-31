/// <reference lib="dom" />
import { once } from 'node:events';
import fs from 'node:fs';
import type { AddressInfo } from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { expect } from 'vitest';
import { drive, run, start, type DriveHooks, type FirstTouch, type Host } from '@armuser/linux';
import { nodeHost } from '@armuser/linux/host-node';
import { childRunner, type RunChild } from '../../../tests/support/child.ts';
import { PEER, RESOLVER, startDns } from '../../../tests/support/dns.ts';
import { linuxModuleTest as base } from '../../../tests/support/fixtures.ts';
import { ending } from '../../../tests/support/hosts.ts';
import { capitalsServer, close } from '../../../tests/support/net.ts';
import { built, BUSYBOX_STATIC, MUSL, RUBY_PACKAGES, pinned } from '../../../tests/support/pinned.ts';
import { installDebian, linkApplets, unpackApks, writeFixtures } from './roots.ts';
import { ENV as RUBY_ENV, MiB, SERVER_RB, fetchGuest, measureRuby } from './ruby.ts';

function commandPath(): string {
  const manifestUrl = new URL(import.meta.resolve('@armuser/linux/package.json'));
  const manifest = JSON.parse(fs.readFileSync(manifestUrl, 'utf8')) as { bin: { armuser: string } };
  return fileURLToPath(new URL(manifest.bin.armuser, manifestUrl));
}

interface Result { status: number; stdout: string; stderr: string }

/**
 * What `armuser --root ROOT ...words` printed and its exit status. `words` begin with the options or the program, a file of this machine.
 * `input` is the program's standard input. A signal rejects the promise. If the command exceeds its timeout the error includes the deadline.
 */
async function runCommand(runChild: RunChild, command: string, root: string, words: string[], { input = '', timeout }: { input?: string; timeout?: number } = {}): Promise<Result> {
  const { status, signal, timedOut, stdout, stderr } = await runChild(process.execPath, [command, '--root', root, ...words], {
    env: { ARMUSER_MODULE: undefined }, input, timeout, allowFailure: true,
  });
  if (timedOut) throw new Error(`armuser ${words.join(' ')} timed out after ${timeout} ms (${signal})`);
  if (status === null) throw new Error(`armuser ${words.join(' ')} terminated by ${signal}`);
  return { status, stdout, stderr };
}

const archives: string[] = fs.readFileSync(built('packages.txt'), 'utf8').trim().split(/\r?\n/);
const DEBIAN = archives.filter(name => name.endsWith('.deb'));
const PACKAGES = archives.filter(name => name.endsWith('.apk'));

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
  .extend('dynamicApks', { scope: 'worker' }, () => ['alpine-busybox-1.37.0-r35.apk', MUSL, 'alpine-xz-5.8.5-r0.apk', 'alpine-xz-libs-5.8.5-r0.apk'].map(pinned))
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
    const files = fs.readdirSync(new URL('../../../build/ext/', import.meta.url)).filter(name => /^debian-.*\.deb$/.test(name));
    const unexpected = files.filter(name => !DEBIAN.includes(name));
    if (!files.length || unexpected.length) throw new Error(`Unexpected Debian archives: ${unexpected.join(', ') || 'none found'}`);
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
    const guest = (runtime: Runtime, args: string[], { input = '', env = ENV, timeout }: { input?: string; env?: string[]; timeout?: number } = {}): ReturnType<typeof armuser> =>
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
