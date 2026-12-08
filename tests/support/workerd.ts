// A directory for `workerd test`: the JavaScript of the packages and of a test copied beside a worker entry, a capnp config over them and the WebAssembly modules to
// import, and the run of workerd on it (the tests of compiled code in workerd: packages/core/test/jit and packages/linux/test/jit). workerd compiles no module at run time,
// so the entry imports every WebAssembly module compiled already. Nothing is fetched and no account is used.
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createRequire } from 'node:module';
import { stripTypeScriptTypes } from 'node:module';
import os from 'node:os';
import path from 'node:path';

// Where the copies of the packages' files are, by the name an import uses.
const PACKAGES: Record<string, string> = {
  '@armuser/core': 'core/core.js', '@armuser/core/cpu_state': 'core/cpu_state.js', '@armuser/core/module_version': 'core/module_version.js',
  '@armuser/linux': 'linux/armuser.js', '@armuser/linux/host-memory': 'linux/host-memory/host.js', '@armuser/linux/fingerprint': 'linux/fingerprint.js',
};
const REPORT = 'workerd-report ';

export class WorkerdPackage {
  readonly dir = fs.mkdtempSync(path.join(os.tmpdir(), 'armuser-workerd-'));
  private readonly modules: string[] = [];
  private readonly wasm: string[] = [];

  /** `from` copied as `to`: the types of a .ts file stripped, its imports of the packages and of `./name.ts` pointed at the copies. */
  source(from: string, to: string): void {
    const text = fs.readFileSync(from, 'utf8');
    const out = (from.endsWith('.ts') ? stripTypeScriptTypes(text).replace(/from '(\.\/\w+)\.ts'/g, "from '$1.js'") : text).replace(/from '(@armuser\/[\w/-]+)'/g, (_, name: string) => {
      const target = PACKAGES[name];
      if (!target) throw new Error(`no copy of ${name} in workerd.ts`);
      const rel = path.relative(path.dirname(to), target);
      return `from '${rel.startsWith('.') ? rel : './' + rel}'`;
    });
    fs.mkdirSync(path.dirname(path.join(this.dir, to)), { recursive: true });
    fs.writeFileSync(path.join(this.dir, to), out);
    this.modules.push(`(name = "${to}", esModule = embed "${to}")`);
  }

  /** The files `entries` of the dist directory `from` and the files they import, under `to`. */
  dist(from: string, to: string, entries: string[]): void {
    const seen = new Set<string>();
    const todo = [...entries];
    for (let f = todo.pop(); f !== undefined; f = todo.pop()) {
      if (seen.has(f)) continue;
      seen.add(f);
      this.source(path.join(from, f), path.join(to, f));
      for (const m of fs.readFileSync(path.join(from, f), 'utf8').matchAll(/from '(\.[^']+)'/g)) todo.push(path.normalize(path.join(path.dirname(f), m[1])));
    }
  }

  /** A WebAssembly module the entry imports as `name`, from a file or bytes. */
  module(name: string, content: string | Uint8Array): void {
    if (typeof content === 'string') fs.copyFileSync(content, path.join(this.dir, `${name}.wasm`));
    else fs.writeFileSync(path.join(this.dir, `${name}.wasm`), content);
    this.wasm.push(name);
    this.modules.push(`(name = "${name}.wasm", wasm = embed "${name}.wasm")`);
  }

  /** A file the entry imports as an ArrayBuffer. */
  data(name: string, bytes: Uint8Array): void {
    fs.writeFileSync(path.join(this.dir, name), bytes);
    this.modules.push(`(name = "${name}", data = embed "${name}")`);
  }

  /** The entry: `body` is the JavaScript of an async function whose result, JSON, is the report; the WebAssembly modules and data are imported by name before it. */
  entry(imports: string, body: string): void {
    const names = this.wasm.map((w) => `import ${w} from './${w}.wasm';`).join('\n');
    fs.writeFileSync(path.join(this.dir, 'main.js'), `${imports}\n${names}\nexport default { async test() { console.log('${REPORT}' + JSON.stringify(await (async () => { ${body} })())); } };\n`);
    fs.writeFileSync(path.join(this.dir, 'config.capnp'), `using Workerd = import "/workerd/workerd.capnp";
const config :Workerd.Config = (services = [(name = "main", worker = .worker)]);
const worker :Workerd.Worker = (
  modules = [(name = "main.js", esModule = embed "main.js"), ${this.modules.join(', ')}],
  compatibilityDate = "${workerd().compatibilityDate}",
);
`);
  }

  /** Runs `workerd test` on the directory; throws with the whole output where it fails, else the report of the entry. */
  run(): unknown {
    const r = spawnSync(workerd().default, ['test', 'config.capnp'], { cwd: this.dir, encoding: 'utf8', timeout: 900_000, maxBuffer: 1 << 24 });
    const output = `${r.stdout}\n${r.stderr}`;
    if (r.status !== 0) throw new Error(`workerd test failed (status ${r.status}):\n${output}`);
    const line = output.split('\n').find((l) => l.includes(REPORT));
    if (line === undefined) throw new Error(`no report in the output of workerd:\n${output}`);
    return JSON.parse(line.slice(line.indexOf(REPORT) + REPORT.length));
  }

  remove(): void {
    fs.rmSync(this.dir, { recursive: true, force: true });
  }
}

function workerd(): { default: string; compatibilityDate: string } {
  return createRequire(import.meta.url)('workerd');
}
