// The module the package ships, as the tests of the package load it: the Node host finds armuser_linux.wasm through the exports map of the package
// (moduleOptions), and the tests share one compiled module, so that each run instantiates it and none compiles it again.
import { moduleOptions } from '@armuser/linux/host-node';

let compiled: Promise<WebAssembly.Module> | undefined;

/** armuser_linux.wasm of the package, compiled once for the test file. */
export function shippedModule(): Promise<WebAssembly.Module> {
  compiled ??= WebAssembly.compile(moduleOptions().module as BufferSource);
  return compiled;
}
