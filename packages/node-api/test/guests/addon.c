/* The smallest add-on: only the Node-API, with the napi_ symbols left undefined as a published add-on has them. */
#include <node_api.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define CHECK(call) do { if ((call) != napi_ok) { napi_throw_error(env, NULL, #call); return NULL; } } while (0)

static napi_value hello(napi_env env, napi_callback_info info) {
  napi_value out;
  (void) info;
  CHECK(napi_create_string_utf8(env, "hello from arm64", NAPI_AUTO_LENGTH, &out));
  return out;
}
static napi_value add(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2], out;
  double a, b;
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  if (argc < 2) { napi_throw_type_error(env, "ERR_ARGS", "add takes two numbers"); return NULL; }
  CHECK(napi_get_value_double(env, argv[0], &a));
  CHECK(napi_get_value_double(env, argv[1], &b));
  CHECK(napi_create_double(env, a + b, &out));
  return out;
}
/* callBack(f, x): the result of f(x), called with the global object as this. */
static napi_value call_back(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2], global, out;
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  CHECK(napi_get_global(env, &global));
  if (napi_call_function(env, global, argv[0], 1, argv + 1, &out) != napi_ok) return NULL;  /* the exception of f stays pending */
  return out;
}
static napi_value make_object(napi_env env, napi_callback_info info) {
  napi_value out, answer;
  (void) info;
  CHECK(napi_create_object(env, &out));
  CHECK(napi_create_int32(env, 42, &answer));
  CHECK(napi_set_named_property(env, out, "answer", answer));
  return out;
}
/* upper(s): a string through guest memory both ways, with memory of the C library. */
static napi_value upper(napi_env env, napi_callback_info info) {
  size_t argc = 1, n;
  napi_value argv[1], out;
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  CHECK(napi_get_value_string_utf8(env, argv[0], NULL, 0, &n));
  char *s = malloc(n + 1);
  CHECK(napi_get_value_string_utf8(env, argv[0], s, n + 1, &n));
  for (size_t i = 0; i < n; i++) if (s[i] >= 'a' && s[i] <= 'z') s[i] -= 32;
  napi_status st = napi_create_string_utf8(env, s, n, &out);
  free(s);
  CHECK(st);
  return out;
}
/* A class with a native object behind each instance: Counter(start), increment(), a value accessor, and a finalizer. */
static int live;
static void counter_free(napi_env env, void *data, void *hint) { (void) env; (void) hint; free(data); live--; }
static napi_value counter_new(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value argv[1], self;
  CHECK(napi_get_cb_info(env, info, &argc, argv, &self, NULL));
  int32_t *n = calloc(1, sizeof *n);
  if (argc > 0) napi_get_value_int32(env, argv[0], n);
  CHECK(napi_wrap(env, self, n, counter_free, NULL, NULL));
  live++;
  return self;
}
static napi_value counter_increment(napi_env env, napi_callback_info info) {
  napi_value self, out;
  void *n;
  CHECK(napi_get_cb_info(env, info, NULL, NULL, &self, NULL));
  CHECK(napi_unwrap(env, self, &n));
  CHECK(napi_create_int32(env, ++*(int32_t *) n, &out));
  return out;
}
static napi_value counter_value(napi_env env, napi_callback_info info) {
  napi_value self, out;
  void *n;
  CHECK(napi_get_cb_info(env, info, NULL, NULL, &self, NULL));
  CHECK(napi_unwrap(env, self, &n));
  CHECK(napi_create_int32(env, *(int32_t *) n, &out));
  return out;
}
static napi_value live_counters(napi_env env, napi_callback_info info) {
  napi_value out;
  (void) info;
  CHECK(napi_create_int32(env, live, &out));
  return out;
}
/* keep(v) holds v by a reference; kept() gives it back. */
static napi_ref held;
static napi_value keep(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value argv[1];
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  if (held) CHECK(napi_delete_reference(env, held));
  CHECK(napi_create_reference(env, argv[0], 1, &held));
  return NULL;
}
static napi_value kept(napi_env env, napi_callback_info info) {
  napi_value out;
  (void) info;
  CHECK(napi_get_reference_value(env, held, &out));
  return out;
}
/* sum(buffer): the bytes of a Buffer or a Uint8Array, read in guest memory. fill(n): a new Buffer of n bytes 0, 1, 2, ... */
static napi_value sum(napi_env env, napi_callback_info info) {
  size_t argc = 1, n;
  napi_value argv[1], out;
  void *data;
  uint32_t total = 0;
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  CHECK(napi_get_buffer_info(env, argv[0], &data, &n));
  for (size_t i = 0; i < n; i++) total += ((unsigned char *) data)[i];
  CHECK(napi_create_uint32(env, total, &out));
  return out;
}
static napi_value fill(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value argv[1], out;
  uint32_t n;
  void *data;
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  CHECK(napi_get_value_uint32(env, argv[0], &n));
  CHECK(napi_create_buffer(env, n, &data, &out));
  for (uint32_t i = 0; i < n; i++) ((unsigned char *) data)[i] = (unsigned char) i;
  return out;
}
/* What the tests observe of teardown: a line on the standard output, written at once (no buffer of the C library in between). */
static void say(const char *s) { (void) !write(1, s, strlen(s)); }

