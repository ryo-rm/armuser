import { fileURLToPath } from 'node:url';

export function jitBuild(env: NodeJS.ProcessEnv) {
  return {
    dir: env.ARMUSER_JIT_DIR || fileURLToPath(new URL('../../build/wasm32/jit', import.meta.url)),
    float: env.ARMUSER_JIT_FLOAT === '1', relaxed: env.ARMUSER_JIT_RELAXED === '1',
    other: env.ARMUSER_JIT_OTHER || '', soak: Number(env.ARMUSER_JIT_SOAK ?? 1),
  };
}

declare module 'vitest' {
  interface ProvidedContext {
    browserBuild: { width: 'wasm32' | 'wasm64'; dir: string; compiled: boolean };
    modulePath: string;
    compiled: boolean;
    jitDir: string;
    threadsCores: number;
    jit: ReturnType<typeof jitBuild>;
    standalone: { module: string; linked: string; wide: boolean };
    consumer: { program: string; kind: string };
    threadBundles: { program: string; output: string; other?: string };
    across: { run: string; build: string; ext: string; programs: string };
  }
}

export const timeouts = { testTimeout: 120_000, hookTimeout: 120_000 };
export const unit = {
  ...timeouts,
  name: 'unit', include: ['test/*.test.ts'],
  typecheck: { enabled: true, tsconfig: 'test/tsconfig.json', include: ['test/*.test-d.ts'] },
};
export const jit = { ...timeouts, name: 'jit', exclude: ['test/jit/workerd.test.ts'], include: ['test/jit/**/*.test.ts'], testTimeout: 600_000 };
export const integration = { ...timeouts, name: 'integration', include: ['test/integration/**/*.test.{ts,mjs}'], testTimeout: 300_000 };
export const browser = { ...timeouts, name: 'browser', include: ['test/browser/*.test.ts'], testTimeout: 300_000 };
export const workerd = { ...timeouts, name: 'workerd', include: ['test/jit/workerd.test.ts'], globalSetup: ['./test/jit/workerd_setup.ts'], testTimeout: 900_000 };
export const workerdWorker = {
  remoteBindings: false,
  miniflare: { compatibilityDate: '2026-12-01', compatibilityFlags: ['nodejs_compat'], modulesRules: [{ type: 'CompiledWasm' as const, include: ['**/*.wasm'] }] },
};
