// The declarations of the package as an embedder writes against them: the compiler checks these files, and nothing here runs.
import { describe, expectTypeOf, test } from 'vitest';
import { ArmuserError, loadCore, packAot, readAot, type AotHeader, type AotIndex, type AotPage, type ArmuserErrorCode, type Core, type CoreEvent, type Cpu, type Engine, type JitStats } from '@armuser/core';

describe('loadCore', () => {
  test('takes bytes, a URL, a Response or a compiled module, and the slots of compiled code of the instance, and promises a Core', () => {
    expectTypeOf(loadCore).parameter(0).toEqualTypeOf<{ module: ArrayBuffer | ArrayBufferView | string | URL | Response | WebAssembly.Module; jitSlots?: number }>();
    expectTypeOf(loadCore).returns.resolves.toEqualTypeOf<Core>();
  });

  test('does not take a call without a module', () => {
    // @ts-expect-error the module is required
    void loadCore({});
  });
});

describe('compiled code', () => {
  test('is an option of an engine, not of the loader', () => {
    expectTypeOf<Parameters<Core['newEngine']>[0]>().toEqualTypeOf<
      | {
          architecture?: 'aarch64' | 'aarch32';
          features?: bigint | string[];
          codeChunkInsns?: number;
          jit?: { threshold?: number; maxCodeBytes?: number; groupPages?: boolean };
          aot?: WebAssembly.Module[];
          aotRecord?: (page: AotPage) => void;
        }
      | undefined
    >();
    // @ts-expect-error the loader takes no setting of compiled code, only the slots of the instance
    void loadCore({ module: new ArrayBuffer(8), jit: { threshold: 0 } });
  });

  test('an engine counts it in numbers', () => {
    expectTypeOf<Engine['jitStats']>().returns.toEqualTypeOf<JitStats>();
    expectTypeOf<JitStats['codeBytes']>().toEqualTypeOf<number>();
    expectTypeOf<JitStats['pagesNoSlot']>().toEqualTypeOf<number>();
    expectTypeOf<AotPage['base']>().toEqualTypeOf<bigint>();
  });

  test('is packed from recorded pages into bytes, and read back from a compiled module', () => {
    expectTypeOf(packAot).toEqualTypeOf<(pages: AotPage[], options?: { maxPages?: number; maxBytes?: number }) => Uint8Array[]>();
    expectTypeOf(readAot).returns.toEqualTypeOf<AotIndex>();
    expectTypeOf<Engine['aotHeader']>().returns.toEqualTypeOf<AotHeader>();
    expectTypeOf<Engine['aotInstall']>().parameters.toEqualTypeOf<[WebAssembly.Module[]]>();
  });
});

describe('an event', () => {
  test('narrows on kind to the members of that kind', () => {
    expectTypeOf<Extract<CoreEvent, { kind: 'syscall' }>>().toEqualTypeOf<{ kind: 'syscall'; imm: number }>();
    expectTypeOf<Extract<CoreEvent, { kind: 'breakpoint' }>>().toEqualTypeOf<{ kind: 'breakpoint'; addr: bigint }>();
  });

  test('is what a run returns', () => {
    expectTypeOf<Cpu['run']>().returns.toEqualTypeOf<CoreEvent>();
  });
});

describe('the addresses and registers', () => {
  test('a register is read as a bigint and written as a number or a bigint', () => {
    expectTypeOf<Cpu['state']['x']>().returns.toEqualTypeOf<bigint>();
    expectTypeOf<Cpu['state']['setX']>().parameter(1).toEqualTypeOf<number | bigint>();
  });

  test('an address of an engine is a number or a bigint, never a string', () => {
    expectTypeOf<Engine['read']>().parameter(0).toEqualTypeOf<number | bigint>();
  });
});

// The set of codes is open: a later release adds codes, so the member is a string and the codes of this release are assignable to it.
test('the code of an ArmuserError is a string that takes each code of the package', () => {
  expectTypeOf<ArmuserError['code']>().toBeString();
  expectTypeOf<ArmuserErrorCode>().toExtend<ArmuserError['code']>();
});

test('supports synchronous disposal', () => {
  expectTypeOf<Engine>().toExtend<Disposable>();
  expectTypeOf<Cpu>().toExtend<Disposable>();
});
