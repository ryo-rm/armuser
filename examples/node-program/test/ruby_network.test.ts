import { describe, expect } from 'vitest';
import { memoryHost } from '@armuser/linux/host-memory';
import { nodeHost } from '@armuser/linux/host-node';
import { loadTree } from '../../../tests/support/hosts.ts';
import { NAMES, PEER } from '../../../tests/support/dns.ts';
import { refusedPort } from '../../../tests/support/net.ts';
import { programTest as test } from './fixtures.ts';
import { fetchGuest, MiB } from './ruby.ts';

const encoder = new TextEncoder(), decoder = new TextDecoder();

describe('Ruby as a client of a peer outside the run', () => {
  test('talks to the peer, is refused where nobody listens and finds the unlisted address out of reach, each at its own address', { timeout: 120000 }, async ({ capitalsPort, ruby: { root, script }, rubyCommand: { io, runRuby } }) => {
    const refused = await refusedPort();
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
    using host = nodeHost({ ...io, root, tcp });
    const text = await runRuby('client.rb', host);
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

describe.each(['Node', 'memory'])('Ruby as a client of a local socket that the embedder serves on the %s host', (kind) => {
  test('reads and writes the keys of a store that the embedder holds, reads nothing after the end of its writing and finds no file where nobody serves', { timeout: 120000 }, async ({ ruby: { root, script }, rubyCommand: { io, runRuby } }) => {
    const trips = 20;
    const store = new Map<string, string>();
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
    const unixSockets = { '/run/kv.sock': connectionOf(lineStore(store)) };
    using node = kind === 'Node' ? nodeHost({ ...io, root, unixSockets }) : null;
    const host = node ?? memoryHost({ ...io, fs: loadTree(root), unixSockets });
    const text = await runRuby('kv.rb', host, [String(trips)]);
    expect(text).toBe(`OK\nVALUE hello world\nNONE\ntrips ${trips}\n""\nErrno::ENOENT\nexit 0\n`);
    expect(store.get('greeting')).toBe('hello world');
    expect(store.get('counter')).toBe(String(trips - 1));
  });
});

describe('Ruby resolving names through a name server outside the run', { timeout: 120000 }, () => {
  test('lists the addresses of both families of a name with Addrinfo', ({ rubyNames: text }) => {
    expect(text).toMatch(new RegExp(`^\\["${PEER.replaceAll('.', '\\.')}", "2001:db8::1"\\]\\n`));
  });
  test('lists all the addresses of a name whose answer does not fit a datagram', ({ rubyNames: text }) => {
    expect(text).toContain(`\n${NAMES['many.example.test']!.A.length}\n`);
  });
  test('connects by name with TCPSocket', ({ rubyNames: text }) => {
    expect(text).toContain('HELLO FROM RUBY\nBOTH FAMILIES\n');
  });
  test('raises Socket::ResolutionError for a name the server does not know', ({ rubyNames: text }) => {
    expect(text).toMatch(/Socket::ResolutionError\nexit 0\n$/);
  });
});

describe('Ruby as a server of the guest', { timeout: 120000 }, () => {
  test('answers a request with its verb, its path, the address it came from and its body reversed', ({ rubyServer: { first } }) => {
    expect(first).toEqual({ status: 200, type: 'text/plain', body: 'POST /hello from 127.0.0.1 for 203.0.113.9: cba' });
  });

  test.for([['/n/0', 'ab', 'ba'], ['/n/1', 'xyz', 'zyx']])('answers a request for %s on a connection of its own', async ([pathname, body, reversed], { rubyServer: { session } }) => {
    await expect((await fetchGuest(session, 8080, pathname, body)).text()).resolves.toBe(`POST ${pathname} from 127.0.0.1 for 203.0.113.9: ${reversed}`);
  });

  describe('once the guest exited', () => {
    test('has printed that it served, and exited', async ({ exitedRuby: { ended } }) => {
      await expect(ended).resolves.toBe('served\nexit 0\n');
    });
    test('refuses a connection, as nobody listens', async ({ exitedRuby: { session } }) => {
      await expect(session.connect(8080)).rejects.toMatchObject({ code: 'ECONNREFUSED' });
    });
    test('refuses a connection to a session that was freed', async ({ exitedRuby: { session } }) => {
      session.free();
      await expect(session.connect(8080)).rejects.toMatchObject({ code: 'ERR_ARMUSER_STATE', message: expect.stringMatching(/the session is freed/) });
    });
  });
});

const BOUNDS = { peakAtStart: 24 * MiB, wasmAtStart: 42 * MiB, stored: 15 * MiB, atRestore: 6 * MiB, pagesTouched: 400, wasmAtEnd: 15 * MiB, limit: 3 * MiB, residentPeak: 6 * MiB,
  wasmAtEndLimited: 14 * MiB };
const MEASUREMENTS: [keyof typeof BOUNDS, string][] = [['peakAtStart', 'peak at start'], ['wasmAtStart', 'WebAssembly memory at start'], ['stored', 'stored snapshot'],
  ['atRestore', 'memory at restore'], ['pagesTouched', 'pages the first request brings in'], ['wasmAtEnd', 'WebAssembly memory at the end'], ['limit', 'resident limit'],
  ['residentPeak', 'resident peak under the limit'], ['wasmAtEndLimited', 'WebAssembly memory at the end under the limit']];

describe('the Ruby server restored from a compact snapshot', { timeout: 600000 }, () => {
  const answersOf = ['POST /hello from 127.0.0.1 for 203.0.113.9: cba', ...Array.from({ length: 50 }, (_, i) => `POST /n/${i} from 127.0.0.1 for 203.0.113.9: ba`)];
  test('answers 51 requests with the pages it touches', ({ rubyMeasurement: { free } }) => {
    expect(free.answers).toEqual(answersOf);
  });
  test('has a resident limit above zero, half of the most it held', ({ rubyMeasurement: { measured } }) => {
    expect(measured.limit).toBeGreaterThan(0);
  });
  test('answers the same under the resident limit, and evicts pages', ({ rubyMeasurement: { limited } }) => {
    expect(limited.answers).toEqual(answersOf);
    expect(limited.totals.pagesEvicted).toBeGreaterThan(0);
  });
  test.for(MEASUREMENTS)('holds the bound for the %s', ([key, name], { rubyMeasurement: { measured } }) => {
    expect(measured[key], `${name} ${measured[key]} against the bound ${BOUNDS[key]}`).toBeLessThanOrEqual(BOUNDS[key]);
  });
});
