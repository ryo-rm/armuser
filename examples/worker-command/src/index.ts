import { Hono } from 'hono';
import { spawn } from '@armuser/linux/host-memory';
import { readRoot } from '@armuser/linux/assets';
import module from '@armuser/linux/armuser_linux.wasm';

const app = new Hono<{ Bindings: { ASSETS: Fetcher } }>();

app.post('/', async (c) => {
  const [input, output] = await Promise.all([readRoot(c.env.ASSETS), readRoot(c.env.ASSETS)]);
  const pipe = new TransformStream<Uint8Array, Uint8Array>();
  const upload = c.req.raw.body?.pipeTo(pipe.writable).then(() => true, () => false);
  const sort = spawn({ ...input, module, budget: 5e8, argv: ['/bin/busybox', 'sort'], stdin: upload ? pipe.readable : undefined });
  const count = spawn({ ...output, module, budget: 5e8, argv: ['/bin/busybox', 'uniq', '-c'], stdin: sort.stdout });
  const [sorted, counted, body] = await Promise.all([sort.outcome, count.outcome, new Response(count.stdout).arrayBuffer()]);
  if (sorted.kind === 'yield' || counted.kind === 'yield') return c.text('Command budget exhausted', 503);
  if (upload && !await upload) return c.text('Upload failed', 500);
  if (sorted.kind !== 'exit' || sorted.code !== 0 || counted.kind !== 'exit' || counted.code !== 0) return c.text('Command failed', 500);
  return c.body(body);
});

export default app;
