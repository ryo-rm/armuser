// Ruby 3.4 of the pinned Alpine packages on the network of the layer, through the API of @armuser/linux and its two hosts: Ruby connects to peers and
// local sockets that the embedder serves, resolves names through a name server outside the run, and serves HTTP to connections that the embedder makes
// with Session.connect. Then the Ruby row of the table "Small memory" of the README: a server restored from a compact snapshot.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, beforeAll, describe, expect, test } from 'vitest';
import { ArmuserError, drive, restore, run, start, type DriveHooks, type Host, type Session } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import { moduleOptions, nodeHost } from '@armuser/linux/host-node';
import * as stored from '@armuser/linux/snapshot';
import { ending, loadTree } from '../../../tests/support/hosts.ts';
import { NAMES, PEER, RESOLVER, startDns } from '../../../tests/support/dns.ts';
import { capitalsServer, close, listen, refusedPort } from '../../../tests/support/net.ts';
import { RUBY_PACKAGES, pinned } from '../../../tests/support/pinned.ts';

const repo = fileURLToPath(new URL('../../..', import.meta.url));
const ENV = ['PATH=/usr/bin:/bin', 'HOME=/root', 'TMPDIR=/tmp'];
const MiB = 1 << 20;
const encoder = new TextEncoder(), decoder = new TextDecoder();
type Streams = { stdin: Uint8Array; stdout: (chunk: Uint8Array) => void; stderr: (chunk: Uint8Array) => void };
type MakeHost = (io: Streams) => Host & DriveHooks;

let work: string, root: string;
beforeAll(() => {
  work = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-ruby-'));
  root = path.join(work, 'root');
  for (const d of ['tmp', 'etc', 'work']) fs.mkdirSync(path.join(root, d), { recursive: true });
  for (const name of RUBY_PACKAGES) execFileSync('tar', ['-xzf', pinned(name), '-C', root, '--exclude', '.*'], { stdio: 'ignore' });
  fs.writeFileSync(path.join(root, 'etc', 'resolv.conf'), `nameserver ${RESOLVER}\n`);
});
afterAll(() => fs.rmSync(work, { recursive: true, force: true }));

const ruby = () => fs.readFileSync(path.join(root, 'usr', 'bin', 'ruby'));
const script = (name: string, source: string) => fs.writeFileSync(path.join(root, 'work', name), source);

/** The lines that `ruby /work/NAME` printed, and how it ended. */
async function runRuby(name: string, makeHost: MakeHost, args: string[] = []): Promise<string> {
  const out: Buffer[] = [];
  const sink = (chunk: Uint8Array) => { out.push(Buffer.from(chunk)); };
  const outcome = await run({ ...moduleOptions(), elf: ruby(), argv: ['/usr/bin/ruby', `/work/${name}`, ...args], env: ENV, memoryBytes: 256 * MiB,
    host: makeHost({ stdin: new Uint8Array(0), stdout: sink, stderr: sink }) });
  return Buffer.concat(out).toString('latin1') + ending(outcome);
}

describe('Ruby as a client of a peer outside the run', () => {
  let servers: net.Server[], text: string;

  beforeAll(async () => {
    const capitals = capitalsServer(), refused = await refusedPort();
    servers = [capitals];
    const capitalsPort = await listen(capitals);
    const tcp = [{ address: PEER, port: 7004, to: { host: '127.0.0.1', port: capitalsPort } }, { address: PEER, port: 7001, to: { host: '127.0.0.1', port: refused } }];
    script('client.rb', `
require "socket"
s = TCPSocket.new("${PEER}", 7004)
s.setsockopt(Socket::IPPROTO_TCP, Socket::TCP_NODELAY, 1)
s.write("hello from ruby\\n")
s.close_write
print s.read
s.close
[["${PEER}", 7001], ["192.0.2.2", 7004]].each do |address, port|
  begin
    TCPSocket.new(address, port)
  rescue SystemCallError => e
    puts "#{address}:#{port} #{e.class}"
  end
end
`);
    text = await runRuby('client.rb', (io) => nodeHost({ ...io, root, tcp }));
  }, 120000);
  afterAll(() => Promise.all(servers.map(close)));

  test('talks to the peer, is refused where nobody listens and finds the unlisted address out of reach, each at its own address', () => {
    expect(text).toBe(`HELLO FROM RUBY\n${PEER}:7001 Errno::ECONNREFUSED\n192.0.2.2:7004 Errno::ENETUNREACH\nexit 0\n`);
  });
});

