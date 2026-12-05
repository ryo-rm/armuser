// A native Node add-on in a worker: the arm64 Linux musl build of @node-rs/argon2, unmodified, called from the requests. The add-on's bytes are an import (src/argon2.bin, which
// `npm run assets -- ADDON` copies there; Wrangler imports a .bin file as bytes), and loadAddon of @armuser/node-api runs them in a guest of the worker's isolate and gives the add-on's
// exports, as require() of the add-on would. The platform runs no native code of its own: the add-on's machine code runs in the guest.
//
// Limits, so that the example stays small:
// - The routes are those of the add-on's functions that the example calls: hash, verify and the promise form of hash, and /argon2/unload, which ends the guest so that the next request loads the add-on again.
// - The guest is shared by the requests of an isolate, and each of its calls runs to its end before another begins.
import { loadAddon, unloadAddon } from '@armuser/node-api';
import addonBytes from './argon2.bin';

// What the add-on exports that this worker calls.
interface Argon2 {
  hashSync(password: string, options: { memoryCost: number; timeCost: number; parallelism: number; salt: Uint8Array }): string;
  verifySync(hash: string, password: string): boolean;
  hash(password: string, options: { memoryCost: number; timeCost: number; parallelism: number; salt: Uint8Array }): Promise<string>;
}

const salt = Uint8Array.from({ length: 16 }, (_, i) => i);
const text = (body: string, status = 200) => new Response(body, { status, headers: { 'content-type': 'text/plain; charset=utf-8' } });

let loaded: Promise<Argon2> | undefined;

export default {
  async fetch(request) {
    const url = new URL(request.url), q = url.searchParams;
    const loading = loaded ??= loadAddon(addonBytes) as Promise<Argon2>;
    let argon2: Argon2 | undefined;
    try {
      argon2 = await loading;
      switch (url.pathname) {
        case '/argon2/hash': return text(argon2.hashSync(q.get('password')!, { memoryCost: Number(q.get('m') ?? 1024), timeCost: 2, parallelism: 1, salt }));
        case '/argon2/verify': return text(String(argon2.verifySync(q.get('hash')!, q.get('password')!)));
        case '/argon2/async': return text(await argon2.hash(q.get('password')!, { memoryCost: 64, timeCost: 2, parallelism: 1, salt }));
        case '/argon2/unload':
          if (loaded === loading) { unloadAddon(argon2); loaded = undefined; }
          return text('unloaded');
        default: return text('no such route', 404);
      }
    } catch (e) {
      // Argon2 reports invalid request arguments with InvalidArg. Other failures retire this guest so the next request can retry.
      if (loaded === loading && (!argon2 || (e as { code?: string } | null)?.code !== 'InvalidArg')) {
        loaded = undefined;
        if (argon2) unloadAddon(argon2);
      }
      return text(`${(e as Error)?.stack ?? e}`, 500);
    }
  },
} satisfies ExportedHandler;
