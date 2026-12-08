// publint.ts : `publint --strict` on the npm package it is run in, the second step of the `lint` script of @armuser/core and @armuser/linux.
// Their modules with compiled code (the exports ./armuser_core_jit.wasm, ./armuser_core_aot.wasm, ./armuser_linux_jit.wasm and ./armuser_linux_aot.wasm)
// are written into dist/ only by a wasm32 build with ARMUSER_COMPILED_MODULES (cmake/compiled_modules.cmake), which sets the variable of that name for
// this check. With OFF, publint's report that such an export names no file is left out; with ON, or with no variable, every report counts.
import { publint } from 'publint';
import { formatMessage } from 'publint/utils';

const off = process.env.ARMUSER_COMPILED_MODULES === 'OFF';
const { messages, pkg } = await publint({ pkgDir: process.cwd(), strict: true, pack: 'pnpm' });
const absentCompiled = (m: (typeof messages)[number]): boolean =>
  m.code === 'FILE_DOES_NOT_EXIST' && m.path[0] === 'exports' && /^\.\/armuser_(core|linux)_(jit|aot)\.wasm$/.test(String(m.path[1]));
const shown = messages.filter((m) => !(off && absentCompiled(m)));
for (const m of shown) process.stderr.write(`${m.type}: ${formatMessage(m, pkg) ?? m.code}\n`);
// As the command with --strict: a suggestion is shown and passes, a warning fails as an error does.
if (shown.some((m) => m.type !== 'suggestion')) process.exitCode = 1;
