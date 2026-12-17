// The Node-API on the host side, in JavaScript, for an add-on whose machine code runs in a guest. It is a user of @armuser/linux/ffi and of
// nothing below it: each function is a callback with the signature of its C declaration, the functions of the add-on are called as functions of the
// guest, and guest memory is read and written through the entry's memory (LP64: a napi_value, a pointer and a size_t are 8 bytes).
//
// A function below gets `r`, its arguments by class as the registers had them: r.x(i) is the i-th integer or pointer argument (a Number; r.xb(i) for
// one declared 64 bits wide, a BigInt; r.w(i) for one declared 32 bits wide) and r.d(i) the i-th floating-point argument.
//
// Values. A napi_value is an index into `handles`; a handle scope is a length of that array to cut back to. A callback from JavaScript opens a scope
// and closes it when the guest function returns. A reference is an entry of `refs` that holds its value strongly while its count is above 0 and
// through a WeakRef otherwise. An exception thrown while the guest runs is kept pending and thrown to the JavaScript caller when the guest function
// has returned, as node does it.
// Buffers. JavaScript memory is not guest memory: a buffer the guest asks the address of gets a copy in memory of the guest's C library for as long as
// it lives, copied in when the address is asked for and copied back when the guest function returns to JavaScript (see `pin`). A buffer is therefore
// shared at the boundaries of a call, not while both sides run, and it is held twice.

import type { Definition, GuestFunction, GuestMemory, GuestProcess } from '@armuser/linux/ffi';

/** A function of libnode_api.so as its table lists it; the definition is null for a declaration the generator did not understand. */
export interface FunctionInfo {
  name: string;
  definition: Definition | null;
}

/** What the entry reads and sets of the env of an add-on that loads. */
export interface Env {
  /** The napi_addon_register_func that napi_module_register named; 0 when none did. */
  registered: number;
  /** The version of Node-API the add-on asked for (node_api_module_get_api_version_v1); 8 when it asks for none. */
  apiVersion: number;
}

/** `trace` and `onUncaught` of the options of `start` of @armuser/node-api. */
export interface NodeApiOptions {
  trace?: ((name: string, status: number) => void) | null;
  onUncaught?: ((error: unknown) => void) | null;
  /** @internal */ selfDriving?: boolean;
}

// An argument as the callback of @armuser/linux/ffi gets it: a Number for a pointer, a size_t, an int32 or a double, a BigInt for an int64, a
// boolean for a bool.
type Arg = number | bigint | boolean;
// A function of the table: a napi_status, or nothing for napi_ok.
type Napi = (r: Arguments) => number | undefined;
type CodedError = Error & { code?: unknown };
// A global the lib of this project declares and that a runtime may lack.
type Maybe<K extends keyof typeof globalThis> = Partial<Pick<typeof globalThis, K>>;
type JsFunction = (...args: unknown[]) => unknown;
// Node's Buffer, where the runtime has it: this project has no Node types.
type NodeGlobal = { Buffer?: { from(buffer: ArrayBufferLike, byteOffset: number, length: number): Uint8Array } };
interface Finalizer { env: EnvImpl; cb: number; data: number; hint: number; tsfn?: Tsfn; release?: undefined }
// The memory of the guest's C library under a buffer, freed when the buffer is collected.
interface Release { release: number }
interface Hook { async?: boolean; fun: number; arg: number; handle?: number }
interface Scope { mark: number; slot?: number; escaped?: boolean }
interface Frame { self: unknown; args: unknown[]; data: number; target: Function | undefined }
interface Ref { count: number; strong: unknown; weak: WeakRef<object> | null; value: unknown }
interface Work { env: EnvImpl; execute: number; complete: number; data: number; state: 'new' | 'queued' | 'cancelled' }
interface Tsfn {
  id: number; env: EnvImpl; func: JsFunction | undefined; max: number; threads: number; finalizeData: number; finalize: number; context: number;
  callJs: number; queue: number[]; closing: boolean; finalized: boolean; scheduled: boolean; refed: boolean; aborted?: boolean; record?: Finalizer;
}
interface Pin { buffer: ArrayBufferLike; at: number }

const OK = 0, INVALID_ARG = 1, OBJECT_EXPECTED = 2, STRING_EXPECTED = 3, NAME_EXPECTED = 4, FUNCTION_EXPECTED = 5, NUMBER_EXPECTED = 6, BOOLEAN_EXPECTED = 7,
  ARRAY_EXPECTED = 8, GENERIC_FAILURE = 9, PENDING_EXCEPTION = 10, CANCELLED = 11, ESCAPE_CALLED_TWICE = 12, BIGINT_EXPECTED = 17, DATE_EXPECTED = 18, ARRAYBUFFER_EXPECTED = 19;
const MESSAGES = [null, 'Invalid argument', 'An object was expected', 'A string was expected', 'A string or symbol was expected', 'A function was expected', 'A number was expected',
  'A boolean was expected', 'An array was expected', 'Unknown failure', 'An exception is pending', 'The async work item was cancelled', 'napi_escape_handle already called on scope',
  'Invalid handle scope usage', 'Invalid callback scope usage', 'Thread-safe function queue is full', 'Thread-safe function handle is closing', 'A bigint was expected', 'A date was expected',
  'An arraybuffer was expected', 'A detachable arraybuffer was expected', 'Main thread would deadlock', 'External buffers are not allowed', 'Cannot run JavaScript'];
const NONE = Symbol('no exception');
// What a function checks before it does anything, as Node does: 'P' for a function that may run JavaScript (it fails with napi_pending_exception when an
// exception is pending), and the arguments, by their place among the integer and pointer arguments, that may not be NULL (napi_invalid_arg).
const CHECKS: Record<string, [string, number[]]> = {
  napi_add_async_cleanup_hook: ['', [1]],
  napi_add_env_cleanup_hook: ['', [1]],
  napi_add_finalizer: ['', [1,3]],
  napi_adjust_external_memory: ['', [2]],
  napi_async_destroy: ['', [1]],
  napi_async_init: ['', [2,3]],
  napi_call_function: ['P', [1]],
  napi_cancel_async_work: ['', [1]],
  napi_check_object_type_tag: ['P', []],
  napi_close_callback_scope: ['', [1]],
  napi_close_escapable_handle_scope: ['', [1]],
  napi_close_handle_scope: ['', [1]],
  napi_coerce_to_bool: ['P', [1,2]],
  napi_create_array: ['', [1]],
  napi_create_array_with_length: ['', [2]],
  napi_create_arraybuffer: ['P', [3]],
  napi_create_async_work: ['', [3,6]],
  napi_create_bigint_int64: ['', [2]],
  napi_create_bigint_uint64: ['', [2]],
  napi_create_bigint_words: ['P', [3,4]],
  napi_create_buffer: ['P', [3]],
  napi_create_buffer_copy: ['P', [4]],
  napi_create_dataview: ['P', [2,4]],
  napi_create_date: ['P', [1]],
  napi_create_double: ['', [1]],
  napi_create_error: ['', [2,3]],
  napi_create_external: ['P', [4]],
  napi_create_external_buffer: ['P', [5]],
  napi_coerce_to_number: ['P', [1,2]],
  napi_coerce_to_object: ['P', [1,2]],
  napi_coerce_to_string: ['P', [1,2]],
  napi_create_function: ['P', [3,5]],
  napi_create_int32: ['', [2]],
  napi_create_int64: ['', [2]],
  napi_create_object: ['', [1]],
  napi_create_promise: ['P', [1,2]],
  napi_create_range_error: ['', [2,3]],
  napi_create_reference: ['', [1,3]],
  napi_create_symbol: ['', [2]],
  napi_create_threadsafe_function: ['', [3,10]],
  napi_create_type_error: ['', [2,3]],
  napi_create_typedarray: ['P', [3,5]],
  napi_create_uint32: ['', [2]],
  napi_define_class: ['P', [3,7]],
  napi_define_properties: ['P', []],
  napi_delete_async_work: ['', [1]],
  napi_delete_element: ['P', []],
  napi_delete_property: ['P', [2]],
  napi_delete_reference: ['', [1]],
  napi_detach_arraybuffer: ['', [1]],
  napi_escape_handle: ['', [1,2,3]],
  napi_fatal_exception: ['P', [1]],
  napi_get_all_property_names: ['P', [5]],
  napi_get_and_clear_last_exception: ['', [1]],
  napi_get_array_length: ['P', [1,2]],
  napi_get_arraybuffer_info: ['', [1]],
  napi_get_boolean: ['', [2]],
  napi_get_buffer_info: ['', [1]],
  napi_get_cb_info: ['', [1]],
  napi_get_dataview_info: ['', [1]],
  napi_get_date_value: ['P', [1,2]],
  napi_get_element: ['P', [3]],
  napi_get_global: ['', [1]],
  napi_get_instance_data: ['', [1]],
  napi_get_last_error_info: ['', [1]],
  napi_get_named_property: ['P', [3]],
  napi_get_new_target: ['', [1,2]],
  napi_get_null: ['', [1]],
  napi_get_property: ['P', [2,3]],
  napi_get_property_names: ['P', [2]],
  napi_get_prototype: ['P', [2]],
  napi_get_reference_value: ['', [1,2]],
  napi_get_typedarray_info: ['', [1]],
  napi_get_undefined: ['', [1]],
  napi_get_uv_event_loop: ['', [1]],
  napi_get_value_bigint_int64: ['', [1,2,3]],
  napi_get_value_bigint_uint64: ['', [1,2,3]],
  napi_get_value_bigint_words: ['', [1,3]],
  napi_get_value_bool: ['', [1,2]],
  napi_get_value_double: ['', [1,2]],
  napi_get_value_external: ['', [1,2]],
  napi_get_value_int32: ['', [1,2]],
  napi_get_value_int64: ['', [1,2]],
  napi_get_value_string_latin1: ['', [1]],
  napi_get_value_string_utf16: ['', [1]],
  napi_get_value_string_utf8: ['', [1]],
  napi_get_value_uint32: ['', [1,2]],
  napi_get_version: ['', [1]],
  napi_has_element: ['P', [3]],
  napi_has_named_property: ['P', [3]],
  napi_has_own_property: ['P', [2,3]],
  napi_has_property: ['P', [2,3]],
  napi_instanceof: ['P', [1,3]],
  napi_is_array: ['', [1,2]],
  napi_is_arraybuffer: ['', [1,2]],
  napi_is_buffer: ['', [1,2]],
  napi_is_dataview: ['', [1,2]],
  napi_is_date: ['', [1,2]],
  napi_is_detached_arraybuffer: ['', [2]],
  napi_is_error: ['', [1,2]],
  napi_is_exception_pending: ['', [1]],
  napi_is_promise: ['', [1,2]],
  napi_is_typedarray: ['', [1,2]],
  napi_make_callback: ['P', [2]],
  napi_new_instance: ['P', [1]],
  napi_object_freeze: ['P', []],
  napi_object_seal: ['P', []],
  napi_open_callback_scope: ['', [3]],
  napi_open_escapable_handle_scope: ['', [1]],
  napi_open_handle_scope: ['', [1]],
  napi_queue_async_work: ['', [1]],
  napi_reference_ref: ['', [1]],
  napi_reference_unref: ['', [1]],
  napi_remove_env_cleanup_hook: ['', [1]],
  napi_run_script: ['P', [1,2]],
  napi_set_element: ['P', [3]],
  napi_set_named_property: ['P', [3]],
  napi_set_property: ['P', [2,3]],
  napi_strict_equals: ['P', [1,2,3]],
  napi_throw: ['P', [1]],
  napi_throw_error: ['P', []],
  napi_throw_range_error: ['P', []],
  napi_throw_type_error: ['P', []],
  napi_type_tag_object: ['P', []],
  napi_typeof: ['', [1,2]],
  node_api_create_buffer_from_arraybuffer: ['P', [1,4]],
  node_api_create_external_sharedarraybuffer: ['P', [5]],
  node_api_create_object_with_properties: ['', [5]],
  node_api_create_sharedarraybuffer: ['P', [3]],
  node_api_create_syntax_error: ['', [2,3]],
  node_api_get_module_file_name: ['', [1]],
  node_api_is_sharedarraybuffer: ['', [1,2]],
  node_api_set_prototype: ['P', [2]],
  node_api_symbol_for: ['', [3]],
  node_api_throw_syntax_error: ['P', []],
};
// The functions that have no napi_env as their first argument.
const NO_ENV = new Set(['napi_module_register', 'napi_fatal_error', 'napi_get_threadsafe_function_context', 'napi_call_threadsafe_function', 'napi_acquire_threadsafe_function',
  'napi_release_threadsafe_function', 'napi_unref_threadsafe_function', 'napi_ref_threadsafe_function', 'napi_remove_async_cleanup_hook']);
