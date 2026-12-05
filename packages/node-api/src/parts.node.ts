// The files the package ships, as Node gets them: read from the installed packages at the first loadAddon (the module of @armuser/linux is a file of that package).
import fs from 'node:fs/promises';
import type { Parts } from './loader.js';

const read = async (url: URL): Promise<Uint8Array> => new Uint8Array(await fs.readFile(url));
let loaded: Promise<Parts> | undefined;

export const parts = (): Promise<Parts> => (loaded ??= Promise.all([
  read(new URL(import.meta.resolve('@armuser/linux/armuser_linux.wasm'))),
  read(new URL('./armuser_ffi_musl.elf.bin', import.meta.url)),
  read(new URL('./ld-musl-aarch64.so.1.bin', import.meta.url)),
  read(new URL('./libnode_api.so.bin', import.meta.url)),
]).then(([module, elf, libc, nodeApi]) => ({ module, elf, libc, nodeApi })));
