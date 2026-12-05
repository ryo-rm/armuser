// The files the package ships, as a worker or a bundler gets them: each is an import (a compiled module, bytes) that the runtime resolves from the package's own files,
// so the user imports nothing but the package and the add-on. The .bin files are what Wrangler and workerd take as bytes by their names.
import module from '@armuser/linux/armuser_linux.wasm';
import { moduleFingerprint } from '@armuser/linux/fingerprint';
import elf from './armuser_ffi_musl.elf.bin';
import libc from './ld-musl-aarch64.so.1.bin';
import nodeApi from './libnode_api.so.bin';
import type { Parts } from './loader.js';

export const parts = async (): Promise<Parts> => ({ module, fingerprint: moduleFingerprint, elf: new Uint8Array(elf), libc: new Uint8Array(libc), nodeApi: new Uint8Array(nodeApi) });