const AUTO = 2 ** 53;   // NAPI_AUTO_LENGTH is SIZE_MAX: any length a Number cannot hold exactly is that one
const UNDEFINED = 1, NULL = 2, FALSE = 3, TRUE = 4, GLOBAL = 5;
const TYPED = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float32Array, Float64Array, BigInt64Array, BigUint64Array, (globalThis as { Float16Array?: Float32ArrayConstructor }).Float16Array];
const utf8 = new TextDecoder(), encoder = new TextEncoder();
const isObject = (v: unknown): v is object => (typeof v === 'object' && v !== null) || typeof v === 'function';

// Thrown inside a function of the table to end it with a status.
class Status { status: number; constructor(status: number) { this.status = status; } }

// A function that calls call(this, args, new.target), with `name` as the name V8 prints for its instances (it prints the name the function was
// written with, not its `name` property): made by the Function constructor where a runtime has it, and anonymous where it does not.
function named(name: string, call: (self: unknown, args: unknown[], target: Function | undefined) => unknown): Function {
  try {
    if (/^[A-Za-z_$][\w$]*$/.test(name)) return new Function('call', `return function ${name}(...args) { return call(this, args, new.target); };`)(call);
  } catch { /* a runtime that does not compile code from strings */ }
  const f = { [name]: function (this: unknown, ...args: unknown[]) { return call(this, args, new.target); } }[name];
  return f;
}

class External { data: number; constructor(data: number) { this.data = data; } }
Object.setPrototypeOf(External.prototype, null);

// The signatures of the functions of an add-on that the bridge calls.
const P = 'pointer';
const HOOK: Definition = { parameters: ['pointer'], result: 'void' }, ASYNC_HOOK: Definition = { parameters: ['pointer', 'pointer'], result: 'void' };
const CALLBACK: Definition = { parameters: [P, P], result: P }, FINALIZE: Definition = { parameters: [P, P, P], result: 'void' }, EXECUTE: Definition = { parameters: [P, P], result: 'void' },
  COMPLETE: Definition = { parameters: [P, 'i32', P], result: 'void' }, CALL_JS: Definition = { parameters: [P, P, P, P], result: 'void' };

class Arguments {
  xs: Arg[];
  ds: Arg[] | null;
  constructor(xs: Arg[], ds: Arg[] | null) { this.xs = xs; this.ds = ds; }
  x(i: number): number { return this.xs[i] as number; }
  xb(i: number): bigint { return this.xs[i] as bigint; }
  w(i: number): number { return this.xs[i] as number; }
  d(i: number): number { return this.ds![i] as number; }
}

/** What one add-on has of its own: the napi_env it is given, its instance data, its last error and the version of Node-API it asked for. */
class EnvImpl implements Env {
  declare path: string;
  declare pointer: number;
  declare lastError: number;
  declare instanceData: number;
  declare instanceFinalizer: Finalizer | null;
  declare apiVersion: number;
  declare registered: number;
  declare hooks: Hook[];
  declare loaded: null;
  errorInfo: number;
  version: number;
  externalMemory?: bigint;
  fileName?: number;
  constructor(api: NodeApi, path: string, pointer: number) {
    Object.assign(this, { path, pointer, lastError: OK, instanceData: 0, instanceFinalizer: null, apiVersion: 8, registered: 0, hooks: [], loaded: null });
    // napi_env is opaque to the add-on. Its block also holds the napi_extended_error_info and the napi_node_version that calls hand out pointers to.
    this.errorInfo = pointer + 64;
    this.version = pointer + 96;
    const release = pointer + 128, m = api.mem;
    m.write(release, encoder.encode('node\0'));
    m.setUint32(this.version, 26); m.setUint32(this.version + 4, 14); m.setUint32(this.version + 8, 0); m.setPointer(this.version + 16, release);
  }
}

export class NodeApi {
  /** @internal */ declare guest: GuestProcess;
  /** @internal */ declare mem: GuestMemory;
  /** @internal */ declare info: FunctionInfo[];
  /** @internal */ declare names: string[];
  /** @internal */ declare trace: ((name: string, status: number) => void) | null;
  /** @internal */ declare onUncaught: ((error: unknown) => void) | null;
  /** @internal */ declare selfDriving: boolean;
  /** @internal */ driver: Promise<void> | null;
  /** @internal */ functions: Map<Definition, Map<number, GuestFunction>>;
  /** @internal */ callbacks: Map<number, GuestFunction>;
  /** @internal */ handles: unknown[];
  /** @internal */ scopes: Scope[];
  /** @internal */ refs: Map<number, Ref>;
  /** @internal */ nextId: number;
  /** @internal */ frames: Frame[];
  /** @internal */ pending: unknown;
  /** @internal */ envs: Map<number, EnvImpl>;
  /** @internal */ cur: EnvImpl | null;
  /** @internal */ wraps: WeakMap<object, { data: number; record: Finalizer | null }>;
  /** @internal */ tags: WeakMap<object, [bigint, bigint]>;
  /** @internal */ pinned: Pin[];
  /** @internal */ backing: WeakMap<ArrayBufferLike, { at: number }>;
  /** @internal */ deferreds: Map<number, PromiseWithResolvers<unknown>>;
  /** @internal */ asyncHooks: Map<number, { env: EnvImpl; hook: Hook }>;
  /** @internal */ works: Map<number, Work>;
  /** @internal */ tsfns: Map<number, Tsfn>;
  /** @internal */ constructing: { registered: number } | null;
  /** @internal */ queue: (() => unknown)[];
  /** @internal */ scheduled: number;
  /** @internal */ calls: Map<string, number>;
  /** @internal */ live: Set<Finalizer>;
  /** @internal */ finalizers: { register(target: object, held: Finalizer | Release, token?: Finalizer): void; unregister(token: Finalizer): void };
  /** @internal */ table: (Napi | null)[];
  /** @internal */ tornDown?: boolean;
  /** @internal */ draining?: boolean;
  /** @internal */ scratch?: EnvImpl;
  /** @internal */ messages?: Map<string, number>;
  /** guest is the GuestProcess of @armuser/linux/ffi, `info` the functions of libnode_api.so in the order of its table: [{ name, definition }]. */
  constructor(guest: GuestProcess, info: FunctionInfo[], options: NodeApiOptions = {}) {
    const { trace = null, onUncaught = null, selfDriving = false } = options;
    Object.assign(this, { guest, mem: guest.memory, info, names: info.map((f) => f.name), trace, onUncaught, selfDriving });
    this.driver = null;
    this.functions = new Map();   // definition -> address -> the function of the guest
    this.callbacks = new Map();   // the address of a napi_callback -> the function of the guest
    this.handles = [undefined, undefined, null, false, true, globalThis, undefined, undefined];
    this.scopes = [];          // open handle scopes: { mark, slot, escaped }
    this.refs = new Map();
    this.nextId = 1;
    this.frames = [];          // the callbacks in progress: { self, args, data, target }
    this.pending = NONE;
    this.envs = new Map();     // the napi_env of each add-on -> its Env
    this.cur = null;           // the Env of the add-on whose function or callback is running
    this.wraps = new WeakMap();
    this.tags = new WeakMap();
    this.pinned = [];          // buffers copied into guest memory for the call in progress
    this.backing = new WeakMap();   // a buffer the guest made -> its bytes in guest memory
    this.deferreds = new Map();
    this.asyncHooks = new Map();
    this.works = new Map();
    this.tsfns = new Map();
    this.constructing = null;  // the Env of the add-on whose dlopen is running: napi_module_register of its constructor registers into it
    this.queue = [];           // what runs when no guest call is in progress: finalizers, async work, calls from other threads
    this.scheduled = 0;        // jobs a timer or a promise will put in the queue
    this.calls = new Map();    // name -> count, for the report
    // A collected value: its napi_finalize runs (env, data, hint), or its memory of the guest's C library is freed. A runtime without
    // FinalizationRegistry never tells, and the guest keeps the memory. Nothing is called in a guest that was freed.
    this.live = new Set();     // the finalizers that have not run: napi_env teardown runs them
    const collected = (f: Finalizer | Release) => {
      if (this.guest.ended !== null || this.guest.closed) return;
      if (f.release === undefined && !this.live.delete(f)) return;
      this.later(() => (f.release ? this.mem.free(f.release) : this.finalize(f as Finalizer)));
    };
    this.finalizers = typeof FinalizationRegistry === 'function' ? new FinalizationRegistry(collected) : { register() {}, unregister() {} };
    this.table = this.names.map((name) => (typeof (this as unknown as Record<string, unknown>)[name] === 'function' ? ((this as unknown as Record<string, Napi>)[name]).bind(this) : null));
  }
  /** @internal */
  finalize(f: Finalizer) { this.cur = f.env; f.env.lastError = OK; this.fn(FINALIZE, f.cb)(f.env.pointer, f.data, f.hint); }
  /** @internal */
  // A finalizer for `target`: it runs after the target was collected (as late as the runtime's garbage collector tells), or at teardown.
  track(target: object | null, cb: number, data: number, hint: number) {
    const record: Finalizer = { env: this.cur!, cb, data, hint };
    this.live.add(record);
    if (target !== null) this.finalizers.register(target, record, record);
    return record;
  }
  /** @internal */
  untrack(record: Finalizer) {
    this.live.delete(record);
    this.finalizers.unregister(record);
  }
  /**
   * The end of the add-ons' life in this guest: the cleanup hooks of each env in the reverse order of their registration, then every finalizer that has
   * not run, then the finalizer of each instance data.
   */
  teardown(): void {
    if (this.guest.ended !== null || this.guest.closed) return;
    const run = (job: () => unknown) => { try { this.entered(job); } catch { /* the exception of a finalizer at teardown has nowhere to go */ } };
    for (const env of this.envs.values()) for (const h of env.hooks.splice(0).reverse()) run(() => (h.async ? this.fn(ASYNC_HOOK, h.fun)(h.handle, h.arg) : this.fn(HOOK, h.fun)(h.arg)));
    for (const record of [...this.live]) {
      this.live.delete(record);
      if (record.tsfn) { const t = record.tsfn; if (!t.finalized && t.finalize) { t.finalized = true; run(() => this.fn(FINALIZE, t.finalize)(t.env.pointer, t.finalizeData, t.context)); } run(() => this.emptyTsfn(t)); } else run(() => this.finalize(record));
    }
    for (const env of this.envs.values()) if (env.instanceFinalizer) run(() => this.finalize(env.instanceFinalizer!));
    // What the add-ons printed is in the buffers of the guest's C library: a process that exits flushes them.
    try { this.guest.dlopen(null, { fflush: { parameters: ['pointer'], result: 'i32' } }).symbols.fflush(0); } catch { /* the guest ended */ }
  }
  /** The function of the add-on at an address, with one of the signatures above. */
  fn(definition: Definition, address: number): GuestFunction {
    let known = this.functions.get(definition);
    if (!known) this.functions.set(definition, (known = new Map()));
    let f = known.get(address);
    if (!f) known.set(address, (f = this.guest.function(address, definition)));
    return f;
  }
  /** The callback of @armuser/linux/ffi for the function at `index` of the table, declared as `definition`. */
  callbackOf(index: number, definition: Definition): (...args: Arg[]) => number {
    // oxlint-disable-next-line typescript/no-this-alias -- the statement stays as the JavaScript had it (no statement changes in the conversion)
    const floats = definition.parameters.map((t) => t === 'f64' || t === 'f32'), api = this;
    if (!floats.includes(true)) return (...a) => api.dispatch(index, new Arguments(a, null));
    return (...a) => {
      const xs: Arg[] = [], ds: Arg[] = [];
      for (let i = 0; i < a.length; i++) (floats[i] ? ds : xs).push(a[i]);
      return api.dispatch(index, new Arguments(xs, ds));
    };
  }
  /** The memory of the guest's C library for the Env of an add-on that is loading. */
  newEnv(path: string, pointer: number = this.mem.malloc(256)): Env {
    const env = new EnvImpl(this, path, pointer);
    this.envs.set(pointer, env);
    return env;
  }
  /** @internal */
  cstr(text: string) { return this.mem.strdup(text); }
  register(env: Env, init: number): unknown {
    const exports = {};
    const fn = init || env.registered;
    if (!fn) throw new Error('Module has no declared entry point.');
    const previous = this.cur;
    this.cur = env as EnvImpl;
    try {
      return this.entered(() => {
        const r = this.fn(CALLBACK, fn)((env as EnvImpl).pointer, this.handle(exports));
        return r ? this.handles[r] : exports;
      });
    } finally {
      this.cur = previous;
    }
  }