// A handler is a function of the bytes the guest writes (null at the end of its writing) and of an object that belongs to the connection, and it answers bytes.
type State = { text?: string };
const connectionOf = (handler: (bytes: Uint8Array | null, state: State) => Uint8Array | null) => () => {
  const state: State = {};
  let out!: ReadableStreamDefaultController<Uint8Array>;
  const readable = new ReadableStream<Uint8Array>({ start(controller) { out = controller; } });
  const writable = new WritableStream<Uint8Array>({
    write(chunk) { const answer = handler(Uint8Array.from(chunk), state); if (answer) out.enqueue(answer); },
    close() { const answer = handler(null, state); if (answer) out.enqueue(answer); out.close(); },
  });
  return { readable, writable };
};
// A line protocol over a store the embedder holds: SET key value is answered with OK, GET key with VALUE value or NONE.
const lineStore = (store: Map<string, string>) => (bytes: Uint8Array | null, connection: State) => {
  if (bytes === null) return null;
  connection.text = (connection.text ?? '') + decoder.decode(bytes);
  let answer = '';
  for (let end; (end = connection.text.indexOf('\n')) >= 0; connection.text = connection.text.slice(end + 1)) {
    const [command, key, ...rest] = connection.text.slice(0, end).split(' ') as [string, string, ...string[]];
    if (command === 'SET') { store.set(key, rest.join(' ')); answer += 'OK\n'; } else answer += store.has(key) ? `VALUE ${store.get(key)}\n` : 'NONE\n';
  }
  return answer ? encoder.encode(answer) : null;
};

describe.each([
  ['Node', (store: Map<string, string>): MakeHost => (io) => nodeHost({ ...io, root, unixSockets: { '/run/kv.sock': connectionOf(lineStore(store)) } })],
  ['memory', (store: Map<string, string>): MakeHost => (io) => memoryHost({ ...io, fs: loadTree(root), unixSockets: { '/run/kv.sock': connectionOf(lineStore(store)) } })],
])('Ruby as a client of a local socket that the embedder serves on the %s host', (_, hostWith) => {
  const trips = 20;
  const store = new Map<string, string>();
  let text: string;

  beforeAll(async () => {
    script('kv.rb', `
require "socket"
trips = ARGV[0].to_i
s = UNIXSocket.new("/run/kv.sock")
call = lambda { |line| s.write(line + "\\n"); s.gets }
print call.("SET greeting hello world")
print call.("GET greeting")
print call.("GET missing")
trips.times { |i| call.("SET counter #{i}") }
puts "trips #{trips}"
s.close_write
puts s.read.inspect
s.close
begin
  UNIXSocket.new("/run/other.sock")
rescue SystemCallError => e
  puts e.class
end
`);
    text = await runRuby('kv.rb', hostWith(store), [String(trips)]);
  }, 120000);

  test('reads and writes the keys of a store that the embedder holds, reads nothing after the end of its writing and finds no file where nobody serves', () => {
    expect(text).toBe(`OK\nVALUE hello world\nNONE\ntrips ${trips}\n""\nErrno::ENOENT\nexit 0\n`);
    expect(store.get('greeting')).toBe('hello world');
    expect(store.get('counter')).toBe(String(trips - 1));
  });
});

