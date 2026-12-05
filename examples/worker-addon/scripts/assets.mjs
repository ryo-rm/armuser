// npm run assets -- ADDON: copies the Node add-on file ADDON (built for arm64 Linux with musl) to src/argon2.bin, which src/index.ts imports.
import fs from 'node:fs';

const [addon] = process.argv.slice(2);
if (!addon) throw new Error('usage: npm run assets -- ADDON');
fs.copyFileSync(addon, new URL('../src/argon2.bin', import.meta.url));