  /** @internal */
  // One Node-API call of the guest. A call from a thread other than the one that runs the functions of the add-on may not run JavaScript or call
  // the guest, so only what Node-API allows from any thread is answered there.
  dispatch(index: number, r: Arguments): number {
    const status = this.run(index, r);
    if (this.trace) this.trace(this.names[index], status);
    return status;
  }
  /** @internal */
  run(index: number, r: Arguments): number {
    const f = this.table[index], name = this.names[index], serving = this.guest.callingTid === this.guest.tid;
    if (!f) throw new NodeApiUnimplemented(`Node-API: ${name} is not implemented`);
    if (!serving && !name.includes('threadsafe_function') && name !== 'napi_fatal_error') throw new NodeApiUnimplemented(`Node-API: ${name} was called from a thread other than the one that runs JavaScript`);
    const env = this.envs.get(r.xs[0] as number);
    if (env) this.cur = env;
    else if (!NO_ENV.has(name)) return INVALID_ARG;
    const here = this.cur ?? (this.scratch ??= new EnvImpl(this, '', this.mem.malloc(256))), check = CHECKS[name];
    // The functions that take no env (calls from any thread) answer a status and leave the last error of every env as it is.
    const answer = NO_ENV.has(name) ? (status: number) => status : (status: number) => (here.lastError = status);
    if (check) {
      if (check[0] === 'P' && this.pending !== NONE) return answer(PENDING_EXCEPTION);
      for (const i of check[1]) if (!r.xs[i]) return answer(INVALID_ARG);
    }
    try {
      // Asking for the last error does not change it.
      if (name === 'napi_get_last_error_info') { f(r); return OK; }
      return answer(f(r) ?? OK);
    } catch (e) {
      if (e instanceof Status) return answer(e.status);
      if (e instanceof NodeApiUnimplemented || e instanceof NodeApiFatalError || (e as { name?: unknown } | null)?.name === 'GuestEnded') throw e;
      // A JavaScript exception out of a property access, a conversion or a call: pending, as node keeps it.
      this.pending = e;
      return answer(PENDING_EXCEPTION);
    }
  }

  /** @internal */
  // Handles and scopes.
  handle(v: unknown) {
    if (v === undefined) return UNDEFINED;
    if (v === null) return NULL;
    if (v === false) return FALSE;
    if (v === true) return TRUE;
    return this.handles.push(v) - 1;
  }
  /** @internal */
  put(at: number, v: unknown) { this.mem.setPointer(at, this.handle(v)); return OK; }
  /** @internal */
  get(h: number) { return this.handles[h]; }
  /** @internal */
  scoped<T>(run: () => T) {
    const mark = this.handles.length, scopes = this.scopes.length, pins = this.pinned.length;
    try {
      return run();
    } finally {
      this.unpin(pins);
      this.handles.length = mark;
      this.scopes.length = scopes;
    }
  }
  /** @internal */
  // Runs a guest function for JavaScript: the pending exception is thrown once the guest has returned.
  entered<T>(run: () => T) {
    const out = this.scoped(run);
    if (this.pending !== NONE) {
      const e = this.pending;
      this.pending = NONE;
      throw e;
    }
    if (this.guest.callDepth === 0) {
      this.drain();
      if (this.selfDriving) this.drive();
    }
    return out;
  }
  /** @internal */
  // The guests of loadAddon step themselves: while a thread-safe function that is not unref'd is alive, the threads that may call it need the guest stepped, and nobody calls
  // pump(). It starts when a call returns to JavaScript and ends as pump() does, when nothing is left to run; the next call starts it again.
  drive() {
    if (this.driver !== null || this.stopped || ![...this.tsfns.values()].some((t) => t.refed && !t.finalized)) return;
    const end = () => { this.driver = null; };
    this.driver = this.pump({ timeoutMs: Infinity }).then(end, (e) => { end(); if (!this.stopped) this.uncaught(e); });
  }
  /** @internal */
  // Nothing runs once the guest is closed or the add-ons are torn down: a timer or a microtask that was already scheduled finds nothing to call.
  get stopped() { return this.tornDown || this.guest.closed || this.guest.ended !== null; }
  /** @internal */
  later(job: () => unknown) {
    if (this.stopped) return;
    this.queue.push(job);
    if (this.guest.callDepth === 0 && !this.draining) (globalThis.queueMicrotask ?? ((f: () => void) => Promise.resolve().then(f)))(() => this.drain());
  }
  /** @internal */
  drain() {
    if (this.draining) return;
    this.draining = true;
    try {
      for (let job; !this.stopped && (job = this.queue.shift());) this.entered(job);
    } finally {
      this.draining = false;
    }
  }
  /**
   * Whether anything waits to run on the JavaScript thread: finalizers, work that was queued, calls from threads of the guest.
   * A function that guest threads call and that nobody has released keeps the work going, as it keeps the event loop of Node alive.
   */
  hasWork(): boolean { return !this.stopped && (this.queue.length > 0 || this.scheduled > 0 || [...this.tsfns.values()].some((t) => t.refed && !t.finalized)); }
  /**
   * Runs what the guest and the queue hold while no call is in progress, until nothing is left to run (`until` is true, or the queue is empty and
   * every thread of the guest waits with no deadline), or until timeoutMs have passed.
   */
  async pump(options: { until?: (() => boolean) | null; timeoutMs?: number } = {}): Promise<void> {
    const { until = null, timeoutMs = 60000 } = options;
    const began = Date.now(), macrotask = () => new Promise<void>((resolve) => ((globalThis as Maybe<'setTimeout'>).setTimeout ? setTimeout(resolve, 0) : resolve()));
    for (;;) {
      this.drain();
      if (until?.()) return;
      const r = this.guest.step();
      this.drain();
      if (Date.now() - began > timeoutMs) throw new Error(`pump(): still busy after ${timeoutMs} ms`);
      if (r === 'yield' || this.queue.length > 0 || this.scheduled > 0) { await macrotask(); continue; }
      const ns = this.guest.timeoutNs();
      if (ns === null && !until) return;
      await new Promise((resolve) => setTimeout(resolve, ns === null ? 1 : Math.min(Math.max(ns / 1e6, 0), 50)));
    }
  }
  /** @internal */
  // The JavaScript function behind a napi_callback.
  wrapFunction(cb: number, data: number, name: string, owner: Function | null = null) {
    // oxlint-disable-next-line typescript/no-this-alias -- the function expression below has its own `this`
    const api = this, env = this.cur!;
    // The method of a class has a signature: its receiver must be an instance of the class, or of a class that inherits from it.
    const f = { [name || '']: function (this: unknown, ...args: unknown[]) {
      if (owner && !(this instanceof owner)) throw new TypeError('Illegal invocation');
      return api.invoke(env, cb, data, this === undefined ? globalThis : this, args, new.target);
    } }[name || ''];
    return f;
  }
  /** @internal */
  invoke(env: EnvImpl, cb: number, data: number, self: unknown, args: unknown[], target: Function | undefined) {
    return this.entered(() => {
      const previous = this.cur;
      this.cur = env;
      env.lastError = OK;
      this.frames.push({ self, args, data, target });
      try {
        let f = this.callbacks.get(cb);
        if (f === undefined) this.callbacks.set(cb, (f = this.guest.function(cb, CALLBACK)));
        const r = f(env.pointer, this.frames.length);
        return r ? this.handles[r] : undefined;
      } finally {
        this.frames.pop();
        this.cur = previous;
      }
    });
  }
  /** @internal */
  // Buffers: the address in guest memory of the bytes of a JavaScript buffer. The address must hold for as long as the buffer lives (an add-on keeps
  // it for work it does after the call, with a reference to the buffer): the bytes get memory of the guest's C library once, which is freed when the
  // buffer is collected. They are copied in at each call that asks for the address and copied back when that call returns to JavaScript.
  pin(view: ArrayBufferView) {
    let kept = this.backing.get(view.buffer);
    const n = view.buffer.byteLength;
    if (!kept) {
      kept = { at: n ? this.mem.malloc(n) : 0 };
      this.backing.set(view.buffer, kept);
      if (n) this.finalizers.register(view.buffer, { release: kept.at });
    } else if (this.pinned.some((p) => p.buffer === view.buffer)) {
      return kept.at + view.byteOffset;
    }
    if (n) this.mem.write(kept.at, new Uint8Array(view.buffer));
    this.pinned.push({ buffer: view.buffer, at: kept.at });
    return kept.at + view.byteOffset;
  }
  /** @internal */
  unpin(from: number) {
    for (const p of this.pinned.splice(from)) if (p.buffer.byteLength) new Uint8Array(p.buffer).set(this.mem.read(p.at, p.buffer.byteLength));
  }
  /** @internal */
  // A new ArrayBuffer of n bytes whose bytes the guest writes at the returned address until the call in progress ends.
  guestBuffer(n: number) {
    const buffer = new ArrayBuffer(n), at = n ? this.mem.malloc(n) : 0;
    if (n) {
      this.mem.write(at, new Uint8Array(n));
      this.backing.set(buffer, { at });
      this.pinned.push({ buffer, at });
      this.finalizers.register(buffer, { release: at });
    }
    return { buffer, at };
  }
  /** @internal */
  bufferOf(view: Uint8Array) { return (globalThis as NodeGlobal).Buffer ? (globalThis as NodeGlobal).Buffer!.from(view.buffer, view.byteOffset, view.byteLength) : view; }
  /** @internal */
  text(at: number, length: number) { return utf8.decode(length < 0 || length >= AUTO ? this.mem.getCStringBytes(at) : this.mem.read(at, length)); }
  /** @internal */
  fail(status: number) { throw new Status(status); }
  /** @internal */
  // The object a handle stands for, as ToObject makes it: a handle that is NULL is napi_invalid_arg, undefined and null napi_object_expected.
  obj(h: number): object {
    if (!h) throw new Status(INVALID_ARG);
    const v = this.get(h);
    if (v === undefined || v === null) throw new Status(OBJECT_EXPECTED);
    return Object(v);
  }
  /** @internal */
  // A name from a C string: NULL is napi_invalid_arg.
  name(at: number, length: number = AUTO) {
    if (!at) throw new Status(INVALID_ARG);
    return this.text(at, length);
  }
  /** @internal */
  // The arguments of a call that creates a string: a NULL string is allowed for length 0.
  string(r: Arguments, make: (at: number, length: number) => unknown, result = 3) {
    const at = r.x(1), length = r.x(2);
    if (length > 0 && !at) return INVALID_ARG;
    if (!r.x(result)) return INVALID_ARG;
    if (length < AUTO && length > 2147483647) return INVALID_ARG;
    return this.put(r.x(result), make(at, length >= AUTO ? -1 : length));
  }
  /** @internal */
  throwNew(Type: ErrorConstructor, r: Arguments) {
    if (!r.x(2)) return INVALID_ARG;
    const e: CodedError = new Type(this.text(r.x(2), AUTO));
    if (r.x(1)) e.code = this.text(r.x(1), AUTO);
    this.pending = e;
  }
  /** @internal */
  makeError(Type: ErrorConstructor, r: Arguments) {
    const message = this.get(r.x(2));
    if (typeof message !== 'string') return STRING_EXPECTED;
    if (r.x(1) && typeof this.get(r.x(1)) !== 'string') return STRING_EXPECTED;
    const e: CodedError = new Type(message);
    if (r.x(1)) e.code = this.get(r.x(1));
    return this.put(r.x(3), e);
  }
  /** @internal */
  // napi_property_descriptor: utf8name, name, method, getter, setter, value, attributes, data; 64 bytes.
  define(target: object, at: number, count: number, onlyStatic?: boolean, proto?: object) {
    const m = this.mem;
    // The descriptors are read in one copy: each word read by itself is a call into the module.
    const words = count ? m.readArray(BigUint64Array, at, 8 * count) : null;
    for (let i = 0; i < count; i++) {
      const [utf8name, name, method, getter, setter, value, , data] = Array.from(words!.subarray(8 * i, 8 * i + 8), Number), attributes = Number(words![8 * i + 6] & 0xffffffffn);
      let key;
      if (utf8name) key = this.text(utf8name, AUTO);
      else { key = this.get(name); if (typeof key !== 'string' && typeof key !== 'symbol') return NAME_EXPECTED; }
      const where = onlyStatic === undefined || attributes & 1024 ? target : proto!;
      const d: PropertyDescriptor = { enumerable: !!(attributes & 2), configurable: !!(attributes & 4) };
      let failure = INVALID_ARG;
      if (getter || setter) {
        if (getter) d.get = this.wrapFunction(getter, data, String(key));
        if (setter) d.set = this.wrapFunction(setter, data, String(key));
      } else if (method) {
        d.writable = !!(attributes & 1);
        d.value = this.wrapFunction(method, data, String(key), onlyStatic === undefined || attributes & 1024 ? null : target as Function);
        failure = GENERIC_FAILURE;
      } else {
        d.writable = !!(attributes & 1);
        d.value = this.get(value);
      }
      if (!Reflect.defineProperty(where, key, d)) return failure;
    }
  }

