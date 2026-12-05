import { bindings, defineConfig } from 'cf/config';

// The directory of the assets is a build setting: wrangler.config.ts.
export default defineConfig({
  worker: {
    name: 'armuser-worker-server',
    compatibilityDate: '2026-12-01',
    entrypoint: 'src/index.ts',
    assets: {
      // The assets are the guest's files and memory, which only the worker reads: every request goes to the worker.
      runWorkerFirst: true,
      // A file of the guest is fetched by its own path, never redirected to its directory.
      htmlHandling: 'none',
    },
    env: {
      ASSETS: bindings.assets(),
    },
  },
});
