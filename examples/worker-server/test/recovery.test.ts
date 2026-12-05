import { env } from 'cloudflare:workers';
import { expect, test } from 'vitest';
import worker from '../src/index';

test('a failed snapshot page ends the request and the next request restores a working server', async () => {
  let failed = false, restores = 0;
  const assets: Fetcher = {
    async fetch(input) {
      const path = new URL(input instanceof Request ? input.url : input).pathname;
      if (path === '/guest.json') restores++;
      if (!failed && path.endsWith('/part-0.bin')) {
        failed = true;
        return new Response(null, { status: 503 });
      }
      return env.ASSETS.fetch(input);
    },
    connect: (...args) => env.ASSETS.connect(...args),
  };
  const request = () => worker.fetch(new Request('https://example.com/'), { ASSETS: assets });
  const first = await request();
  expect(first.status).toBe(502);
  expect(await first.text()).toContain('part-0.bin answered 503');
  const next = await request();
  expect(next.status).toBe(200);
  expect(await next.text()).toBe('<h1>served by a shell script</h1>\n');
  expect(restores).toBe(2);
});
