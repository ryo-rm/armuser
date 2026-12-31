import { assert, expect } from 'vitest';
import { readFileSync } from 'node:fs';

const file = process.env.ARMUSER_CORE_MODULE;
assert.isDefined(file);
export const coreFile = file;
export const jit = process.env.ARMUSER_JIT === '1' ? { threshold: 0 } : undefined;
export const refusal = { code: 'ERR_ARMUSER_UNIMPL' };
const malformed = { code: 'ERR_ARMUSER_MODULE', message: expect.stringContaining('no custom section armuser.aot') };
export const invalid = { aot: [new WebAssembly.Module(readFileSync(coreFile))] };
export const recording = { aotRecord: () => assert.fail() };
export const incompatible = jit ? malformed : refusal;
