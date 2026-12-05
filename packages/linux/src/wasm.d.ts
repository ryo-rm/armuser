// The type of `import module from '@armuser/linux/armuser_linux.wasm'`.

/**
 * The plain module, compiled, as the bundlers and runtimes of workers give an imported .wasm file (workerd, Wrangler, `cf`): pass it as `module`,
 * with `moduleFingerprint` of `@armuser/linux/fingerprint`. Node gives no such import: read the file there (`import.meta.resolve` of the same name).
 */
declare const module: WebAssembly.Module;
export default module;
