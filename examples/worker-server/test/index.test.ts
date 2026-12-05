// The worker as a request meets it: the guest is a busybox `nc` server whose script answers each request, restored from the snapshot that test/setup.ts
// stored in the assets once per isolate.
import { env } from 'cloudflare:workers';
import { describe, expect, test } from 'vitest';
import worker from '../src/index';

const get = async (pathname: string) => {
  const response = await worker.fetch(new Request(`https://example.com${pathname}`), env);
  return { status: response.status, body: await response.text() };
};

describe('a GET', () => {
  test.each([
    ['/', '<h1>served by a shell script</h1>\n'],
    ['/index.html', '<h1>served by a shell script</h1>\n'],
    ['/odd', '<p>odd name</p>\n'],
  ])('of %s answers 200 with the file the script serves', async (pathname, body) => {
    expect(await get(pathname)).toEqual({ status: 200, body });
  });

  test('of a file the guest does not have answers its 404', async () => {
    expect((await get('/missing')).status).toBe(404);
  });

  test.each([
    ['/created', 'created at boot\n'],
    ['/changed', 'after boot\n'],
    ['/moved', 'moved at boot\n'],
    ['/boot-fd', 'second line\n'],
  ])('of %s reads the file the server prepared before it listened', async (pathname, body) => {
    expect(await get(pathname)).toEqual({ status: 200, body });
  });

  test.each(['/original', '/obsolete'])('of %s answers 404 after the server removed the name at boot', async (pathname) => {
    expect((await get(pathname)).status).toBe(404);
  });

  test('of a command that prints 3000 lines answers them byte for byte', async () => {
    expect(await get('/seq')).toEqual({ status: 200, body: `${Array.from({ length: 3000 }, (_, i) => i + 1).join('\n')}\n` });
  });

  test('is served by the same guest each time: a file it wrote stays for the next request', async () => {
    const first = await get('/count'), second = await get('/count');
    expect([first, second]).toEqual([{ status: 200, body: 'count 1\n' }, { status: 200, body: 'count 2\n' }]);
  });
});
