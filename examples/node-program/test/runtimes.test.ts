// Language runtimes: Alpine's Lua, Perl, Python, Ruby, PHP, Node, SQLite and git (musl, dynamically linked) run small programs on the layer. A program checks
// its own results and prints "ok" when every check holds, so the expected output is defined by the program and not by a recording. The host serves
// /dev/null and /dev/urandom, which the root does not hold.
import { createHash } from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { LIBGCC, LIBSTDCXX, MUSL } from '../../../tests/support/pinned.ts';
import { armuser, type Result } from './command.ts';
import { linkApplets, unpackApk, workDir } from './roots.ts';

// The packages of the runtimes and of the libraries they link.
const PACKAGES = [
  'alpine-busybox-1.37.0-r32.apk', MUSL, 'alpine-xz-5.8.5-r0.apk', 'alpine-xz-libs-5.8.5-r0.apk', LIBGCC,
  LIBSTDCXX, 'alpine-perl-5.42.3-r0.apk', 'alpine-libbz2-1.0.8-r6.apk', 'alpine-zlib-1.4-r0.apk', 'alpine-python3-3.14.10-r2.apk',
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
type Runtime = 'lua' | 'perl' | 'python' | 'ruby' | 'php' | 'node' | 'sqlite' | 'git';
// How much guest memory a runtime needs, in MiB: the default of the command is 64.
const MEMORY: Record<Runtime, number> = { lua: 64, perl: 128, python: 256, ruby: 256, php: 128, node: 1536, sqlite: 64, git: 128 };
const EXTENSION: Record<string, string> = { lua: 'lua', perl: 'pl', python: 'py', ruby: 'rb', php: 'php', node: 'js' };
const BINARY: Record<Runtime, string> = { lua: 'lua5.4', perl: 'perl', python: 'python3', ruby: 'ruby', php: 'php', node: 'node', sqlite: 'sqlite3', git: 'git' };
// The limit of the three Python programs that import many modules or serve and fetch: 4 to 7 s of CPU each on a machine with free processors (30 to 45 s of the clock with a load of 145).
const SLOW = 90000;
const ENV = ['PATH=/usr/bin:/bin', 'HOME=/root', 'TMPDIR=/tmp', 'USER=root'];

describe('language runtimes', () => {
  let work: string, root: string;

  beforeAll(() => {
    work = workDir('runtimes');
    root = path.join(work, 'root');
    for (const d of ['tmp', 'dev', 'etc', 'work', 'root', 'bin']) fs.mkdirSync(path.join(root, d), { recursive: true });
    for (const name of PACKAGES) unpackApk(name, root);
    linkApplets(root, ['sh', 'cat', 'echo', 'ls', 'rm', 'mkdir', 'sleep', 'env', 'tr', 'sort', 'head', 'wc', 'true', 'false', 'grep', 'sed', 'cp', 'mv', 'test', 'printf']);
    fs.writeFileSync(path.join(root, 'etc', 'passwd'), 'root:x:0:0:root:/root:/bin/sh\n');
    fs.writeFileSync(path.join(root, 'etc', 'group'), 'root:x:0:\n');
    // The names of the loopback addresses, as every system has them: a server that asks for the name of its address finds it here and asks no name server.
    fs.writeFileSync(path.join(root, 'etc', 'hosts'), '127.0.0.1 localhost\n::1 localhost\n');
  }, 120000);
  afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

  // Runs the program of a runtime, under the name /usr/bin/NAME, with the environment of a login and the memory the runtime needs.
  const guest = (runtime: Runtime, args: string[], { input = '', env = ENV, timeout = 28000 }: { input?: string; env?: string[]; timeout?: number } = {}): Promise<Result> =>
    armuser(root, ['--argv0', `/usr/bin/${BINARY[runtime]}`, ...env.flatMap((e) => ['--env', e]), '--memory', `${MEMORY[runtime]}M`, path.join(root, 'usr', 'bin', BINARY[runtime]), ...args], { input, timeout });
  // A fresh directory of the root for a program to work in, so that two programs do not meet each other's files.
  const scratch = (name: string): string => {
    fs.rmSync(path.join(root, 'work', name), { recursive: true, force: true });
    fs.mkdirSync(path.join(root, 'work', name), { recursive: true });
    return `/work/${name}`;
  };

  test.each([
    ['lua', ['-e', 'print("hello")'], 'hello\n'], ['perl', ['-e', 'print "hello\\n"'], 'hello\n'], ['python', ['-c', 'print("hello")'], 'hello\n'],
    ['ruby', ['-e', 'puts "hello"'], 'hello\n'], ['php', ['-r', 'echo "hello\\n";'], 'hello\n'], ['node', ['-e', 'console.log("hello")'], 'hello\n'],
    ['sqlite', [':memory:', "select 'hello'"], 'hello\n'], ['git', ['--version'], 'git version 2.54.1\n'],
  ] as [Runtime, string[], string][])('%s: hello world', { timeout: 30000 }, async (runtime, args, stdout) => {
    expect(await guest(runtime, args)).toEqual({ status: 0, stdout, stderr: '' });
  });

  // Runs a program of a language runtime and expects "ok". The program is written to the work directory as a file, because that is how a runtime loads
  // its modules and its start-up reads its own source.
  function selfCheck(runtime: Runtime, name: string, source: string, { args = [], files = {}, executable = [], timeout = 30000 }: { args?: string[]; files?: Record<string, string>; executable?: string[]; timeout?: number } = {}): void {
    test(`${runtime}: ${name}`, { timeout }, async () => {
      const dir = scratch(`${runtime}-${name.replace(/\W+/g, '-')}`);
      for (const [file, text] of Object.entries(files)) fs.writeFileSync(path.join(root, dir, file), text);
      for (const file of executable) fs.chmodSync(path.join(root, dir, file), 0o755);
      const file = `${dir}/main.${EXTENSION[runtime]}`;
      fs.writeFileSync(path.join(root, file), source.replaceAll('@DIR@', dir));
      expect(await guest(runtime, [...args, file], { timeout: timeout - 2000 })).toEqual({ status: 0, stdout: 'ok\n', stderr: '' });
    });
  }

selfCheck('lua', 'strings, patterns, floats and a module', String.raw`
package.path = "@DIR@/?.lua;" .. package.path
local m = require("mod")
assert(m.twice(21) == 42)
local words = {}
for w in string.gmatch("the quick brown fox", "%a+") do words[#words + 1] = w:upper() end
assert(table.concat(words, ",") == "THE,QUICK,BROWN,FOX")
assert(select(1, ("x=12, y=345"):gsub("%d+", function(n) return n * 2 end)) == "x=24, y=690")
assert(string.format("%.10g|%5.2f|%e", 1/3, math.pi, 12345.678) == "0.3333333333| 3.14|1.234568e+04")
assert(string.format("%.17g", 0.1 + 0.2) == "0.30000000000000004")
assert(tostring(2^53) == "9.007199254741e+15" and tostring(10 // 3) == "3" and tostring(7 / 2) == "3.5")
assert(math.maxinteger + 1 == math.mininteger and utf8.len("h\u{e9}llo") == 5)
assert(string.pack("<i4", -2) == "\xfe\xff\xff\xff" and math.tointeger(3.0) == 3)
print("ok")`, { files: { 'mod.lua': 'return { twice = function(x) return x * 2 end }\n' } });
selfCheck('perl', 'strings, regular expressions, floats and modules', String.raw`
use strict; use warnings;
use POSIX qw(floor ceil strftime);
use List::Util qw(sum max first);
use Data::Dumper; $Data::Dumper::Sortkeys = 1; $Data::Dumper::Indent = 0;
use File::Spec;
die unless "2024-03-05" =~ /^(?<y>\d+)-(?<m>\d+)-(?<d>\d+)$/ && $+{m} == 3 && $1 == 2024;
(my $s = "hello world") =~ tr/a-y/b-z/;
die $s unless $s eq "ifmmp xpsme";
die unless sprintf("%.15g|%5.2f|%e", 0.1 + 0.2, 3.14159, 12345.678) eq "0.3| 3.14|1.234568e+04";
die unless 0.1 + 0.2 != 0.3 && sprintf("%.17g", 0.1 + 0.2) eq "0.30000000000000004";
die unless floor(-2.5) == -3 && ceil(2.1) == 3 && sum(1 .. 100) == 5050 && max(3, 9, 4) == 9;
die unless join(",", sort { $b <=> $a } (3, 11, 2)) eq "11,3,2";
die unless Dumper({ b => [1, 2], a => "x" }) eq q($VAR1 = {'a' => 'x','b' => [1,2]};);
die unless File::Spec->catfile("a", "b", "c.txt") eq "a/b/c.txt";
die unless length("h\x{e9}llo") == 5 && ucfirst(lc("PERL")) eq "Perl" && 2 ** 64 == 18446744073709551616;
print "ok\n";`);
selfCheck('python', 'modules, strings and regular expressions', String.raw`
import json, re, collections, itertools, decimal, fractions, datetime, hashlib, zlib, struct, argparse, sqlite3, base64, textwrap, unicodedata, ctypes
assert json.loads(json.dumps({"a": [1, 2.5, None, "xé"]}, sort_keys=True)) == {"a": [1, 2.5, None, "xé"]}
assert re.sub(r"(?P<n>\d+)", lambda m: str(int(m["n"]) * 2), "x=12, y=345") == "x=24, y=690"
assert collections.Counter("abracadabra").most_common(1) == [("a", 5)]
assert list(itertools.islice(itertools.permutations("abc"), 2)) == [("a", "b", "c"), ("a", "c", "b")]
assert hashlib.sha256(b"abc").hexdigest() == "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
assert zlib.decompress(zlib.compress(b"x" * 1000)) == b"x" * 1000 and struct.pack("<i", -2) == b"\xfe\xff\xff\xff"
assert base64.b64encode(b"armuser") == b"YXJtdXNlcg==" and unicodedata.name("é") == "LATIN SMALL LETTER E WITH ACUTE"
assert decimal.Decimal("0.1") + decimal.Decimal("0.2") == decimal.Decimal("0.3") and fractions.Fraction(1, 3) + fractions.Fraction(1, 6) == fractions.Fraction(1, 2)
assert 2 ** 100 == 1267650600228229401496703205376 and len(str(3 ** 5000)) == 2386
print("ok")`, { timeout: SLOW });
selfCheck('python', 'subprocesses with pipes, and signals', String.raw`
import subprocess, os, signal, sys
assert subprocess.run(["echo", "hi"], capture_output=True).stdout == b"hi\n"
assert subprocess.run(["@DIR@/hello.sh", "python"], capture_output=True).stdout == b"script python\n"
assert subprocess.run("exit 3", shell=True).returncode == 3
p = subprocess.Popen(["tr", "a-z", "A-Z"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
assert p.communicate(b"hello\n") == (b"HELLO\n", None) and p.returncode == 0
assert subprocess.check_output("echo a; echo b | sort -r", shell=True) == b"a\nb\n"
r, w = os.pipe(); pid = os.fork()
if pid == 0:
    os.write(w, b"from child"); os._exit(7)
assert os.read(r, 100) == b"from child" and os.waitpid(pid, 0)[1] >> 8 == 7
got = []; signal.signal(signal.SIGUSR1, lambda s, f: got.append(s)); os.kill(os.getpid(), signal.SIGUSR1); assert got == [signal.SIGUSR1]
print("ok")`, { files: { 'hello.sh': '#!/bin/sh\necho script "$1"\n' }, executable: ['hello.sh'] });
selfCheck('python', 'threads, a queue and a pool', String.raw`
import threading, queue, concurrent.futures, time
total = 0; lock = threading.Lock()
def work(n):
    global total
    for _ in range(1000):
        with lock: total += n
ts = [threading.Thread(target=work, args=(i,)) for i in range(1, 5)]
[t.start() for t in ts]; [t.join() for t in ts]
assert total == 10000
q = queue.Queue(); res = []
def consumer():
    while (x := q.get()) is not None: res.append(x * x)
c = threading.Thread(target=consumer); c.start()
for i in range(5): q.put(i)
q.put(None); c.join(); assert res == [0, 1, 4, 9, 16]
with concurrent.futures.ThreadPoolExecutor(3) as ex: assert list(ex.map(lambda x: x + 1, range(5))) == [1, 2, 3, 4, 5]
ev = threading.Event(); threading.Timer(0.05, ev.set).start(); assert ev.wait(5)
print("ok")`, { timeout: SLOW });
// A server and its clients in one run, over the loopback address and over a socket file: nothing leaves the layer.
selfCheck('python', 'an HTTP server and its clients on the loopback address', String.raw`
import http.server, os, socket, threading, urllib.request, urllib.error
os.chdir("@DIR@")
with open("page.txt", "w") as f: f.write("served by the guest\n")
class Quiet(http.server.SimpleHTTPRequestHandler):
    def log_message(self, *a): pass
srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Quiet)
port = srv.server_address[1]
assert port != 0
t = threading.Thread(target=srv.serve_forever); t.start()
for _ in range(3):
    with urllib.request.urlopen(f"http://127.0.0.1:{port}/page.txt", timeout=30) as r:
        assert r.status == 200 and r.read() == b"served by the guest\n"
try:
    urllib.request.urlopen(f"http://127.0.0.1:{port}/none", timeout=30); assert False
except urllib.error.HTTPError as e:
    assert e.code == 404
srv.shutdown(); t.join(); srv.server_close()
try:
    socket.create_connection(("127.0.0.1", port), timeout=30); assert False
except ConnectionRefusedError:
    pass
# A socket file, a server in this process and a client in a child.
path = "@DIR@/sock"
with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as l:
    l.bind(path); l.listen(1)
    import stat
    assert stat.S_ISSOCK(os.stat(path).st_mode)
    pid = os.fork()
    if pid == 0:
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as c:
            c.connect(path); c.sendall(b"x" * 200000); c.shutdown(socket.SHUT_WR)
            assert c.recv(16) == b"200000"
        os._exit(0)
    a, _ = l.accept()
    with a:
        n = 0
        while (b := a.recv(65536)): n += len(b)
        a.sendall(str(n).encode())
    assert os.waitpid(pid, 0)[1] == 0
os.unlink(path)
print("ok")`, { timeout: SLOW });
selfCheck('ruby', 'strings, regular expressions, floats and libraries', String.raw`
require "json"; require "set"; require "time"; require "securerandom"; require "digest"; require "stringio"
raise unless JSON.parse(JSON.generate({ "a" => [1, 2.5, nil, "xé"] })) == { "a" => [1, 2.5, nil, "xé"] }
raise unless "x=12, y=345".gsub(/(?<n>\d+)/) { ($~[:n].to_i * 2).to_s } == "x=24, y=690"
raise unless format("%.15g|%5.2f|%e", 0.1 + 0.2, 3.14159, 12345.678) == "0.3| 3.14|1.234568e+04"
raise unless (0.1 + 0.2).to_s == "0.30000000000000004" && (1 / 3r + 1 / 6r) == 1 / 2r && 2**100 == 1267650600228229401496703205376
raise unless Set.new([1, 2, 2, 3]).size == 3 && Digest::SHA256.hexdigest("abc").start_with?("ba7816bf")
raise unless Time.at(365 * 86400 + 3661).utc.iso8601 == "1971-01-01T01:01:01Z" && SecureRandom.hex(8).size == 16
raise unless "héllo".length == 5 && "héllo".bytesize == 6 && Math.sqrt(2) == 1.4142135623730951
puts "ok"`);
selfCheck('php', 'strings, regular expressions, floats and an include', String.raw`<?php
require "@DIR@/mod.php";
if (twice(21) !== 42) die("mod");
if (json_decode(json_encode(["a" => [1, 2.5, null, "x\u{e9}"]]), true) !== ["a" => [1, 2.5, null, "x\u{e9}"]]) die("json");
if (preg_replace_callback('/\d+/', fn($m) => $m[0] * 2, "x=12, y=345") !== "x=24, y=690") die("preg");
if (sprintf("%.15g|%5.2f|%e", 0.1 + 0.2, 3.14159, 12345.678) !== "0.3| 3.14|1.234568e+4") die(sprintf("%.15g|%5.2f|%e", 0.1 + 0.2, 3.14159, 12345.678));
if (var_export(0.1 + 0.2, true) !== "0.30000000000000004" || number_format(1234567.891, 2) !== "1,234,567.89") die("float");
if (strlen("h\u{e9}llo") !== 6 || strtoupper("abc") !== "ABC") die("utf8");
if (hash("sha256", "abc") !== "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" || md5("a") !== "0cc175b9c0f1b6a831c399e269772661") die("hash");
if (PHP_INT_MAX + 1 !== 9.2233720368547758E+18 || intdiv(7, 2) !== 3 || sqrt(2) !== 1.4142135623730951) die("number");
echo "ok\n";`, { files: { 'mod.php': '<?php function twice($x) { return $x * 2; }\n' } });
selfCheck('node', 'modules, strings, regular expressions and floats', String.raw`
const assert = require("node:assert/strict"), crypto = require("node:crypto"), zlib = require("node:zlib"), util = require("node:util"), os = require("node:os");
assert.deepEqual(JSON.parse(JSON.stringify({ a: [1, 2.5, null, "xé"] })), { a: [1, 2.5, null, "xé"] });
assert.equal("x=12, y=345".replace(/(?<n>\d+)/g, (m) => m * 2), "x=24, y=690");
assert.equal(0.1 + 0.2, 0.30000000000000004); assert.equal((1234.5678).toFixed(2), "1234.57"); assert.equal((1 / 3).toPrecision(10), "0.3333333333");
assert.equal((255).toString(16), "ff"); assert.equal(2n ** 100n, 1267650600228229401496703205376n); assert.equal(Math.hypot(3, 4), 5);
assert.equal(crypto.createHash("sha256").update("abc").digest("hex"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
assert.equal(zlib.gunzipSync(zlib.gzipSync("x".repeat(1000))).length, 1000);
assert.equal(Buffer.from("armuser").toString("base64"), "YXJtdXNlcg=="); assert.equal(util.format("%s=%d", "a", 4), "a=4");
assert.equal(new Intl.NumberFormat("en-US").format(1234567.891), "1,234,567.891"); assert.equal(new Date(365 * 864e5 + 3661e3).toISOString(), "1971-01-01T01:01:01.000Z");
assert.equal(os.platform(), "linux"); assert.equal(os.arch(), "arm64"); assert.equal(crypto.randomBytes(16).length, 16);
console.log("ok");`);

  describe('sqlite: creates a database file and queries it', () => {
    let dir: string, result: Result;

    beforeAll(async () => {
      dir = scratch('sqlite-creates');
      const sql = "create table t(a integer primary key, b text, c real);\ninsert into t(b, c) values ('x', 1.5), ('y', 2.5), ('z', 3.25);\n"
        + 'select count(*), sum(c), group_concat(b) from t;\nselect b from t where c > 2 order by c desc;\n';
      result = await guest('sqlite', [`${dir}/t.db`], { input: sql });
    }, 60000);

    test('answers the queries', () => {
      expect(result).toEqual({ status: 0, stdout: '3|7.25|x,y,z\nz\ny\n', stderr: '' });
    });

    test('leaves a database file', () => {
      expect(fs.readFileSync(path.join(root, dir, 't.db')).subarray(0, 16).toString('latin1')).toBe('SQLite format 3\0');
    });

    test('leaves no journal', () => {
      expect(fs.existsSync(path.join(root, dir, 't.db-journal'))).toBe(false);
    });
  });

  // The object name git gives a blob, a tree or a commit: the SHA-1 of its type, size and bytes.
  const gitHash = (type: string, body: string | Buffer): string => {
    const bytes = Buffer.from(body);
    return createHash('sha1').update(Buffer.concat([Buffer.from(`${type} ${bytes.length}\0`), bytes])).digest('hex');
  };

  describe('git: a repository made in a fresh directory', () => {
    let dir: string;
    const env = [...ENV, 'GIT_CONFIG_NOSYSTEM=1', 'GIT_AUTHOR_NAME=A U Thor', 'GIT_AUTHOR_EMAIL=author@example.com', 'GIT_COMMITTER_NAME=A U Thor', 'GIT_COMMITTER_EMAIL=author@example.com',
      'GIT_AUTHOR_DATE=1000000000 +0000', 'GIT_COMMITTER_DATE=1000000000 +0000'];
    // Runs git in the repository, expects it to end with 0 and to say nothing on stderr (the hints about the name of the first branch are not what is tested), and returns its output.
    const git = async (...args: string[]): Promise<string> => {
      const result = await guest('git', ['-C', `${dir}/repo`, '-c', 'init.defaultBranch=main', ...args], { env });
      expect({ ...result, stderr: result.stderr.replace(/^hint:.*\n/gm, '') }).toEqual({ status: 0, stdout: result.stdout, stderr: '' });
      return result.stdout;
    };
    const blob = gitHash('blob', 'hello\n');

    beforeAll(async () => {
      dir = scratch('git');
      fs.mkdirSync(path.join(root, dir, 'repo'));
      await git('init');
      fs.writeFileSync(path.join(root, dir, 'repo', 'hello.txt'), 'hello\n');
      await git('add', 'hello.txt');
      await git('commit', '-m', 'first');
    }, 120000);

    test('add stages the blob under the hash git defines', { timeout: 30000 }, async () => {
      expect(await git('ls-files', '--stage')).toBe(`100644 ${blob} 0\thello.txt\n`);
    });

    test('commit records the commit under the hash git defines', { timeout: 30000 }, async () => {
      const tree = gitHash('tree', Buffer.concat([Buffer.from('100644 hello.txt\0'), Buffer.from(blob, 'hex')]));
      const commit = gitHash('commit', `tree ${tree}\nauthor A U Thor <author@example.com> 1000000000 +0000\ncommitter A U Thor <author@example.com> 1000000000 +0000\n\nfirst\n`);
      expect(await git('log', '--format=%H %s')).toBe(`${commit} first\n`);
    });

    test('gc leaves a repository that fsck accepts', { timeout: 60000 }, async () => {
      await git('gc', '-q');
      expect(await git('fsck')).toBe('');
    });

    test('status shows nothing for a committed tree', { timeout: 60000 }, async () => {
      expect(await git('status', '--short')).toBe('');
    });

    describe('after a change', () => {
      beforeAll(() => fs.appendFileSync(path.join(root, dir, 'repo', 'hello.txt'), 'world\n'));
      afterAll(() => fs.writeFileSync(path.join(root, dir, 'repo', 'hello.txt'), 'hello\n'));

      test('status and diff see the file that changed', { timeout: 60000 }, async () => {
        expect(await git('status', '--short')).toBe(' M hello.txt\n');
        expect(await git('diff', '--stat')).toBe(' hello.txt | 1 +\n 1 file changed, 1 insertion(+)\n');
      });
    });
  });
});