describe('Ruby resolving names through a name server outside the run', () => {
  const closing: net.Server[] = [];
  let dns: Awaited<ReturnType<typeof startDns>>, text: string;

  beforeAll(async () => {
    dns = await startDns();
    const capitals = capitalsServer();
    closing.push(capitals);
    const capitalsPort = await listen(capitals);
    const to = (port: number) => ({ host: '127.0.0.1', port });
    const udp = [{ address: RESOLVER, port: 53, to: to(dns.udpPort) }];
    const tcp = [{ address: RESOLVER, port: 53, to: to(dns.tcpPort) }, { address: PEER, port: 7004, to: to(capitalsPort) }];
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
    text = await runRuby('names.rb', (io) => nodeHost({ ...io, root, udp, tcp }));
  }, 120000);
  afterAll(() => Promise.all([...closing.map(close), dns.stop()]));

  test('lists the addresses of both families of a name with Addrinfo', () => {
    expect(text).toMatch(new RegExp(`^\\["${PEER.replaceAll('.', '\\.')}", "2001:db8::1"\\]\\n`));
  });
  test('lists all the addresses of a name whose answer does not fit a datagram', () => {
    expect(text).toContain(`\n${NAMES['many.example.test']!.A.length}\n`);
  });
  test('connects by name with TCPSocket', () => {
    expect(text).toContain('HELLO FROM RUBY\nBOTH FAMILIES\n');
  });
  test('raises Socket::ResolutionError for a name the server does not know', () => {
    expect(text).toMatch(/Socket::ResolutionError\nexit 0\n$/);
  });
});

// A request in the shape of fetch for a server of the guest: one HTTP/1.1 request on a connection of its own, and the answer as a Response.
async function fetchGuest(session: Session, port: number, pathname: string, body = ''): Promise<Response> {
  const connection = await dial(session, port);
  const head = [`POST ${pathname} HTTP/1.1`, 'Host: guest', 'Connection: close', `Content-Length: ${encoder.encode(body).length}`, 'X-Forwarded-For: 203.0.113.9'];
  const writer = connection.writable.getWriter();
  await writer.write(encoder.encode(`${head.join('\r\n')}\r\n\r\n${body}`));
  await writer.close();
  const parts: Buffer[] = [];
  for await (const chunk of connection.readable) parts.push(Buffer.from(chunk));
  const answer = Buffer.concat(parts).toString('latin1'), split = answer.indexOf('\r\n\r\n');
  const [status, ...fields] = answer.slice(0, split).split('\r\n') as [string, ...string[]];
  return new Response(answer.slice(split + 4), { status: Number(status.split(' ')[1]), headers: fields.map((f) => f.split(': ') as [string, string]) });
}
// Connects once the guest listens: until then the connect is refused, as it is for a client of a server that has not started.
async function dial(session: Session, port: number) {
  for (let attempt = 0; ; attempt++) {
    try {
      return await session.connect(port);
    } catch (e) {
      if ((e as ArmuserError).code !== 'ECONNREFUSED' || attempt > 100000) throw e;
      await new Promise<void>((resolve) => setImmediate(resolve));
    }
  }
}
const SERVER_RB = `
require "socket"
server = TCPServer.new("127.0.0.1", 8080)
loop do
  client = server.accept
  verb, path, = client.gets.split
  fields = {}
  while (line = client.gets) && line != "\\r\\n"
    name, value = line.chomp.split(": ", 2)
    fields[name.downcase] = value
  end
  body = client.read(fields["content-length"].to_i)
  answer = "#{verb} #{path} from #{client.remote_address.ip_address} for #{fields["x-forwarded-for"]}: #{body.reverse}"
  client.write "HTTP/1.1 200 OK\\r\\nContent-Type: text/plain\\r\\nContent-Length: #{answer.bytesize}\\r\\nConnection: close\\r\\n\\r\\n#{answer}"
  client.close
  break if path == "/quit"
end
puts "served"
`;

