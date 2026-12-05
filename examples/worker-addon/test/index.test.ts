// The worker as a request meets it, bundled for workerd: the package `@armuser/node-api` as its exports map gives it to a bundle (`dist/index.js`, the entry for workers and bundlers, not the Node entry `dist/index.node.js`), with the module of
// @armuser/linux and the .bin files it imports, and the arm64 Linux musl build of @node-rs/argon2 (src/argon2.bin), unmodified, loaded by loadAddon.
import { describe, expect, test } from 'vitest';
import worker from '../src/index';

const get = async (url: string) => {
  const response = await worker.fetch(new Request(`https://example.com${url}`));
  return [response.status, await response.text()];
};
// The hash of 'correct horse' that packages/node-api/test/argon2.test.ts expects of the add-on on Node.
const HASH = '$argon2id$v=19$m=1024,t=2,p=1$AAECAwQFBgcICQoLDA0ODw$dyN7iiF9/XdplhfjiTgX+fohW/+IGEnzwAcVTaC0eI0';
const q = encodeURIComponent;

describe('GET /argon2', () => {
  test('/hash answers the hash that the add-on makes on Node', async () => {
    expect(await get('/argon2/hash?password=correct%20horse')).toEqual([200, HASH]);
  });

  test('/verify answers true for the password of a hash', async () => {
    expect(await get(`/argon2/verify?password=correct%20horse&hash=${q(HASH)}`)).toEqual([200, 'true']);
  });

  test('/verify answers false for another password', async () => {
    expect(await get(`/argon2/verify?password=wrong&hash=${q(HASH)}`)).toEqual([200, 'false']);
  });

  test('/async answers the hash that the promise form of the add-on resolves with, with no call of pump: the hash that the synchronous form makes', async () => {
    const [, sync] = await get('/argon2/hash?password=x&m=64');
    expect(await get('/argon2/async?password=x')).toEqual([200, sync]);
    expect(sync).toMatch(/^\$argon2id\$v=19\$m=64,/);
  });

  test('/unload ends the guest, and the next request loads the add-on again', async () => {
    expect(await get('/argon2/unload')).toEqual([200, 'unloaded']);
    expect(await get('/argon2/hash?password=correct%20horse')).toEqual([200, HASH]);
  });

  test('/unload ends a pending /async request', async () => {
    const pending = get('/argon2/async?password=x');
    expect(await get('/argon2/unload')).toEqual([200, 'unloaded']);
    const [status, error] = await pending;
    expect(status).toBe(500);
    expect(error).toContain('the guest was closed');
  });

  test('an invalid argument leaves a concurrent hash running', async () => {
    const [status, hash] = await get('/argon2/hash?password=x&m=64');
    expect(status).toBe(200);
    const pending = get('/argon2/async?password=x');
    expect((await get('/argon2/hash?password=x&m=0'))[0]).toBe(500);
    expect(await pending).toEqual([200, hash]);
  });

  test('/unload still reaches the same guest after an invalid argument', async () => {
    const pending = get('/argon2/async?password=x');
    const invalid = get('/argon2/hash?password=x&m=0');
    const unload = get('/argon2/unload');
    expect((await invalid)[0]).toBe(500);
    expect(await unload).toEqual([200, 'unloaded']);
    expect((await pending)[0]).toBe(500);
  });

  test('an older request cannot discard the replacement guest', { timeout: 30000 }, async () => {
    // Load the first guest before scheduling the race. An unrecognized route loads it without hashing.
    expect(await get('/missing')).toEqual([404, 'no such route']);
    const old = get('/argon2/async?password=x');
    const unload = get('/argon2/unload');
    // Let the unload handler clear the old guest, then start its replacement before the older request answers.
    await Promise.resolve();
    const replacement = get('/argon2/async?password=y');
    expect(await unload).toEqual([200, 'unloaded']);
    expect(await old).toEqual([500, expect.stringContaining('the guest was closed')]);
    expect(await get('/argon2/unload')).toEqual([200, 'unloaded']);
    expect(await replacement).toEqual([500, expect.stringContaining('the guest was closed')]);
  });
});