  /** @internal */
  // The keys of an object as v8::Object::GetPropertyNames gives them: filter is the napi_key_filter (1 writable, 2 enumerable, 4 configurable, 8 skip
  // strings, 16 skip symbols), mode 0 includes the prototypes, conversion 1 makes the indices strings.
  keys(o: object, mode: number, filter: number, conversion: number) {
    const out: (string | number | symbol)[] = [], seen = new Set<string | symbol>();
    for (let p: object | null = o; p !== null && p !== undefined; p = mode === 0 ? Reflect.getPrototypeOf(p) : null) {
      for (const k of Reflect.ownKeys(p)) {
        if (seen.has(k)) continue;
        seen.add(k);
        const symbol = typeof k === 'symbol';
        if (symbol ? filter & 16 : filter & 8) continue;
        const d = Reflect.getOwnPropertyDescriptor(p, k);
        if (!d || (filter & 1 && !(d.writable || d.set)) || (filter & 2 && !d.enumerable) || (filter & 4 && !d.configurable)) continue;
        out.push(!symbol && conversion === 0 && /^(0|[1-9]\d{0,8}|[1-3]\d{9}|4[01]\d{8}|42[0-8]\d{7}|429[0-3]\d{6}|4294[0-8]\d{5}|42949[0-5]\d{4}|429496[0-6]\d{3}|4294967[01]\d{2}|42949672[0-8]\d|429496729[0-4])$/.test(k) ? Number(k) : k);
      }
    }
    return out;
  }

