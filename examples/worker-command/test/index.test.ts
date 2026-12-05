// The worker as a request meets it: each request runs busybox sha256sum on its body in a fresh guest, and the response is what the command printed.
import { env } from 'cloudflare:workers';
import { describe, expect, test } from 'vitest';
import worker from '../src/index';

const sha256 = async (body: string) => Array.from(new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode(body))), (b) => b.toString(16).padStart(2, '0')).join('');
const post = (body: string) => worker.fetch(new Request('https://example.com/', { method: 'POST', body }), env);

describe('a POST', () => {
  test.each([
    ['a line', 'hello\n'],
    ['100 000 bytes', 'x'.repeat(100000)],
  ])('of %s answers 200 with the SHA-256 of the body as sha256sum prints it', async (_, body) => {
    const response = await post(body);
    expect([response.status, new TextDecoder().decode(await response.arrayBuffer())]).toEqual([200, `${await sha256(body)}  -\n`]);
  });
});