describe('Ruby as a server of the guest', () => {
  let session: Session, ended: Promise<string>, first: { status: number; type: string | null; body: string };

  beforeAll(async () => {
    script('server.rb', SERVER_RB);
    const out: Buffer[] = [];
    const sink = (chunk: Uint8Array) => { out.push(Buffer.from(chunk)); };
    // Ruby takes a while to start: the server is there when the connect is no longer refused (dial).
    session = await start({ ...moduleOptions(), elf: ruby(), argv: ['/usr/bin/ruby', '/work/server.rb'], env: ENV, memoryBytes: 256 * MiB,
      host: nodeHost({ root, stdin: new Uint8Array(0), stdout: sink, stderr: sink }) });
    ended = drive(session).then((r) => Buffer.concat(out).toString('latin1') + ending(r));
    const answer = await fetchGuest(session, 8080, '/hello', 'abc');
    first = { status: answer.status, type: answer.headers.get('content-type'), body: await answer.text() };
  }, 120000);
  afterAll(() => session.free());

  // The first request, which waits for Ruby to start (10 s measured on a machine under heavy load), is made by the hook above.
  test('answers a request with its verb, its path, the address it came from and its body reversed', () => {
    expect(first).toEqual({ status: 200, type: 'text/plain', body: 'POST /hello from 127.0.0.1 for 203.0.113.9: cba' });
  });

  test.each([['/n/0', 'ab', 'ba'], ['/n/1', 'xyz', 'zyx']])('answers a request for %s on a connection of its own', async (pathname, body, reversed) => {
    await expect((await fetchGuest(session, 8080, pathname, body)).text()).resolves.toBe(`POST ${pathname} from 127.0.0.1 for 203.0.113.9: ${reversed}`);
  });

  describe('once the guest exited', () => {
    beforeAll(async () => { await fetchGuest(session, 8080, '/quit'); });

    test('has printed that it served, and exited', async () => {
      await expect(ended).resolves.toBe('served\nexit 0\n');
    });
    test('refuses a connection, as nobody listens', async () => {
      await expect(session.connect(8080)).rejects.toMatchObject({ code: 'ECONNREFUSED' });
    });
    test('refuses a connection to a session that was freed', async () => {
      session.free();
      await expect(session.connect(8080)).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE', message: expect.stringMatching(/the session is freed/) });
    });
  });
});

// The Ruby row in the table "Small memory" of README.md and packages/linux/README.md: bounds this test holds, each the measured value rounded up (bytes to a
// whole MiB, or to 64 KiB below 1 MiB; pages to a hundred). A change that moves a value over its bound changes the row with it.
const README_ROW = { peakAtStart: 24 * MiB, wasmAtStart: 283 * MiB, stored: 15 * MiB, atRestore: 6 * MiB, pagesTouched: 400, wasmAtEnd: 16 * MiB, limit: 3 * MiB, residentPeak: 6 * MiB,
  wasmAtEndLimited: 15 * MiB };
type Measured = Record<keyof typeof README_ROW, number>;
const BOUNDS: [keyof typeof README_ROW, string][] = [['peakAtStart', 'peak at start'], ['wasmAtStart', 'WebAssembly memory at start'], ['stored', 'stored snapshot'],
  ['atRestore', 'memory at restore'], ['pagesTouched', 'pages the first request brings in'], ['wasmAtEnd', 'WebAssembly memory at the end'], ['limit', 'resident limit'],
  ['residentPeak', 'resident peak under the limit'], ['wasmAtEndLimited', 'WebAssembly memory at the end under the limit']];
const size = (n: number) => (n >= MiB ? `${n / MiB} MiB` : `${n / 1024} KiB`);
const row = (r: Measured) => `| Ruby 3.4.13 \`TCPServer\` server, 256 MiB guest memory, on Node, 51 requests | ${size(r.peakAtStart)} | ${size(r.wasmAtStart)} | ${size(r.stored)} | ${size(r.atRestore)} | ${r.pagesTouched} | ${size(r.wasmAtEnd)} | limit ${size(r.limit)}, no swap: at most ${size(r.residentPeak)} resident, ${size(r.wasmAtEndLimited)} at the end |`;

