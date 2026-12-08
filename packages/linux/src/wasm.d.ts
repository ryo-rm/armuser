// The type of `import module from '@armuser/linux/armuser_linux.wasm'`, and of the modules with compiled code, armuser_linux_jit.wasm and armuser_linux_aot.wasm.

/**
 * The plain module, compiled, as the bundlers and runtimes of workers give an imported .wasm file (workerd, Wrangler, `cf`): pass it as `module`,
 * with `moduleFingerprint` of `@armuser/linux/fingerprint`. Node gives no such import: read the file there (`import.meta.resolve` of the same name).
 * `armuser_linux_jit.wasm` (the compiler and the installer of code compiled ahead of time) and `armuser_linux_aot.wasm` (the installer alone) are the
 * plain module with compiled code (the options `jit`, `aot` and `aotRecord`); `moduleFingerprint` is not theirs: pass `jitModuleFingerprint` or `aotModuleFingerprint` of `@armuser/linux/fingerprint`.
 */
declare const module: WebAssembly.Module;
export default module;