  /** @internal */
  // The functions, by their C names. r.x(0) is env.
  napi_get_last_error_info(r: Arguments) {
    const m = this.mem, e = this.cur!, text = MESSAGES[e.lastError];
    if (text) { this.messages ??= new Map(); if (!this.messages.has(text)) this.messages.set(text, this.cstr(text)); }
    m.setPointer(e.errorInfo, text ? this.messages!.get(text)! : 0); m.setPointer(e.errorInfo + 8, 0); m.setUint32(e.errorInfo + 16, 0); m.setUint32(e.errorInfo + 20, e.lastError);
    m.setPointer(r.x(1), e.errorInfo);   // the call does not change the last error
  }
  /** @internal */
  napi_get_undefined(r: Arguments) { this.mem.setPointer(r.x(1), UNDEFINED); }
  /** @internal */
  napi_get_null(r: Arguments) { this.mem.setPointer(r.x(1), NULL); }
  /** @internal */
  napi_get_global(r: Arguments) { this.mem.setPointer(r.x(1), GLOBAL); }
  /** @internal */
  napi_get_boolean(r: Arguments) { this.mem.setPointer(r.x(2), r.w(1) & 1 ? TRUE : FALSE); }
  /** @internal */
  napi_create_object(r: Arguments) { return this.put(r.x(1), {}); }
  /** @internal */
  napi_create_array(r: Arguments) { return this.put(r.x(1), []); }
  /** @internal */
  // A size_t that v8::Array::New takes as an int.
  napi_create_array_with_length(r: Arguments) { return this.put(r.x(2), new Array(Math.max(0, Number(BigInt.asIntN(32, BigInt(r.x(1))))))); }
  /** @internal */
  napi_create_double(r: Arguments) { return this.put(r.x(1), r.d(0)); }
  /** @internal */
  napi_create_int32(r: Arguments) { return this.put(r.x(2), r.w(1)); }
  /** @internal */
  napi_create_uint32(r: Arguments) { return this.put(r.x(2), r.w(1) >>> 0); }
  /** @internal */
  napi_create_int64(r: Arguments) { return this.put(r.x(2), Number(BigInt.asIntN(64, r.xb(1)))); }
  /** @internal */
  napi_create_bigint_int64(r: Arguments) { return this.put(r.x(2), BigInt.asIntN(64, r.xb(1))); }
  /** @internal */
  napi_create_bigint_uint64(r: Arguments) { return this.put(r.x(2), r.xb(1)); }
  /** @internal */
  napi_create_string_utf8(r: Arguments) { return this.string(r, (at, n) => this.text(at, n)); }
  /** @internal */
  napi_create_string_latin1(r: Arguments) { return this.string(r, this.latin1); }
  /** @internal */
  napi_create_string_utf16(r: Arguments) { return this.string(r, this.utf16); }
  /** @internal */
  node_api_symbol_for(r: Arguments) { return this.string(r, (at, n) => Symbol.for(this.text(at, n))); }
  /** @internal */
  node_api_create_property_key_utf8(r: Arguments) { return this.napi_create_string_utf8(r); }
  /** @internal */
  node_api_create_property_key_latin1(r: Arguments) { return this.napi_create_string_latin1(r); }
  /** @internal */
  node_api_create_property_key_utf16(r: Arguments) { return this.napi_create_string_utf16(r); }
  /** @internal */
  // The string is copied and its finalizer called at once, and `copied` says so: the guest's memory is not memory JavaScript can hold a string on.
  node_api_create_external_string_latin1(r: Arguments) { return this.externalString(r, this.latin1); }
  /** @internal */
  node_api_create_external_string_utf16(r: Arguments) { return this.externalString(r, this.utf16); }
  /** @internal */
  // In chunks: one call with every byte as an argument overflows the stack from about 120 thousand bytes. Not TextDecoder('latin1'), which is windows-1252.
  latin1 = (at: number, n: number): string => {
    const bytes = n < 0 ? this.mem.getCStringBytes(at) : n ? this.mem.read(at, n) : new Uint8Array(0);
    let text = '';
    for (let i = 0; i < bytes.length; i += 8192) text += String.fromCharCode.apply(null, bytes.subarray(i, i + 8192) as unknown as number[]);
    return text;
  };
  /** @internal */
  utf16 = (at: number, n: number): string => {
    if (n < 0) for (n = 0; this.mem.getUint8(at + 2 * n) | this.mem.getUint8(at + 2 * n + 1);) n++;
    return n ? new TextDecoder('utf-16le').decode(this.mem.read(at, 2 * n)) : '';
  };
  /** @internal */
  externalString(r: Arguments, make: (at: number, length: number) => string) {
    const status = this.string(r, make, 5);
    if (status !== OK) return status;
    if (r.x(6)) this.mem.setUint8(r.x(6), 1);
    if (r.x(3)) this.fn(FINALIZE, r.x(3))(this.cur!.pointer, r.x(1), r.x(4));
  }
  /** @internal */
  napi_create_symbol(r: Arguments) { return this.put(r.x(2), Symbol((r.x(1) ? this.get(r.x(1)) : undefined) as string | undefined)); }
  /** @internal */
  napi_create_function(r: Arguments) {
    if (!r.x(3)) return INVALID_ARG;
    return this.put(r.x(5), this.wrapFunction(r.x(3), r.x(4), r.x(1) ? this.text(r.x(1), r.x(2)) : ''));
  }
  /** @internal */
  napi_create_error(r: Arguments) { return this.makeError(Error, r); }
  /** @internal */
  napi_create_type_error(r: Arguments) { return this.makeError(TypeError, r); }
  /** @internal */
  napi_create_range_error(r: Arguments) { return this.makeError(RangeError, r); }
  /** @internal */
  node_api_create_syntax_error(r: Arguments) { return this.makeError(SyntaxError, r); }
  /** @internal */
  napi_typeof(r: Arguments) {
    const v = this.get(r.x(1)), t = typeof v;
    const kind = v === null ? 1 : t === 'undefined' ? 0 : t === 'boolean' ? 2 : t === 'number' ? 3 : t === 'string' ? 4 : t === 'symbol' ? 5 : t === 'function' ? 7 : t === 'bigint' ? 9 : v instanceof External ? 8 : 6;
    this.mem.setUint32(r.x(2), kind);
  }
  /** @internal */
  napi_get_value_double(r: Arguments) {
    const v = this.get(r.x(1));
    if (typeof v !== 'number') return NUMBER_EXPECTED;
    this.mem.setFloat64(r.x(2), v);
  }
  /** @internal */
  napi_get_value_int32(r: Arguments) {
    const v = this.get(r.x(1));
    if (typeof v !== 'number') return NUMBER_EXPECTED;
    this.mem.setUint32(r.x(2), v | 0);
  }
  /** @internal */
  napi_get_value_uint32(r: Arguments) {
    const v = this.get(r.x(1));
    if (typeof v !== 'number') return NUMBER_EXPECTED;
    this.mem.setUint32(r.x(2), v >>> 0);
  }
  /** @internal */
  napi_get_value_int64(r: Arguments) {
    const v = this.get(r.x(1));
    if (typeof v !== 'number') return NUMBER_EXPECTED;
    // NaN and the infinities are 0, and a value outside the range is the nearest end of it.
    const n = !Number.isFinite(v) ? 0n : v >= 2 ** 63 ? 2n ** 63n - 1n : v <= -(2 ** 63) ? -(2n ** 63n) : BigInt(Math.trunc(v));
    this.mem.setBigInt64(r.x(2), n);
  }
  /** @internal */
  napi_get_value_bigint_int64(r: Arguments) {
    const v = this.get(r.x(1));
    if (typeof v !== 'bigint') return BIGINT_EXPECTED;
    const n = BigInt.asIntN(64, v);
    this.mem.setBigInt64(r.x(2), n);
    this.mem.setUint8(r.x(3), n === v ? 1 : 0);
  }
  /** @internal */
  napi_get_value_bigint_uint64(r: Arguments) {
    const v = this.get(r.x(1));
    if (typeof v !== 'bigint') return BIGINT_EXPECTED;
    const n = BigInt.asUintN(64, v);
    this.mem.setBigUint64(r.x(2), n);
    this.mem.setUint8(r.x(3), n === v ? 1 : 0);
  }
  /** @internal */
  napi_create_bigint_words(r: Arguments) {
    const sign = r.w(1), count = r.x(2), at = r.x(3);
    if (count > 2147483647) return INVALID_ARG;
    if (count * 64 > 2 ** 30) { this.pending = new RangeError('Maximum BigInt size exceeded'); return PENDING_EXCEPTION; }
    let n = 0n;
    if (count) { const words = this.mem.readArray(BigUint64Array, at, count); for (let i = count - 1; i >= 0; i--) n = (n << 64n) | words[i]; }
    return this.put(r.x(4), sign && n !== 0n ? -n : n);
  }
  /** @internal */
  napi_get_value_bigint_words(r: Arguments) {
    const v = this.get(r.x(1)), signAt = r.x(2), countAt = r.x(3), at = r.x(4);
    if (typeof v !== 'bigint') return BIGINT_EXPECTED;
    const magnitude = v < 0n ? -v : v, words = [];
    for (let m = magnitude; m > 0n; m >>= 64n) words.push(m & 0xffffffffffffffffn);
    if (!signAt && !at) { this.mem.setPointer(countAt, words.length); return OK; }
    if (!signAt || !at) return INVALID_ARG;
    const room = Math.min(this.mem.getPointer(countAt) | 0, words.length);
    this.mem.setInt32(signAt, v < 0n ? 1 : 0);
    if (room > 0) this.mem.write(at, BigUint64Array.from(words.slice(0, room)));
    this.mem.setPointer(countAt, words.length);
  }
  /** @internal */
  napi_get_value_bool(r: Arguments) {
    const v = this.get(r.x(1));
    if (typeof v !== 'boolean') return BOOLEAN_EXPECTED;
    this.mem.setUint8(r.x(2), v ? 1 : 0);
  }
  /** @internal */
  // buf NULL: the length in bytes. Otherwise at most bufsize - 1 bytes of whole characters and a NUL, and the count of bytes written.
  napi_get_value_string_utf8(r: Arguments) {
    const v = this.get(r.x(1)), buf = r.x(2), size = r.x(3), result = r.x(4);
    if (typeof v !== 'string') return STRING_EXPECTED;
    if (!buf) { if (!result) return INVALID_ARG; this.mem.setPointer(result, encoder.encode(v).length); } else if (size !== 0) {
      const out = new Uint8Array(Math.min(size - 1, v.length * 3) + 1), { written } = encoder.encodeInto(v, out.subarray(0, out.length - 1));
      out[written] = 0;
      this.mem.write(buf, out.subarray(0, written + 1));
      if (result) this.mem.setPointer(result, written);
    } else if (result) this.mem.setPointer(result, 0);
  }
  /** @internal */
  // The one-unit-per-character strings: latin1 keeps the low byte of each UTF-16 unit, utf16 all of it.
  stringUnits(r: Arguments, Units: typeof Uint8Array | typeof Uint16Array) {
    const v = this.get(r.x(1)), buf = r.x(2), size = r.x(3), result = r.x(4);
    if (typeof v !== 'string') return STRING_EXPECTED;
    if (!buf) { if (!result) return INVALID_ARG; this.mem.setPointer(result, v.length); } else if (size !== 0) {
      const n = Math.min(size - 1, v.length), out = new Units(n + 1);
      for (let i = 0; i < n; i++) out[i] = v.charCodeAt(i);
      this.mem.write(buf, new Uint8Array(out.buffer));
      if (result) this.mem.setPointer(result, n);
    } else if (result) this.mem.setPointer(result, 0);
  }
  /** @internal */
  napi_get_value_string_latin1(r: Arguments) { return this.stringUnits(r, Uint8Array); }
  /** @internal */
  napi_get_value_string_utf16(r: Arguments) { return this.stringUnits(r, Uint16Array); }
  /** @internal */
  napi_coerce_to_bool(r: Arguments) { return this.put(r.x(2), Boolean(this.get(r.x(1)))); }
  /** @internal */
  napi_coerce_to_number(r: Arguments) { try { return this.put(r.x(2), +(this.get(r.x(1)) as number)); } catch (e) { this.pending = e; return PENDING_EXCEPTION; } }
  /** @internal */
  napi_coerce_to_object(r: Arguments) { const v = this.get(r.x(1)); if (v === undefined || v === null) return OBJECT_EXPECTED; return this.put(r.x(2), Object(v)); }
  /** @internal */
  napi_coerce_to_string(r: Arguments) { try { return this.put(r.x(2), `${this.get(r.x(1))}`); } catch (e) { this.pending = e; return PENDING_EXCEPTION; } }
  /** @internal */
  napi_get_prototype(r: Arguments) { return this.put(r.x(2), Reflect.getPrototypeOf(this.obj(r.x(1)))); }
  /** @internal */
  node_api_set_prototype(r: Arguments) {
    const o = this.obj(r.x(1)), p = this.get(r.x(2));
    if (p !== null && !isObject(p)) return GENERIC_FAILURE;
    return Reflect.setPrototypeOf(o, p) ? OK : GENERIC_FAILURE;
  }
  /** @internal */
  node_api_create_object_with_properties(r: Arguments) {
    const count = r.x(4);
    if (count > 0 && (!r.x(2) || !r.x(3))) return INVALID_ARG;
    const proto = r.x(1) ? this.get(r.x(1)) : null;
    if (proto !== null && !isObject(proto)) return INVALID_ARG;
    const names = count ? this.mem.readArray(BigUint64Array, r.x(2), count) : [], values = count ? this.mem.readArray(BigUint64Array, r.x(3), count) : [];
    const o = Object.create(proto);
    for (let i = 0; i < count; i++) {
      const k = this.get(Number(names[i]));
      if (typeof k !== 'string' && typeof k !== 'symbol') return NAME_EXPECTED;
      Object.defineProperty(o, k, { value: this.get(Number(values[i])), writable: true, enumerable: true, configurable: true });
    }
    return this.put(r.x(5), o);
  }
  /** @internal */
  napi_get_property_names(r: Arguments) { return this.put(r.x(2), this.keys(this.obj(r.x(1)), 0, 2 | 16, 1)); }
  /** @internal */
  napi_get_all_property_names(r: Arguments) {
    const mode = r.w(2), filter = r.w(3), conversion = r.w(4);
    if (!r.x(5)) return INVALID_ARG;
    const o = this.obj(r.x(1));
    if (mode !== 0 && mode !== 1 || conversion !== 0 && conversion !== 1) return INVALID_ARG;
    return this.put(r.x(5), this.keys(o, mode, filter, conversion));
  }
  /** @internal */
  napi_set_property(r: Arguments) { const o = this.obj(r.x(1)); return Reflect.set(o, this.get(r.x(2)) as PropertyKey, this.get(r.x(3))) ? OK : GENERIC_FAILURE; }
  /** @internal */
  napi_get_property(r: Arguments) { const o = this.obj(r.x(1)); return this.put(r.x(3), Reflect.get(o, this.get(r.x(2)) as PropertyKey)); }
  /** @internal */
  napi_has_property(r: Arguments) { const o = this.obj(r.x(1)); this.mem.setUint8(r.x(3), Reflect.has(o, this.get(r.x(2)) as PropertyKey) ? 1 : 0); }
  /** @internal */
  napi_has_own_property(r: Arguments) {
    const o = this.obj(r.x(1)), k = this.get(r.x(2));
    if (typeof k !== 'string' && typeof k !== 'symbol') return NAME_EXPECTED;
    this.mem.setUint8(r.x(3), Object.prototype.hasOwnProperty.call(o, k) ? 1 : 0);
  }
  /** @internal */
  napi_delete_property(r: Arguments) { const o = this.obj(r.x(1)), done = Reflect.deleteProperty(o, this.get(r.x(2)) as PropertyKey); if (r.x(3)) this.mem.setUint8(r.x(3), done ? 1 : 0); }
  /** @internal */
  napi_set_named_property(r: Arguments) { const o = this.obj(r.x(1)), k = this.name(r.x(2)); return Reflect.set(o, k, this.get(r.x(3))) ? OK : GENERIC_FAILURE; }
  /** @internal */
  napi_get_named_property(r: Arguments) { const k = this.name(r.x(2)), o = this.obj(r.x(1)); return this.put(r.x(3), Reflect.get(o, k)); }
  /** @internal */
  napi_has_named_property(r: Arguments) { const o = this.obj(r.x(1)), k = this.name(r.x(2)); this.mem.setUint8(r.x(3), Reflect.has(o, k) ? 1 : 0); }
  /** @internal */
  napi_set_element(r: Arguments) { const o = this.obj(r.x(1)); return Reflect.set(o, String(r.w(2) >>> 0), this.get(r.x(3))) ? OK : GENERIC_FAILURE; }
  /** @internal */
  napi_get_element(r: Arguments) { const o = this.obj(r.x(1)); return this.put(r.x(3), Reflect.get(o, String(r.w(2) >>> 0))); }
  /** @internal */
  napi_has_element(r: Arguments) { const o = this.obj(r.x(1)); this.mem.setUint8(r.x(3), Reflect.has(o, String(r.w(2) >>> 0)) ? 1 : 0); }
  /** @internal */
  napi_delete_element(r: Arguments) { const o = this.obj(r.x(1)), done = Reflect.deleteProperty(o, String(r.w(2) >>> 0)); if (r.x(3)) this.mem.setUint8(r.x(3), done ? 1 : 0); }
  /** @internal */
  napi_define_properties(r: Arguments) {
    if (r.x(2) > 0 && !r.x(3)) return INVALID_ARG;
    const o = this.obj(r.x(1));
    return this.define(o, r.x(3), r.x(2));
  }
  /** @internal */
  napi_object_freeze(r: Arguments) { Object.freeze(this.obj(r.x(1))); }
  /** @internal */
  napi_object_seal(r: Arguments) { Object.seal(this.obj(r.x(1))); }
  /** @internal */
  napi_is_array(r: Arguments) { this.mem.setUint8(r.x(2), Array.isArray(this.get(r.x(1))) ? 1 : 0); }
  /** @internal */
  napi_get_array_length(r: Arguments) { const a = this.get(r.x(1)); if (!Array.isArray(a)) return ARRAY_EXPECTED; this.mem.setUint32(r.x(2), a.length); }
  /** @internal */
  napi_strict_equals(r: Arguments) { this.mem.setUint8(r.x(3), this.get(r.x(1)) === this.get(r.x(2)) ? 1 : 0); }
  /** @internal */
  napi_instanceof(r: Arguments) {
    if (!r.x(3)) return INVALID_ARG;
    this.mem.setUint8(r.x(3), 0);
    const c = this.obj(r.x(2));
    if (typeof c !== 'function') {
      const e: CodedError = new TypeError('Constructor must be a function');
      e.code = 'ERR_NAPI_CONS_FUNCTION';
      this.pending = e;
      return FUNCTION_EXPECTED;
    }
    this.mem.setUint8(r.x(3), this.get(r.x(1)) instanceof c ? 1 : 0);
  }
  /** @internal */
  napi_is_error(r: Arguments) { this.mem.setUint8(r.x(2), this.get(r.x(1)) instanceof Error ? 1 : 0); }
  /** @internal */
  napi_is_arraybuffer(r: Arguments) { this.mem.setUint8(r.x(2), this.get(r.x(1)) instanceof ArrayBuffer ? 1 : 0); }
  /** @internal */
  napi_is_typedarray(r: Arguments) { const v = this.get(r.x(1)); this.mem.setUint8(r.x(2), ArrayBuffer.isView(v) && !(v instanceof DataView) ? 1 : 0); }
  /** @internal */
  napi_is_dataview(r: Arguments) { this.mem.setUint8(r.x(2), this.get(r.x(1)) instanceof DataView ? 1 : 0); }
  /** @internal */
  napi_is_buffer(r: Arguments) { const v = this.get(r.x(1)); this.mem.setUint8(r.x(2), ArrayBuffer.isView(v) ? 1 : 0); }
  /** @internal */
  napi_is_date(r: Arguments) { this.mem.setUint8(r.x(2), this.get(r.x(1)) instanceof Date ? 1 : 0); }
  /** @internal */
  napi_is_promise(r: Arguments) { this.mem.setUint8(r.x(2), this.get(r.x(1)) instanceof Promise ? 1 : 0); }
  /** @internal */
  napi_create_date(r: Arguments) { return this.put(r.x(1), new Date(r.d(0))); }
  /** @internal */
  napi_get_date_value(r: Arguments) { const v = this.get(r.x(1)); if (!(v instanceof Date)) return DATE_EXPECTED; this.mem.setFloat64(r.x(2), v.getTime()); }

