// A Node add-on of three functions: now(), the realtime clock of the guest in milliseconds, read when it is called; env(name), an environment string of the guest;
// say(text, fd), a write of the text to its file descriptor 1 or 2.
#include <node_api.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <unistd.h>

static napi_value Now(napi_env env, napi_callback_info info) {
  struct timespec t;
  napi_value value;
  clock_gettime(CLOCK_REALTIME, &t);
  napi_create_double(env, (double)t.tv_sec * 1000.0 + (double)t.tv_nsec / 1e6, &value);
  return value;
}

static napi_value Env(napi_env env, napi_callback_info info) {
  size_t argc = 1, n;
  napi_value argv[1], value;
  char name[64];
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  napi_get_value_string_utf8(env, argv[0], name, sizeof name, &n);
  const char *text = getenv(name);
  napi_create_string_utf8(env, text ? text : "", NAPI_AUTO_LENGTH, &value);
  return value;
}

static napi_value Say(napi_env env, napi_callback_info info) {
  size_t argc = 2, n;
  napi_value argv[2];
  char text[256];
  int32_t fd;
  napi_get_cb_info(env, info, &argc, argv, NULL, NULL);
  napi_get_value_string_utf8(env, argv[0], text, sizeof text, &n);
  napi_get_value_int32(env, argv[1], &fd);
  write(fd, text, strlen(text));
  return NULL;
}

static napi_value Init(napi_env env, napi_value exports) {
  napi_value now, getenv_fn, say;
  napi_create_function(env, "now", NAPI_AUTO_LENGTH, Now, NULL, &now);
  napi_create_function(env, "env", NAPI_AUTO_LENGTH, Env, NULL, &getenv_fn);
  napi_create_function(env, "say", NAPI_AUTO_LENGTH, Say, NULL, &say);
  napi_set_named_property(env, exports, "now", now);
  napi_set_named_property(env, exports, "env", getenv_fn);
  napi_set_named_property(env, exports, "say", say);
  return exports;
}

NAPI_MODULE(NODE_GYP_MODULE_NAME, Init)