/* externalBuffer(): a Buffer over memory of the add-on, whose finalizer says so. */
static void external_free(napi_env env, void *data, void *hint) { (void) env; (void) hint; free(data); say("external buffer finalized\n"); }
static napi_value external_buffer(napi_env env, napi_callback_info info) {
  napi_value out;
  (void) info;
  CHECK(napi_create_external_buffer(env, 16, malloc(16), external_free, NULL, &out));
  return out;
}
/* latin1(n): a string made from n bytes 0x80 .. 0x9f, repeated. */
static napi_value latin1(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value argv[1], out;
  uint32_t n;
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  CHECK(napi_get_value_uint32(env, argv[0], &n));
  char *s = malloc(n);
  for (uint32_t i = 0; i < n; i++) s[i] = (char) (0x80 + i % 0x20);
  napi_status st = napi_create_string_latin1(env, s, n, &out);
  free(s);
  CHECK(st);
  return out;
}
/* queueWork(): an async work whose two functions say that they ran. */
static void work_execute(napi_env env, void *data) { (void) env; (void) data; say("work executed\n"); }
static void work_complete(napi_env env, napi_status status, void *data) { (void) env; (void) status; (void) data; say("work completed\n"); }
static napi_value queue_work(napi_env env, napi_callback_info info) {
  napi_value name;
  napi_async_work work;
  (void) info;
  CHECK(napi_create_string_utf8(env, "work", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_create_async_work(env, NULL, name, work_execute, work_complete, NULL, &work));
  CHECK(napi_queue_async_work(env, work));
  return NULL;
}
/* The finalizer and the call_js_cb of the thread-safe functions below say what they were given: a call that finds no env is one that is dropped at the end. */
static void items_finalize(napi_env env, void *data, void *hint) { (void) env; (void) data; (void) hint; say("tsfn finalized\n"); }
static void call_js(napi_env env, napi_value f, void *context, void *data) {
  napi_value arg, undefined;
  char line[64];
  (void) context;
  if (env == NULL) {
    snprintf(line, sizeof line, "item %ld without env\n", (long) data);
    say(line);
    return;
  }
  napi_create_int32(env, (int32_t) (long) data, &arg);
  napi_get_undefined(env, &undefined);
  napi_call_function(env, undefined, f, 1, &arg, NULL);
}

/* abortItems(f, n): a thread-safe function with n calls queued from this thread and then released with napi_tsfn_abort. */
static napi_value abort_items(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2], name;
  napi_threadsafe_function fn;
  uint32_t n;
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  CHECK(napi_get_value_uint32(env, argv[1], &n));
  CHECK(napi_create_string_utf8(env, "items", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_create_threadsafe_function(env, argv[0], NULL, name, 0, 1, NULL, items_finalize, NULL, call_js, &fn));
  for (uint32_t i = 0; i < n; i++) napi_call_threadsafe_function(fn, (void *) (long) i, napi_tsfn_nonblocking);
  napi_release_threadsafe_function(fn, napi_tsfn_abort);
  return NULL;
}
/* lastErrorAfterTsfnCall(f): the error code of napi_get_last_error_info after a failed call (a string where a number is wanted) and a call of a thread-safe function. */
static void quiet_call_js(napi_env env, napi_value f, void *context, void *data) { (void) env; (void) f; (void) context; (void) data; }
static napi_value last_error_after_tsfn_call(napi_env env, napi_callback_info info) {
  size_t argc = 1;
  napi_value argv[1], name, out;
  napi_threadsafe_function fn;
  const napi_extended_error_info *last;
  double d;
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  CHECK(napi_create_string_utf8(env, "last", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_create_threadsafe_function(env, argv[0], NULL, name, 0, 1, NULL, NULL, NULL, quiet_call_js, &fn));
  napi_get_value_double(env, name, &d);
  napi_call_threadsafe_function(fn, NULL, napi_tsfn_nonblocking);
  napi_get_last_error_info(env, &last);
  int32_t code = (int32_t) last->error_code;
  napi_release_threadsafe_function(fn, napi_tsfn_release);
  CHECK(napi_create_int32(env, code, &out));
  return out;
}

/* A thread of the add-on that calls back into JavaScript through a thread-safe function: startThread(f, n) makes a thread that calls f(i) for i = 0 .. n - 1 from its own
   thread, and releases the function. The calls run on the JavaScript side when the embedder pumps. */
struct job { napi_threadsafe_function fn; int n; };
static void *thread_main(void *p) {
  struct job *j = p;
  for (int i = 0; i < j->n; i++) napi_call_threadsafe_function(j->fn, (void *) (long) i, napi_tsfn_nonblocking);
  napi_release_threadsafe_function(j->fn, napi_tsfn_release);
  free(j);
  return NULL;
}
static napi_value start_thread(napi_env env, napi_callback_info info) {
  size_t argc = 2;
  napi_value argv[2], name;
  uint32_t n;
  pthread_t t;
  struct job *j = malloc(sizeof *j);
  CHECK(napi_get_cb_info(env, info, &argc, argv, NULL, NULL));
  CHECK(napi_get_value_uint32(env, argv[1], &n));
  CHECK(napi_create_string_utf8(env, "thread", NAPI_AUTO_LENGTH, &name));
  CHECK(napi_create_threadsafe_function(env, argv[0], NULL, name, 0, 1, NULL, items_finalize, NULL, call_js, &j->fn));
  j->n = (int) n;
  pthread_create(&t, NULL, thread_main, j);
  pthread_detach(t);
  return NULL;
}
/* Calls a Node-API function that @armuser/node-api does not have: the call stops by name. */
static napi_value uv_loop(napi_env env, napi_callback_info info) {
  struct uv_loop_s *loop;
  (void) info;
  CHECK(napi_get_uv_event_loop(env, &loop));
  return NULL;
}

static void export_cleanup(void *data) { (void) data; say("exports closed\n"); }

NAPI_MODULE_INIT() {
  const char *key = getenv("ARMUSER_TEST_EXPORT");
  if (key) {
    napi_value global;
    CHECK(napi_add_env_cleanup_hook(env, export_cleanup, NULL));
    CHECK(napi_get_global(env, &global));
    CHECK(napi_get_named_property(env, global, key, &exports));
    return exports;
  }
  napi_value ctor;
  const napi_property_descriptor methods[] = {
    { "hello", NULL, hello, NULL, NULL, NULL, napi_default, NULL },
    { "add", NULL, add, NULL, NULL, NULL, napi_default, NULL },
    { "callBack", NULL, call_back, NULL, NULL, NULL, napi_default, NULL },
    { "makeObject", NULL, make_object, NULL, NULL, NULL, napi_default, NULL },
    { "upper", NULL, upper, NULL, NULL, NULL, napi_default, NULL },
    { "liveCounters", NULL, live_counters, NULL, NULL, NULL, napi_default, NULL },
    { "keep", NULL, keep, NULL, NULL, NULL, napi_default, NULL },
    { "kept", NULL, kept, NULL, NULL, NULL, napi_default, NULL },
    { "sum", NULL, sum, NULL, NULL, NULL, napi_default, NULL },
    { "fill", NULL, fill, NULL, NULL, NULL, napi_default, NULL },
    { "externalBuffer", NULL, external_buffer, NULL, NULL, NULL, napi_default, NULL },
    { "latin1", NULL, latin1, NULL, NULL, NULL, napi_default, NULL },
    { "queueWork", NULL, queue_work, NULL, NULL, NULL, napi_default, NULL },
    { "abortItems", NULL, abort_items, NULL, NULL, NULL, napi_default, NULL },
    { "lastErrorAfterTsfnCall", NULL, last_error_after_tsfn_call, NULL, NULL, NULL, napi_default, NULL },
    { "startThread", NULL, start_thread, NULL, NULL, NULL, napi_default, NULL },
    { "uvLoop", NULL, uv_loop, NULL, NULL, NULL, napi_default, NULL },
  };
  const napi_property_descriptor members[] = {
    { "increment", NULL, counter_increment, NULL, NULL, NULL, napi_default, NULL },
    { "value", NULL, NULL, counter_value, NULL, NULL, napi_default, NULL },
  };
  CHECK(napi_define_properties(env, exports, sizeof methods / sizeof *methods, methods));
  CHECK(napi_define_class(env, "Counter", NAPI_AUTO_LENGTH, counter_new, NULL, 2, members, &ctor));
  CHECK(napi_set_named_property(env, exports, "Counter", ctor));
  return exports;
}
