// Serves the checks of guest threads on workers (index.html) to a browser, and with --browser drives one browser through them headless.
//
//   node packages/linux/test/browser/serve.ts                  serve, print the URL to open, and print each result the page posts
//   node packages/linux/test/browser/serve.ts --browser <path> start the browser at <path> headless, exit 0 when every check passed
//
// It serves the repository on 127.0.0.1 with Cross-Origin-Opener-Policy: same-origin and Cross-Origin-Embedder-Policy: require-corp, and the same
// files without them under /plain/, where the page starts. A browser cannot resolve bare specifiers in a module worker, so the @armuser/* imports of
// the JavaScript it serves are rewritten to the files that the exports of the packages name. It needs the wasm32 build: the packages' dist/ and
// build/guests/threads.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const REPO = fileURLToPath(new URL('../../../../', import.meta.url));
const PAGE = '/packages/linux/test/browser/index.html';
const PLAIN = '/plain';
const TIMEOUT_MS = 300000;
const TYPES: Record<string, string> = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.wasm': 'application/wasm' };
const ISOLATION = { 'cross-origin-opener-policy': 'same-origin', 'cross-origin-embedder-policy': 'require-corp' };

// The URL path of the file that `@armuser/<name><sub>` names, through the exports of packages/<name>/package.json.
function resolve(name: string, sub: string): string {
  const { exports } = JSON.parse(fs.readFileSync(path.join(REPO, 'packages', name, 'package.json'), 'utf8')) as { exports: Record<string, string | { default: string }> };
  const target = exports[`.${sub}`];
  if (target === undefined) throw new Error(`@armuser/${name}${sub} is not exported`);
  return `/packages/${name}/${(typeof target === 'string' ? target : target.default).replace(/^\.\//, '')}`;
}
const rewrite = (source: string, prefix: string): string =>
  source.replace(/(\bfrom\s*|\bimport\s*\(?\s*)(['"])@armuser\/([a-z-]+)((?:\/[^'"]*)?)\2/g, (_, head: string, q: string, name: string, sub: string) => `${head}${q}${prefix}${resolve(name, sub)}${q}`);

function serve(onResult: (result: { pass?: boolean }) => void): http.Server {
  return http.createServer((req, res) => {
    const url = new URL(req.url ?? '/', 'http://localhost');
    if (req.method === 'POST' && url.pathname === '/result') {
      const chunks: Buffer[] = [];
      req.on('data', (c: Buffer) => chunks.push(c));
      req.on('end', () => {
        res.end();
        try {
          onResult(JSON.parse(Buffer.concat(chunks).toString('utf8')) as { pass?: boolean });
        } catch (e) {
          console.error(`a result that is not JSON: ${String(e)}`);
        }
      });
      return;
    }
    const plain = url.pathname.startsWith(`${PLAIN}/`);
    const prefix = plain ? PLAIN : '';
    const file = path.join(REPO, decodeURIComponent(url.pathname.slice(prefix.length)));
    const headers = { 'cache-control': 'no-store', ...(plain ? {} : ISOLATION) };
    if (req.method !== 'GET' || !file.startsWith(REPO) || !fs.statSync(file, { throwIfNoEntry: false })?.isFile()) {
      res.writeHead(404, headers).end();
      return;
    }
    const type = TYPES[path.extname(file)] ?? 'application/octet-stream';
    try {
      const body = type.startsWith('text/javascript') ? rewrite(fs.readFileSync(file, 'utf8'), prefix) : fs.readFileSync(file);
      res.writeHead(200, { ...headers, 'content-type': type }).end(body);
    } catch (e) {
      res.writeHead(500, headers).end(String(e));
    }
  });
}

const at = process.argv.indexOf('--browser');
const browser = at < 0 ? undefined : process.argv[at + 1];
if (at >= 0 && !browser) throw new TypeError('--browser takes the path of a Chrome or Chromium executable');

let finish: (result: { pass?: boolean }) => void = (result) => console.log(JSON.stringify(result, null, 2));
const server = serve((result) => finish(result));
await new Promise<void>((done) => server.listen(0, '127.0.0.1', done));
const { port } = server.address() as { port: number };
const start = `http://127.0.0.1:${port}${PLAIN}${PAGE}`;

if (browser === undefined) {
  console.log(`open ${start}`);
} else {
  const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-browser-'));
  const child = spawn(browser, ['--headless=new', `--user-data-dir=${profile}`, '--no-first-run', '--no-default-browser-check', start], { stdio: 'ignore' });
  const result = await new Promise<{ pass?: boolean } | undefined>((done) => {
    const timer = setTimeout(() => done(undefined), TIMEOUT_MS);
    finish = (r) => {
      clearTimeout(timer);
      done(r);
    };
    child.on('exit', (code, signal) => {
      clearTimeout(timer);
      console.error(`the browser exited (${code ?? signal}) before the page posted a result`);
      done(undefined);
    });
  });
  child.removeAllListeners('exit');
  child.kill();
  await new Promise((done) => (child.exitCode !== null || child.signalCode !== null ? done(undefined) : child.once('exit', done)));
  server.close();
  fs.rmSync(profile, { recursive: true, force: true });
  console.log(result === undefined ? `no result within ${TIMEOUT_MS} ms` : JSON.stringify(result, null, 2));
  process.exitCode = result?.pass === true ? 0 : 1;
}
