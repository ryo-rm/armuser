import type { BrowserCommandContext } from 'vitest/node';
import type { Page } from 'playwright';
import type { AttachProbe } from './session.ts';

type PageProbe = AttachProbe & { pageIsolated: boolean };

declare module 'vitest/browser' {
  interface BrowserCommands {
    nonIsolatedAttach(dir: string): Promise<PageProbe>;
  }
}

export async function nonIsolatedAttach({ context, page }: BrowserCommandContext, dir: string): Promise<PageProbe> {
  const plain: Page = await context.newPage();
  try {
    const url = new URL('/test/browser/plain.html', page.url()).href;
    await plain.route(url, (route) => route.fulfill({ contentType: 'text/html', body: '<!doctype html><title>Attach without isolation</title>' }));
    const headers = (await plain.goto(url))?.headers();
    if (!headers || 'cross-origin-opener-policy' in headers || 'cross-origin-embedder-policy' in headers) {
      throw new Error('expected a document response without COOP or COEP');
    }
    return await plain.evaluate(async (buildDir) => {
      const client = new URL('./client.ts', location.href).href;
      const { inWorker }: typeof import('./client.ts') = await import(client);
      return { pageIsolated: crossOriginIsolated, ...await inWorker({ dir: buildDir, workers: 'non-isolated' }) };
    }, dir);
  } finally {
    await plain.close();
  }
}