  /** @internal */
  // Functions and callbacks.
  napi_call_function(r: Arguments) {
    const f = this.get(r.x(2)), argc = r.x(3), argv = r.x(4), result = r.x(5), args = [];
    if (this.pending !== NONE) return PENDING_EXCEPTION;
    if (typeof f !== 'function') return INVALID_ARG;
    if (argc > 0 && !argv) return INVALID_ARG;
    if (argc) for (const h of this.mem.readArray(BigUint64Array, argv, argc)) args.push(this.get(Number(h)));
    const out = Reflect.apply(f, this.get(r.x(1)), args);
    if (result) this.put(result, out);
  }
  /** @internal */
  napi_new_instance(r: Arguments) {
    const f = this.get(r.x(1)), argc = r.x(2), argv = r.x(3), args = [];
    if (argc > 0 && !argv) return INVALID_ARG;
    if (!r.x(4)) return INVALID_ARG;
    if (typeof f !== 'function') return INVALID_ARG;
    for (let i = 0; i < argc; i++) args.push(this.get(this.mem.getPointer(argv + 8 * i)));
    return this.put(r.x(4), Reflect.construct(f, args));
  }
  /** @internal */
  // argc is in and out: the room of argv, then the number of arguments passed. The rest of argv is undefined.
  napi_get_cb_info(r: Arguments) {
    const f = this.frames[r.x(1) - 1], m = this.mem, argc = r.x(2), argv = r.x(3);
    if (argc) {
      const room = m.getPointer(argc);
      if (argv && room) {
        // The handles are written in one copy.
        const handles = new BigUint64Array(room);
        for (let i = 0; i < room; i++) handles[i] = BigInt(i < f.args.length ? this.handle(f.args[i]) : UNDEFINED);
        m.write(argv, handles);
      }
      m.setPointer(argc, f.args.length);
    }
    if (r.x(4)) this.put(r.x(4), f.self);
    if (r.x(5)) m.setPointer(r.x(5), f.data);
  }
  /** @internal */
  napi_get_new_target(r: Arguments) { const f = this.frames[r.x(1) - 1]; this.mem.setPointer(r.x(2), f.target ? this.handle(f.target) : 0); }
  /** @internal */
  napi_define_class(r: Arguments) {
    const length = r.x(2);
    if (r.x(5) > 0 && !r.x(6)) return INVALID_ARG;
    if (length < AUTO && length > 2147483647) return INVALID_ARG;
    // oxlint-disable-next-line typescript/no-this-alias -- the function expressions below have their own `this`
    const name = this.name(r.x(1), length), api = this, env = this.cur!, ctor = r.x(3), data = r.x(4);
    // A function made from a template may be called without new, and then new.target is undefined; a constructor's return value is ignored unless
    // it is an object, as for any JavaScript constructor. The name is the function's own, so that an instance prints as #<name>.
    const call = function (self: unknown, args: unknown[], target: Function | undefined) {
      const out = api.invoke(env, ctor, data, self === undefined ? globalThis : self, args, target);
      return target && !isObject(out) ? self : out;
    };
    const C = named(name, call);
    const result = this.define(C, r.x(6), r.x(5), true, C.prototype);
    if (result !== undefined) return result;
    return this.put(r.x(7), C);
  }
  /** @internal */
  napi_wrap(r: Arguments) {
    const o = this.get(r.x(1)), data = r.x(2), cb = r.x(3), hint = r.x(4), result = r.x(5);
    if (!isObject(o) || o instanceof External) return INVALID_ARG;
    if (this.wraps.has(o)) return INVALID_ARG;
    if (result && !cb) return INVALID_ARG;
    const record = cb ? this.track(o, cb, data, hint) : null;
    this.wraps.set(o, { data, record });
    if (result) this.mem.setPointer(result, this.newRef(o, 0));
  }
  /** @internal */
  napi_unwrap(r: Arguments) {
    if (!r.x(2)) return INVALID_ARG;
    const o = this.get(r.x(1));
    if (!isObject(o)) return INVALID_ARG;
    const w = this.wraps.get(o);
    if (!w) return INVALID_ARG;
    this.mem.setPointer(r.x(2), w.data);
  }
  /** @internal */
  napi_remove_wrap(r: Arguments) {
    const o = this.get(r.x(1));
    if (!isObject(o)) return INVALID_ARG;
    const w = this.wraps.get(o);
    if (!w) return INVALID_ARG;
    if (r.x(2)) this.mem.setPointer(r.x(2), w.data);
    if (w.record) this.untrack(w.record);
    this.wraps.delete(o);
  }
  /** @internal */
  napi_add_finalizer(r: Arguments) {
    const o = this.get(r.x(1));
    if (!isObject(o) || o instanceof External) return INVALID_ARG;
    this.track(o, r.x(3), r.x(2), r.x(4));
    if (r.x(5)) this.mem.setPointer(r.x(5), this.newRef(o, 0));
  }
  /** @internal */
  node_api_post_finalizer(r: Arguments) {
    const record: Finalizer = { env: this.cur!, cb: r.x(1), data: r.x(2), hint: r.x(3) };
    this.later(() => this.finalize(record));
  }
  /** @internal */
  napi_type_tag_object(r: Arguments) {
    const o = this.get(r.x(1));
    if (!isObject(o)) return OBJECT_EXPECTED;
    if (this.tags.has(o)) return INVALID_ARG;
    this.tags.set(o, [this.mem.getBigInt64(r.x(2)), this.mem.getBigInt64(r.x(2) + 8)]);
  }
  /** @internal */
  napi_check_object_type_tag(r: Arguments) {
    const t = this.tags.get(this.get(r.x(1)) as object);
    this.mem.setUint8(r.x(3), t && t[0] === this.mem.getBigInt64(r.x(2)) && t[1] === this.mem.getBigInt64(r.x(2) + 8) ? 1 : 0);
  }
  /** @internal */
  napi_create_external(r: Arguments) {
    const e = new External(r.x(1));
    if (r.x(2)) this.track(e, r.x(2), r.x(1), r.x(3));
    return this.put(r.x(4), e);
  }
  /** @internal */
  napi_get_value_external(r: Arguments) { const e = this.get(r.x(1)); if (!(e instanceof External)) return INVALID_ARG; this.mem.setPointer(r.x(2), e.data); }

  /** @internal */
  // References.
  newRef(value: unknown, count: number) {
    const id = this.nextId++;
    this.refs.set(id, { count, strong: count > 0 ? value : undefined, weak: isObject(value) ? new WeakRef(value) : null, value: isObject(value) ? undefined : value });
    return id;
  }
  /** @internal */
  napi_create_reference(r: Arguments) {
    const v = this.get(r.x(1));
    if (this.cur!.apiVersion < 10 && !isObject(v) && typeof v !== 'symbol') return INVALID_ARG;
    this.mem.setPointer(r.x(3), this.newRef(v, r.w(2) >>> 0));
  }
  /** @internal */
  napi_delete_reference(r: Arguments) { return this.refs.delete(r.x(1)) ? OK : INVALID_ARG; }
  /** @internal */
  napi_reference_ref(r: Arguments) {
    const ref = this.refs.get(r.x(1));
    if (!ref) return INVALID_ARG;
    if (ref.count++ === 0) ref.strong = ref.weak ? ref.weak.deref() : ref.value;
    if (r.x(2)) this.mem.setUint32(r.x(2), ref.count);
  }
  /** @internal */
  napi_reference_unref(r: Arguments) {
    const ref = this.refs.get(r.x(1));
    if (!ref || ref.count === 0) return GENERIC_FAILURE;
    if (--ref.count === 0) ref.strong = undefined;
    if (r.x(2)) this.mem.setUint32(r.x(2), ref.count);
  }
  /** @internal */
  // NULL once the value of a weak reference was collected.
  napi_get_reference_value(r: Arguments) {
    const ref = this.refs.get(r.x(1));
    if (!ref) return INVALID_ARG;
    const v = ref.count > 0 ? ref.strong : ref.weak ? ref.weak.deref() : ref.value;
    if (ref.weak && v === undefined) this.mem.setPointer(r.x(2), 0); else this.put(r.x(2), v);
  }
  /** @internal */
  napi_open_handle_scope(r: Arguments) { this.scopes.push({ mark: this.handles.length }); this.mem.setPointer(r.x(1), this.scopes.length); }
  /** @internal */
  napi_close_handle_scope() {
    if (this.scopes.length === 0) return 13;
    this.handles.length = this.scopes.pop()!.mark;
  }
  /** @internal */
  // The slot of the value that escapes is taken in the scope outside, before the new scope starts.
  napi_open_escapable_handle_scope(r: Arguments) {
    const slot = this.handles.push(undefined) - 1;
    this.scopes.push({ mark: this.handles.length, slot, escaped: false });
    this.mem.setPointer(r.x(1), this.scopes.length);
  }
  /** @internal */
  napi_close_escapable_handle_scope(r: Arguments) { return (this.napi_close_handle_scope as Napi)(r); }
  /** @internal */
  napi_escape_handle(r: Arguments) {
    const s = this.scopes[r.x(1) - 1];
    if (!s || s.slot === undefined) return INVALID_ARG;
    if (s.escaped) return ESCAPE_CALLED_TWICE;
    s.escaped = true;
    this.handles[s.slot] = this.get(r.x(2));
    this.mem.setPointer(r.x(3), s.slot);
  }