describe('the Ruby server restored from a compact snapshot', () => {
  const answersOf = ['POST /hello from 127.0.0.1 for 203.0.113.9: cba', ...Array.from({ length: 50 }, (_, i) => `POST /n/${i} from 127.0.0.1 for 203.0.113.9: ba`)];
  let measured: Measured, free: { answers: string[]; totals: stored.PageSourceTotals }, limited: typeof free;

  beforeAll(async () => {
    script('server.rb', SERVER_RB);
    const files = loadTree(root);
    // Random bytes are fixed, so that two runs of the test measure the same guest.
    const host = () => memoryHost({ fs: files, random: (b) => b.fill(7), stdin: new Uint8Array(0), stdout: () => {}, stderr: () => {} });
    const session = await start({ ...moduleOptions(), elf: ruby(), argv: ['/usr/bin/ruby', '/work/server.rb'], env: ENV, memoryBytes: 256 * MiB, compactReserveBytes: 16 * MiB, host: host() });
    // Until every thread waits: the server waits in accept.
    let outcome;
    do outcome = session.step(1 << 24); while (outcome.kind === 'yield');
    expect(outcome.kind, JSON.stringify(outcome)).toBe('wait');
    const atStart = session.memoryReport().run;
    const compact = session.compactSnapshot();
    session.free();
    const partial = { peakAtStart: atStart.peakBytes, wasmAtStart: atStart.wasmMemoryBytes, stored: compact.head.length + compact.groups.length };

    // A restore that answers 51 requests, and what it has done.
    const serve = async (limit: number) => {
      const restored = await restore({ ...moduleOptions(), host: host(), snapshot: { format: compact.format, head: compact.head }, pageSource: stored.compactPageSource(compact), residentLimitBytes: limit });
      const atRestore = restored.memoryReport().run.wasmMemoryBytes;
      const stop = new AbortController(), driving = drive(restored, { signal: stop.signal });
      const request = async (pathname: string, body: string) => (await fetchGuest(restored, 8080, pathname, body)).text();
      const answers = [await request('/hello', 'abc')];
      const pagesTouched = restored.pageSourceTotals()!.pagesBroughtIn;
      for (let i = 0; i < 50; i++) answers.push(await request(`/n/${i}`, 'ab'));
      stop.abort();
      await expect(driving).rejects.toMatchObject({ name: 'AbortError' });
      const totals = restored.pageSourceTotals()!, wasmAtEnd = restored.memoryReport().run.wasmMemoryBytes;
      restored.free();
      return { atRestore, pagesTouched, wasmAtEnd, totals, answers };
    };
    const unlimited = await serve(0);
    // Under a resident limit of half the most it held, rounded down to a whole MiB.
    const limit = Math.floor(unlimited.totals.residentPeakBytes / 2 / MiB) * MiB;
    const under = await serve(limit);
    free = unlimited;
    limited = under;
    measured = { ...partial, atRestore: unlimited.atRestore, pagesTouched: unlimited.pagesTouched, wasmAtEnd: unlimited.wasmAtEnd, limit, residentPeak: under.totals.residentPeakBytes, wasmAtEndLimited: under.wasmAtEnd };
  }, 600000);

  test('answers 51 requests with the pages it touches', () => {
    expect(free.answers).toEqual(answersOf);
  });
  test('has a resident limit above zero, half of the most it held', () => {
    expect(measured.limit).toBeGreaterThan(0);
  });
  test('answers the same under the resident limit, and evicts pages', () => {
    expect(limited.answers).toEqual(answersOf);
    expect(limited.totals.pagesEvicted).toBeGreaterThan(0);
  });
  test.each(BOUNDS)('holds the bound of the README for the %s', (key, name) => {
    expect(measured[key], `${name} ${measured[key]} against the bound ${README_ROW[key]}`).toBeLessThanOrEqual(README_ROW[key]);
  });
  test.each(['README.md', 'packages/linux/README.md'])('is the row of %s', (readme) => {
    expect(fs.readFileSync(path.join(repo, readme), 'utf8')).toContain(row(README_ROW));
  });
});
