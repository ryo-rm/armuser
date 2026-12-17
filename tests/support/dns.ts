// The DNS server of the tests that resolve names (RFC 1035): a table of names, and the answer to one query.
import dgram from 'node:dgram';
import net from 'node:net';
import { bind, close, listen } from './net.ts';

/** The address the guest's /etc/resolv.conf names, and the address the names resolve to (both in the network that RFC 5737 reserves for documentation). */
export const RESOLVER = '192.0.2.53', PEER = '192.0.2.1';

/** The names the DNS server knows. "many" has more addresses than a datagram of 512 bytes holds. */
export const NAMES: Record<string, { A: string[]; AAAA?: string[] }> = {
  'db.example.test': { A: [PEER], AAAA: ['2001:db8::1'] },
  'four.example.test': { A: [PEER] },
  'many.example.test': { A: Array.from({ length: 40 }, (_, i) => `198.51.100.${i + 1}`) },
};

// The eight groups of an IPv6 address written with one "::".
function groups(text: string): number[] {
  const [head, tail] = text.split('::').map((part) => (part === '' ? [] : part.split(':').map((w) => parseInt(w, 16)))) as [number[], number[]];
  return [...head, ...new Array<number>(8 - head.length - tail.length).fill(0), ...tail];
}

/**
 * The answer to one query: the addresses of the table for an A or an AAAA question, no records for another type of a name it knows, and NXDOMAIN for a name it
 * does not. An answer longer than `limit` bytes has no records and the TC bit, which sends a resolver to the stream.
 */
export function answerOf(query: Uint8Array, limit = Infinity): Buffer {
  let at = 12;
  const labels: string[] = [];
  while (query[at] !== 0) {
    labels.push(Buffer.from(query.subarray(at + 1, at + 1 + query[at]!)).toString('latin1'));
    at += 1 + query[at]!;
  }
  const type = query[at + 1]! << 8 | query[at + 2]!, question = query.subarray(12, at + 5);
  const known = NAMES[labels.join('.').toLowerCase()];
  const addresses = (type === 1 ? known?.A : type === 28 ? known?.AAAA : undefined) ?? [];
  const records = addresses.map((text) => {
    const data = net.isIPv4(text) ? Buffer.from(text.split('.').map(Number)) : Buffer.from(groups(text).flatMap((w) => [w >> 8, w & 255]));
    return Buffer.concat([Buffer.from([0xc0, 12, 0, type, 0, 1, 0, 0, 0, 60, 0, data.length]), data]);   // the name of the question, IN, 60 seconds
  });
  const whole = (flags: number, list: Buffer[]) => Buffer.concat([Buffer.from([query[0]!, query[1]!, 0x81 | flags, known ? 0x80 : 0x83, 0, 1, 0, list.length, 0, 0, 0, 0]), question, ...list]);
  const answer = whole(0, records);
  return answer.length > limit ? whole(2, []) : answer;
}

/**
 * The DNS server of the tests on this machine: over datagrams an answer of at most 512 bytes, over a stream the whole answer after two bytes of length.
 * `asked` receives "datagram" or "stream" for each query. `stop` closes both sockets.
 */
export async function startDns(asked: string[] = []): Promise<{ udpPort: number; tcpPort: number; stop: () => Promise<void> }> {
  const udp = dgram.createSocket('udp4');
  udp.on('message', (query, from) => {
    asked.push('datagram');
    udp.send(answerOf(query, 512), from.port, from.address);
  });
  const tcp = net.createServer((socket) => {
    let got = Buffer.alloc(0);
    socket.on('error', () => {});
    socket.on('data', (bytes: Buffer) => {
      got = Buffer.concat([got, bytes]);
      while (got.length >= 2 && got.length >= 2 + got.readUInt16BE(0)) {
        asked.push('stream');
        const answer = answerOf(got.subarray(2, 2 + got.readUInt16BE(0)));
        got = got.subarray(2 + got.readUInt16BE(0));
        socket.write(Buffer.concat([Buffer.from([answer.length >> 8, answer.length & 255]), answer]));
      }
    });
  });
  const stop = async () => { await Promise.all([close(udp), close(tcp)]); };
  try {
    return { udpPort: await bind(udp), tcpPort: await listen(tcp), stop };
  } catch (error) {
    await stop();
    throw error;
  }
}