  /** @internal */
  // Errors and exceptions.
  napi_throw(r: Arguments) { this.pending = this.get(r.x(1)); }
  /** @internal */
  napi_throw_error(r: Arguments) { this.throwNew(Error, r); }
  /** @internal */
  napi_throw_type_error(r: Arguments) { this.throwNew(TypeError, r); }
  /** @internal */
  napi_throw_range_error(r: Arguments) { this.throwNew(RangeError, r); }
  /** @internal */
  node_api_throw_syntax_error(r: Arguments) { this.throwNew(SyntaxError, r); }
  /** @internal */
  napi_is_exception_pending(r: Arguments) { this.mem.setUint8(r.x(1), this.pending !== NONE ? 1 : 0); }
  /** @internal */
  napi_get_and_clear_last_exception(r: Arguments) {
    const e = this.pending;
    this.pending = NONE;
    return e === NONE ? (this.mem.setPointer(r.x(1), UNDEFINED), OK) : this.put(r.x(1), e);
  }
  /** @internal */
  napi_fatal_error(r: Arguments) { throw new NodeApiFatalError(r.x(0) ? this.text(r.x(0), r.x(1)) : '', r.x(2) ? this.text(r.x(2), r.x(3)) : ''); }

  /** @internal */
  // Buffers.
  napi_create_arraybuffer(r: Arguments) {
    const { buffer, at } = this.guestBuffer(r.x(1));
    if (r.x(2)) this.mem.setPointer(r.x(2), at);
    return this.put(r.x(3), buffer);
  }
  /** @internal */
  napi_create_buffer(r: Arguments) {
    const { buffer, at } = this.guestBuffer(r.x(1));
    if (r.x(2)) this.mem.setPointer(r.x(2), at);
    return this.put(r.x(3), this.bufferOf(new Uint8Array(buffer)));
  }
  /** @internal */
  napi_create_buffer_copy(r: Arguments) {
    const { buffer, at } = this.guestBuffer(r.x(1));
    if (r.x(1)) this.mem.write(at, this.mem.read(r.x(2), r.x(1)));
    if (r.x(3)) this.mem.setPointer(r.x(3), at);
    return this.put(r.x(4), this.bufferOf(new Uint8Array(buffer)));
  }
  /** @internal */
  // The bytes stay the add-on's: they are copied out now, and the add-on is told to free them when the copy is collected.
  napi_create_external_buffer(r: Arguments) {
    const bytes = this.mem.read(r.x(2), r.x(1));
    if (r.x(3)) this.track(bytes.buffer, r.x(3), r.x(2), r.x(4));
    return this.put(r.x(5), this.bufferOf(bytes));
  }
  /** @internal */
  // The bytes are copied (a JavaScript ArrayBuffer cannot be backed by memory of the guest) and the finalizer runs when the copy is collected. As with
  // V8, an external buffer with no data and no length is a detached ArrayBuffer.
  node_api_create_buffer_from_arraybuffer(r: Arguments) {
    const buffer = this.get(r.x(1)), offset = r.x(2), length = r.x(3);
    if (!(buffer instanceof ArrayBuffer)) return ARRAYBUFFER_EXPECTED;
    if (offset + length > buffer.byteLength) {
      const e: CodedError = new RangeError('The byte offset + length is out of range');
      e.code = 'ERR_OUT_OF_RANGE';
      this.pending = e;
      return GENERIC_FAILURE;
    }
    return this.put(r.x(4), this.bufferOf(new Uint8Array(buffer, offset, length)));
  }
  /** @internal */
  // As napi_create_external_arraybuffer, over a SharedArrayBuffer.
  node_api_create_external_sharedarraybuffer(r: Arguments) {
    if (typeof SharedArrayBuffer !== 'function') return GENERIC_FAILURE;
    const copy = new SharedArrayBuffer(r.x(2));
    new Uint8Array(copy).set(this.mem.read(r.x(1), r.x(2)));
    if (r.x(3)) this.track(copy, r.x(3), r.x(1), r.x(4));
    return this.put(r.x(5), copy);
  }
  /** @internal */
  napi_create_external_arraybuffer(r: Arguments) {
    if (!r.x(1) && !r.x(2)) {
      const empty = new ArrayBuffer(0);
      structuredClone(empty, { transfer: [empty] });
      return this.put(r.x(5), empty);
    }
    const bytes = this.mem.read(r.x(1), r.x(2));
    if (r.x(3)) this.track(bytes.buffer, r.x(3), r.x(1), r.x(4));
    return this.put(r.x(5), bytes.buffer);
  }
  /** @internal */
  napi_get_buffer_info(r: Arguments) {
    const v = this.get(r.x(1));
    if (!ArrayBuffer.isView(v)) return INVALID_ARG;
    if (r.x(2)) this.mem.setPointer(r.x(2), this.pin(v));
    if (r.x(3)) this.mem.setPointer(r.x(3), v.byteLength);
  }
  /** @internal */
  napi_get_arraybuffer_info(r: Arguments) {
    const v = this.get(r.x(1));
    if (!(v instanceof ArrayBuffer) && !(globalThis.SharedArrayBuffer && v instanceof SharedArrayBuffer)) return INVALID_ARG;
    if (r.x(2)) this.mem.setPointer(r.x(2), this.pin(new Uint8Array(v)));
    if (r.x(3)) this.mem.setPointer(r.x(3), v.byteLength);
  }
  /** @internal */
  node_api_is_sharedarraybuffer(r: Arguments) { this.mem.setUint8(r.x(2), globalThis.SharedArrayBuffer && this.get(r.x(1)) instanceof SharedArrayBuffer ? 1 : 0); }
  /** @internal */
  node_api_create_sharedarraybuffer(r: Arguments) {
    if (typeof SharedArrayBuffer !== 'function') return GENERIC_FAILURE;
    const buffer = new SharedArrayBuffer(r.x(1)), at = r.x(2) ? this.pin(new Uint8Array(buffer)) : 0;
    if (r.x(2)) this.mem.setPointer(r.x(2), at);
    return this.put(r.x(3), buffer);
  }
  /** @internal */
  napi_get_typedarray_info(r: Arguments) {
    const v = this.get(r.x(1));
    if (!ArrayBuffer.isView(v) || v instanceof DataView) return INVALID_ARG;
    if (r.x(2)) this.mem.setUint32(r.x(2), TYPED.findIndex((T) => T && v instanceof T));
    if (r.x(3)) this.mem.setPointer(r.x(3), (v as Uint8Array).length);
    if (r.x(4)) this.mem.setPointer(r.x(4), this.pin(v));
    if (r.x(5)) this.put(r.x(5), v.buffer);
    if (r.x(6)) this.mem.setPointer(r.x(6), v.byteOffset);
  }
  /** @internal */
  napi_create_typedarray(r: Arguments) {
    const T = TYPED[r.w(1)], length = r.x(2), buffer = this.get(r.x(3)), offset = r.x(4);
    if (!(buffer instanceof ArrayBuffer || (globalThis.SharedArrayBuffer && buffer instanceof SharedArrayBuffer))) return INVALID_ARG;
    if (!T) return INVALID_ARG;
    const size = T.BYTES_PER_ELEMENT;
    if (size > 1 && offset % size !== 0) return this.throwRange('ERR_NAPI_INVALID_TYPEDARRAY_ALIGNMENT', `start offset of ${T.name} should be a multiple of ${size}`);
    if (length * size + offset > buffer.byteLength) return this.throwRange('ERR_NAPI_INVALID_TYPEDARRAY_LENGTH', 'Invalid typed array length');
    return this.put(r.x(5), new T(buffer as ArrayBuffer, offset, length));
  }
  /** @internal */
  // napi_throw_range_error, and the status of a function that could not do its work.
  throwRange(code: string, message: string) {
    const e: CodedError = new RangeError(message);
    e.code = code;
    this.pending = e;
    return GENERIC_FAILURE;
  }
  /** @internal */
  napi_create_dataview(r: Arguments) {
    const length = r.x(1), buffer = this.get(r.x(2)), offset = r.x(3);
    if (!(buffer instanceof ArrayBuffer) && !(globalThis.SharedArrayBuffer && buffer instanceof SharedArrayBuffer)) return INVALID_ARG;
    if (length + offset > buffer.byteLength) {
      const e: CodedError = new RangeError('byte_offset + byte_length should be less than or equal to the size in bytes of the array passed in');
      e.code = 'ERR_NAPI_INVALID_DATAVIEW_ARGS';
      this.pending = e;
      return PENDING_EXCEPTION;
    }
    return this.put(r.x(4), new DataView(buffer, offset, length));
  }
  /** @internal */
  napi_get_dataview_info(r: Arguments) {
    const v = this.get(r.x(1));
    if (!(v instanceof DataView)) return INVALID_ARG;
    if (r.x(2)) this.mem.setPointer(r.x(2), v.byteLength);
    if (r.x(3)) this.mem.setPointer(r.x(3), this.pin(v));
    if (r.x(4)) this.put(r.x(4), v.buffer);
    if (r.x(5)) this.mem.setPointer(r.x(5), v.byteOffset);
  }
  /** @internal */
  // Only a sum: the runtime's own allocations are not in it.
  napi_adjust_external_memory(r: Arguments) { this.cur!.externalMemory = (this.cur!.externalMemory ?? 0n) + BigInt.asIntN(64, r.xb(1)); this.mem.setBigInt64(r.x(2), this.cur!.externalMemory); }

