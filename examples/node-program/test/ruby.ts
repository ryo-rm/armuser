import { expect } from 'vitest';
import { ArmuserError, drive, restore, start, type CompactSnapshot, type LoadOptions, type Session } from '@armuser/linux';
import { memoryHost } from '@armuser/linux/host-memory';
import * as stored from '@armuser/linux/snapshot';
import { loadTree } from '../../../tests/support/hosts.ts';

export const ENV = ['PATH=/usr/bin:/bin', 'HOME=/root', 'TMPDIR=/tmp'];
export const MiB = 1 << 20;
const encoder = new TextEncoder();

export async function fetchGuest(session: Session, port: number, pathname: string, body = ''): Promise<Response> {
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
export const SERVER_RB = `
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

export async function measureRuby(root: string, elf: Uint8Array, linux: LoadOptions) {
  const files = loadTree(root);
  const host = () => memoryHost({ fs: files, random: (b) => b.fill(7), stdin: new Uint8Array(0), stdout: () => {}, stderr: () => {} });
  let compact: CompactSnapshot, peakAtStart: number, wasmAtStart: number;
  {
    using session = await start({ ...linux, elf, argv: ['/usr/bin/ruby', '/work/server.rb'], env: ENV, memoryBytes: 256 * MiB, compactReserveBytes: 16 * MiB, host: host() });
    let outcome;
    do outcome = session.step(1 << 24); while (outcome.kind === 'yield');
    expect(outcome.kind, JSON.stringify(outcome)).toBe('wait');
    const atStart = session.memoryReport().run;
    compact = session.compactSnapshot();
    peakAtStart = atStart.peakBytes;
    wasmAtStart = atStart.wasmMemoryBytes;
  }

  const serve = async (limit: number) => {
    using restored = await restore({ ...linux, host: host(), snapshot: { format: compact.format, head: compact.head }, pageSource: stored.compactPageSource(compact), residentLimitBytes: limit });
    const atRestore = restored.memoryReport().run.wasmMemoryBytes;
    const stop = new AbortController(), driving = drive(restored, { signal: stop.signal });
    const answers: string[] = [];
    let pagesTouched: number;
    try {
      const request = async (pathname: string, body: string) => (await fetchGuest(restored, 8080, pathname, body)).text();
      answers.push(await request('/hello', 'abc'));
      pagesTouched = restored.pageSourceTotals()!.pagesBroughtIn;
      for (let i = 0; i < 50; i++) answers.push(await request(`/n/${i}`, 'ab'));
    } finally {
      stop.abort();
      await expect(driving).rejects.toMatchObject({ name: 'AbortError' });
    }
    const totals = restored.pageSourceTotals()!, wasmAtEnd = restored.memoryReport().run.wasmMemoryBytes;
    return { atRestore, pagesTouched, wasmAtEnd, totals, answers };
  };
  const unlimited = await serve(0);
  const limit = Math.floor(unlimited.totals.residentPeakBytes / 2 / MiB) * MiB;
  const under = await serve(limit);
  const measured = { peakAtStart, wasmAtStart, stored: compact.head.length + compact.groups.length, atRestore: unlimited.atRestore, pagesTouched: unlimited.pagesTouched, wasmAtEnd: unlimited.wasmAtEnd, limit, residentPeak: under.totals.residentPeakBytes, wasmAtEndLimited: under.wasmAtEnd };
  return { measured, free: unlimited, limited: under };
}