  /** @internal */
  // Promises and work. There is one thread that runs JavaScript, and it is the thread the guest functions run on: the `execute` of an async work
  // runs there too, after the call that queued it has returned, and `complete` after it. The work is not parallel; its result is the same.
  napi_create_promise(r: Arguments) {
    const id = this.nextId++;
    const deferred = Promise.withResolvers<unknown>();
    this.deferreds.set(id, deferred);
    this.mem.setPointer(r.x(1), id);
    return this.put(r.x(2), deferred.promise);
  }
  /** @internal */
  napi_resolve_deferred(r: Arguments) { const d = this.deferreds.get(r.x(1)); if (!d) return INVALID_ARG; this.deferreds.delete(r.x(1)); d.resolve(this.get(r.x(2))); }
  /** @internal */
  napi_reject_deferred(r: Arguments) { const d = this.deferreds.get(r.x(1)); if (!d) return INVALID_ARG; this.deferreds.delete(r.x(1)); d.reject(this.get(r.x(2))); }
  /** Rejects the promises the guest still owns after its cleanup hooks have run. */
  rejectDeferreds(reason: Error): void {
    for (const deferred of this.deferreds.values()) {
      deferred.reject(reason);
      // Mark an ignored promise handled on close. A caller can install a constructor or species that refuses the handler.
      try { void Promise.prototype.then.call(deferred.promise, undefined, () => {}); } catch { /* continue closing the other deferreds */ }
    }
    this.deferreds.clear();
  }
  /** @internal */
  napi_create_async_work(r: Arguments) {
    const id = this.nextId++;
    this.works.set(id, { env: this.cur!, execute: r.x(3), complete: r.x(4), data: r.x(5), state: 'new' });
    this.mem.setPointer(r.x(6), id);
  }
  /** @internal */
  napi_queue_async_work(r: Arguments) {
    const id = r.x(1), w = this.works.get(id);
    if (!w) return INVALID_ARG;
    w.state = 'queued';
    const run = () => this.later(() => {
      if (!this.works.has(id)) return;
      const cancelled = w.state === 'cancelled';
      if (!cancelled) this.fn(EXECUTE, w.execute)(w.env.pointer, w.data);
      if (w.complete) this.fn(COMPLETE, w.complete)(w.env.pointer, cancelled ? CANCELLED : OK, w.data);
    });
    // After the JavaScript that queued the work has run to its end, as a thread pool's completion would arrive.
    this.scheduled++;
    ((globalThis as Maybe<'setTimeout'>).setTimeout ? (f: () => void) => setTimeout(f, 0) : (f: () => void) => Promise.resolve().then(f))(() => { this.scheduled--; run(); });
  }
  /** @internal */
  napi_cancel_async_work(r: Arguments) { const w = this.works.get(r.x(1)); if (!w || w.state !== 'queued') return GENERIC_FAILURE; w.state = 'cancelled'; }
  /** @internal */
  napi_delete_async_work(r: Arguments) { return this.works.delete(r.x(1)) ? OK : INVALID_ARG; }
  /** @internal */
  // A function any thread of the guest may call: the call is queued and runs on the JavaScript thread, one call to a callback of the add-on (call_js_cb(env,
  // js_callback, context, data)) for each, as the loop of Node runs them. A guest thread whose call finds a bounded queue full gets napi_queue_full
  // whether the call blocks or not: it cannot wait for JavaScript, which runs while no guest thread does.
  napi_create_threadsafe_function(r: Arguments) {
    const id = this.nextId++, func = (r.x(1) ? this.get(r.x(1)) : undefined) as JsFunction | undefined, name = this.get(r.x(3));
    if (r.x(1) && typeof func !== 'function') return INVALID_ARG;
    if (!r.x(1) && !r.x(9)) return INVALID_ARG;
    if (r.x(5) === 0) return INVALID_ARG;
    // oxlint-disable-next-line no-unused-expressions -- the conversion throws for a Symbol, which is the check
    try { `${name}`; } catch { return STRING_EXPECTED; }
    const t: Tsfn = { id, env: this.cur!, func, max: r.x(4), threads: r.x(5), finalizeData: r.x(6), finalize: r.x(7), context: r.x(8), callJs: r.x(9), queue: [], closing: false, finalized: false, scheduled: false, refed: true };
    this.tsfns.set(id, t);
    t.record = { env: this.cur!, cb: 0, data: 0, hint: 0, tsfn: t };
    this.live.add(t.record);
    this.mem.setPointer(r.x(10), id);
  }
  /** @internal */
  napi_get_threadsafe_function_context(r: Arguments) { const t = this.tsfns.get(r.x(0)); if (!t) return INVALID_ARG; this.mem.setPointer(r.x(1), t.context); }
  /** @internal */
  napi_call_threadsafe_function(r: Arguments) {
    const t = this.tsfns.get(r.x(0));
    if (!t) return INVALID_ARG;
    if (t.closing) {
      if (t.threads === 0) return INVALID_ARG;
      t.threads--;
      return 16;
    }
    if (t.max > 0 && t.queue.length >= t.max) return 15;
    t.queue.push(r.x(1));
    this.scheduleTsfn(t);
  }
  /** @internal */
  napi_acquire_threadsafe_function(r: Arguments) {
    const t = this.tsfns.get(r.x(0));
    if (!t) return INVALID_ARG;
    if (t.closing) return 16;
    t.threads++;
  }
  /** @internal */
  napi_release_threadsafe_function(r: Arguments) {
    const t = this.tsfns.get(r.x(0)), abort = r.w(1) === 1;
    if (!t) return INVALID_ARG;
    if (t.threads === 0) return INVALID_ARG;
    t.threads--;
    if (t.threads === 0 || abort) {
      if (!t.closing) { t.closing = true; t.aborted = abort; }
      this.scheduleTsfn(t);
    }
  }
  /** @internal */
  napi_ref_threadsafe_function(r: Arguments) { const t = this.tsfns.get(r.x(1)); if (!t) return INVALID_ARG; t.refed = true; }
  /** @internal */
  napi_unref_threadsafe_function(r: Arguments) { const t = this.tsfns.get(r.x(1)); if (!t) return INVALID_ARG; t.refed = false; }
  /** @internal */
  // One queued call, or the end of the function, runs for each turn of the queue of the JavaScript thread.
  scheduleTsfn(t: Tsfn) {
    if (t.scheduled || t.finalized) return;
    t.scheduled = true;
    this.later(() => {
      t.scheduled = false;
      if (t.finalized) return;
      if (t.queue.length > 0 && !t.aborted) {
        const data = t.queue.shift();
        this.cur = t.env;
        t.env.lastError = OK;
        try {
          if (t.callJs) this.fn(CALL_JS, t.callJs)(t.env.pointer, t.func === undefined ? 0 : this.handle(t.func), t.context, data);
          else if (t.func) t.func();
        } finally {
          // An exception out of the callback is an uncaught exception of the process.
          if (this.pending !== NONE) { const e = this.pending; this.pending = NONE; this.uncaught(e); }
        }
        if (t.queue.length > 0) this.scheduleTsfn(t);
        else if (t.closing || t.threads === 0) this.scheduleTsfn(t);
        return;
      }
      if (t.closing || t.threads === 0) {
        t.finalized = true;
        this.tsfns.delete(t.id);
        this.live.delete(t.record!);
        if (t.finalize) this.fn(FINALIZE, t.finalize)(t.env.pointer, t.finalizeData, t.context);
        this.emptyTsfn(t);
      }
    });
  }
  /** @internal */
  // What is still queued when the function ends (an abort, or teardown) is handed to call_js_cb with no env and no callback, after the finalizer, so that the add-on frees what it
  // allocated for each call.
  emptyTsfn(t: Tsfn) {
    for (const data of t.queue.splice(0)) if (t.callJs) this.fn(CALL_JS, t.callJs)(0, 0, t.context, data);
  }
  /** @internal */
  // An exception that no JavaScript caller is waiting for: the embedder's hook, or thrown where nothing can catch it.
  uncaught(err: unknown) {
    if (this.onUncaught) this.onUncaught(err);
    else (globalThis.queueMicrotask ?? ((f: () => void) => Promise.resolve().then(f)))(() => { throw err; });
  }

  /** @internal */
  // No async hooks: an async context is a number nobody reads, and a callback made in it is a call.
  napi_async_init(r: Arguments) { this.mem.setPointer(r.x(3), this.nextId++); }
  /** @internal */
  napi_async_destroy() {}
  /** @internal */
  napi_open_callback_scope(r: Arguments) { this.mem.setPointer(r.x(3), this.nextId++); }
  /** @internal */
  napi_close_callback_scope() {}
  /** @internal */
  napi_make_callback(r: Arguments) {
    const f = this.get(r.x(3)), argc = r.x(4), argv = r.x(5), result = r.x(6), args = [];
    if (this.pending !== NONE) return PENDING_EXCEPTION;
    if (typeof f !== 'function') return FUNCTION_EXPECTED;
    for (let i = 0; i < argc; i++) args.push(this.get(this.mem.getPointer(argv + 8 * i)));
    const out = Reflect.apply(f, this.get(r.x(2)), args);
    if (result) this.put(result, out);
  }

  /** @internal */
  // The environment.
  napi_get_version(r: Arguments) { this.mem.setUint32(r.x(1), 10); }
  /** @internal */
  napi_get_node_version(r: Arguments) { this.mem.setPointer(r.x(1), this.cur!.version); }
  /** @internal */
  napi_module_register(r: Arguments) { if (this.constructing) this.constructing.registered = this.mem.getPointer(r.x(0) + 16); }
  /** @internal */
  napi_set_instance_data(r: Arguments) {
    this.cur!.instanceData = r.x(1);
    this.cur!.instanceFinalizer = r.x(2) ? { env: this.cur!, cb: r.x(2), data: r.x(1), hint: r.x(3) } : null;
  }
  /** @internal */
  napi_detach_arraybuffer(r: Arguments) {
    const v = this.get(r.x(1));
    if (!(v instanceof ArrayBuffer)) return ARRAYBUFFER_EXPECTED;
    if (v.resizable === undefined && typeof structuredClone !== 'function') return 20;
    structuredClone(v, { transfer: [v] });
  }
  /** @internal */
  napi_is_detached_arraybuffer(r: Arguments) { const v = this.get(r.x(1)); this.mem.setUint8(r.x(2), v instanceof ArrayBuffer && v.detached ? 1 : 0); }
  /** @internal */
  // The URL of the file of the module: where the add-on is in the root of the guest.
  node_api_get_module_file_name(r: Arguments) {
    if (!this.cur!.fileName) this.cur!.fileName = this.cstr(`file://${encodeURI(this.cur!.path)}`);
    this.mem.setPointer(r.x(1), this.cur!.fileName);
  }
  /** @internal */
  // As node does it: the `uncaughtException` handlers of the process, or the exception thrown where nothing can catch it.
  napi_fatal_exception(r: Arguments) {
    this.uncaught(this.get(r.x(1)));
  }
  /** @internal */
  napi_get_instance_data(r: Arguments) { this.mem.setPointer(r.x(1), this.cur!.instanceData); }
  /** @internal */
  napi_add_env_cleanup_hook(r: Arguments) { this.cur!.hooks.push({ fun: r.x(1), arg: r.x(2) }); }
  /** @internal */
  napi_remove_env_cleanup_hook(r: Arguments) {
    const i = this.cur!.hooks.findLastIndex((h) => !h.async && h.fun === r.x(1) && h.arg === r.x(2));
    if (i >= 0) this.cur!.hooks.splice(i, 1);
  }
  /** @internal */
  napi_add_async_cleanup_hook(r: Arguments) {
    const handle = this.nextId++, hook = { async: true, fun: r.x(1), arg: r.x(2), handle };
    this.cur!.hooks.push(hook);
    this.asyncHooks.set(handle, { env: this.cur!, hook });
    if (r.x(3)) this.mem.setPointer(r.x(3), handle);
  }
  /** @internal */
  napi_remove_async_cleanup_hook(r: Arguments) {
    const h = this.asyncHooks.get(r.x(0));
    if (!h) return INVALID_ARG;
    this.asyncHooks.delete(r.x(0));
    const i = h.env.hooks.indexOf(h.hook);
    if (i >= 0) h.env.hooks.splice(i, 1);
  }
  /** @internal */
  // oxlint-disable-next-line no-eval -- napi_run_script runs the string as a script in the global scope
  napi_run_script(r: Arguments) { const s = this.get(r.x(1)); if (typeof s !== 'string') return STRING_EXPECTED; return this.put(r.x(2), (0, eval)(s)); }
}

/**
 * The add-on called a Node-API function that this entry does not have. The call stops by name instead of answering something made up, and ends the
 * guest (see Errors below): the exception thrown out of the call is this one.
 */
export class NodeApiUnimplemented extends Error {}

/** The add-on called napi_fatal_error. Node prints the location and the message and aborts the process; here the guest ends and this is thrown. */
export class NodeApiFatalError extends Error {
  /** The location the add-on gave, as text; may be empty. */
  location: string;
  /** @internal */
  constructor(location: string, message: string) {
    super(`FATAL ERROR: ${location} ${message}`);
    this.name = 'NodeApiFatalError';
    this.location = location;
  }
}
