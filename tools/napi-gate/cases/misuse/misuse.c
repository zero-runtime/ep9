// Wrong calls of Node-API. Each function gives the list of the statuses that the calls gave.
#include <node_api.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
#else
#include <pthread.h>
#endif

#define COUNT(a) (sizeof(a) / sizeof((a)[0]))

static napi_value list(napi_env env, const napi_status* statuses, size_t count) {
  napi_value array, n;
  if (napi_create_array_with_length(env, count, &array) != napi_ok) return NULL;
  for (size_t i = 0; i < count; i++) {
    napi_create_int32(env, (int32_t)statuses[i], &n);
    napi_set_element(env, array, (uint32_t)i, n);
  }
  return array;
}

static napi_value nothing(napi_env env, napi_callback_info info) {
  (void)env;
  (void)info;
  return NULL;
}

static void finalizer(napi_env env, void* data, void* hint) {
  (void)env;
  (void)data;
  (void)hint;
}

// The same calls for: NULL in the place of `env`, NULL results, and an exception that is pending.
static size_t calls(napi_env env, napi_value v, void** out, napi_status* s) {
  size_t n = 0;
  napi_value* value = (napi_value*)out;
  s[n++] = napi_get_undefined(env, value);
  s[n++] = napi_get_null(env, value);
  s[n++] = napi_get_global(env, value);
  s[n++] = napi_get_boolean(env, true, value);
  s[n++] = napi_create_object(env, value);
  s[n++] = napi_create_array(env, value);
  s[n++] = napi_create_array_with_length(env, 3, value);
  s[n++] = napi_create_double(env, 1.5, value);
  s[n++] = napi_create_int32(env, 1, value);
  s[n++] = napi_create_uint32(env, 1, value);
  s[n++] = napi_create_int64(env, 1, value);
  s[n++] = napi_create_string_utf8(env, "a", 1, value);
  s[n++] = napi_create_string_latin1(env, "a", 1, value);
  s[n++] = napi_create_symbol(env, NULL, value);
  s[n++] = napi_create_function(env, NULL, 0, nothing, NULL, value);
  s[n++] = napi_create_error(env, NULL, v, value);
  s[n++] = napi_typeof(env, v, (napi_valuetype*)out);
  s[n++] = napi_get_value_double(env, v, (double*)out);
  s[n++] = napi_get_value_int32(env, v, (int32_t*)out);
  s[n++] = napi_get_value_int64(env, v, (int64_t*)out);
  s[n++] = napi_get_value_bool(env, v, (bool*)out);
  s[n++] = napi_get_value_string_utf8(env, v, NULL, 0, (size_t*)out);
  s[n++] = napi_coerce_to_bool(env, v, value);
  s[n++] = napi_coerce_to_number(env, v, value);
  s[n++] = napi_coerce_to_object(env, v, value);
  s[n++] = napi_coerce_to_string(env, v, value);
  s[n++] = napi_get_prototype(env, v, value);
  s[n++] = napi_get_property_names(env, v, value);
  s[n++] = napi_set_property(env, v, v, v);
  s[n++] = napi_has_property(env, v, v, (bool*)out);
  s[n++] = napi_get_property(env, v, v, value);
  s[n++] = napi_delete_property(env, v, v, NULL);
  s[n++] = napi_has_own_property(env, v, v, (bool*)out);
  s[n++] = napi_set_named_property(env, v, "a", v);
  s[n++] = napi_has_named_property(env, v, "a", (bool*)out);
  s[n++] = napi_get_named_property(env, v, "a", value);
  s[n++] = napi_set_element(env, v, 0, v);
  s[n++] = napi_has_element(env, v, 0, (bool*)out);
  s[n++] = napi_get_element(env, v, 0, value);
  s[n++] = napi_is_array(env, v, (bool*)out);
  s[n++] = napi_get_array_length(env, v, (uint32_t*)out);
  s[n++] = napi_strict_equals(env, v, v, (bool*)out);
  s[n++] = napi_call_function(env, v, v, 0, NULL, value);
  s[n++] = napi_new_instance(env, v, 0, NULL, value);
  s[n++] = napi_instanceof(env, v, v, (bool*)out);
  s[n++] = napi_create_external(env, NULL, NULL, NULL, value);
  s[n++] = napi_get_value_external(env, v, out);
  s[n++] = napi_unwrap(env, v, out);
  s[n++] = napi_remove_wrap(env, v, NULL);
  s[n++] = napi_is_error(env, v, (bool*)out);
  s[n++] = napi_is_exception_pending(env, (bool*)out);
  s[n++] = napi_is_arraybuffer(env, v, (bool*)out);
  s[n++] = napi_create_arraybuffer(env, 4, NULL, value);
  s[n++] = napi_is_typedarray(env, v, (bool*)out);
  s[n++] = napi_create_dataview(env, 1, v, 0, value);
  s[n++] = napi_is_dataview(env, v, (bool*)out);
  s[n++] = napi_is_promise(env, v, (bool*)out);
  s[n++] = napi_run_script(env, v, value);
  s[n++] = napi_create_date(env, 1, value);
  s[n++] = napi_is_date(env, v, (bool*)out);
  s[n++] = napi_get_date_value(env, v, (double*)out);
  s[n++] = napi_create_bigint_int64(env, 1, value);
  s[n++] = napi_create_bigint_words(env, 0, 1, NULL, value);
  s[n++] = napi_get_all_property_names(env, v, napi_key_own_only, napi_key_all_properties, napi_key_keep_numbers, value);
  s[n++] = napi_get_instance_data(env, out);
  s[n++] = napi_detach_arraybuffer(env, v);
  s[n++] = napi_is_detached_arraybuffer(env, v, (bool*)out);
  s[n++] = napi_type_tag_object(env, v, NULL);
  s[n++] = napi_object_freeze(env, v);
  s[n++] = napi_object_seal(env, v);
  s[n++] = napi_is_buffer(env, v, (bool*)out);
  s[n++] = napi_create_buffer(env, 1, NULL, value);
  s[n++] = napi_get_version(env, (uint32_t*)out);
  s[n++] = napi_get_node_version(env, (const napi_node_version**)out);
  s[n++] = node_api_symbol_for(env, "a", 1, value);
  s[n++] = node_api_get_module_file_name(env, (const char**)out);
  s[n++] = napi_get_last_error_info(env, (const napi_extended_error_info**)out);
  return n;
}

static napi_value null_env(napi_env env, napi_callback_info info) {
  napi_status s[128];
  void* out[4];
  (void)info;
  size_t n = calls(NULL, NULL, out, s);
  return list(env, s, n);
}

static napi_value null_results(napi_env env, napi_callback_info info) {
  napi_status s[128];
  size_t argc = 1;
  napi_value v;
  napi_get_cb_info(env, info, &argc, &v, NULL, NULL);
  size_t n = calls(env, v, NULL, s);
  bool pending;
  napi_value e;
  napi_is_exception_pending(env, &pending);
  if (pending) napi_get_and_clear_last_exception(env, &e);
  return list(env, s, n);
}

static napi_value null_values(napi_env env, napi_callback_info info) {
  napi_status s[128];
  void* out[4];
  (void)info;
  size_t n = calls(env, NULL, out, s);
  return list(env, s, n);
}

static napi_value while_pending(napi_env env, napi_callback_info info) {
  napi_status s[128];
  void* out[4];
  size_t argc = 1;
  napi_value v, e;
  napi_get_cb_info(env, info, &argc, &v, NULL, NULL);
  napi_throw_error(env, "CODE", "pending");
  size_t n = calls(env, v, out, s);
  napi_get_and_clear_last_exception(env, &e);
  return list(env, s, n);
}

// ---- calls after which node itself is lost: only ep9 runs them ----------------------------------

static napi_value old_handles(napi_env env, napi_callback_info info) {
  napi_status s[16];
  size_t n = 0;
  napi_handle_scope scope;
  napi_escapable_handle_scope escapable;
  napi_value v, w;
  napi_valuetype t;
  (void)info;
  napi_open_handle_scope(env, &scope);
  napi_create_object(env, &v);
  napi_close_handle_scope(env, scope);
  s[n++] = napi_typeof(env, v, &t);
  s[n++] = napi_close_handle_scope(env, scope);
  s[n++] = napi_close_handle_scope(env, (napi_handle_scope)(uintptr_t)77);
  s[n++] = napi_typeof(env, (napi_value)(uintptr_t)8, &t);
  s[n++] = napi_typeof(env, (napi_value)((uintptr_t)v + 1), &t);
  s[n++] = napi_typeof(env, (napi_value)UINTPTR_MAX, &t);
  napi_open_escapable_handle_scope(env, &escapable);
  napi_create_object(env, &v);
  s[n++] = napi_escape_handle(env, escapable, v, &w);
  s[n++] = napi_escape_handle(env, escapable, v, &w);
  napi_close_escapable_handle_scope(env, escapable);
  s[n++] = napi_escape_handle(env, escapable, w, &w);
  s[n++] = napi_typeof(env, w, &t);
  return list(env, s, n);
}

static napi_callback_info kept;

static napi_value keep_info(napi_env env, napi_callback_info info) {
  (void)env;
  kept = info;
  return NULL;
}

static napi_value old_ids(napi_env env, napi_callback_info info) {
  napi_status s[40];
  size_t n = 0, argc = 0;
  uint32_t count;
  napi_value v, promise;
  napi_ref ref;
  napi_deferred deferred;
  napi_async_context context;
  napi_async_work work;
  napi_callback_scope scope;
  void* never = (void*)(uintptr_t)0x1234;
  (void)info;
  napi_create_object(env, &v);
  napi_create_reference(env, v, 1, &ref);
  s[n++] = napi_delete_reference(env, ref);
  s[n++] = napi_delete_reference(env, ref);
  s[n++] = napi_reference_ref(env, ref, &count);
  s[n++] = napi_reference_unref(env, ref, &count);
  s[n++] = napi_get_reference_value(env, ref, &v);
  s[n++] = napi_get_reference_value(env, (napi_ref)never, &v);
  napi_get_undefined(env, &v);
  napi_create_promise(env, &deferred, &promise);
  s[n++] = napi_resolve_deferred(env, deferred, v);
  s[n++] = napi_resolve_deferred(env, deferred, v);
  s[n++] = napi_reject_deferred(env, (napi_deferred)never, v);
  s[n++] = napi_get_cb_info(env, kept, &argc, NULL, NULL, NULL);
  napi_create_string_utf8(env, "name", 4, &v);
  napi_async_init(env, NULL, v, &context);
  s[n++] = napi_async_destroy(env, context);
  s[n++] = napi_async_destroy(env, context);
  s[n++] = napi_close_callback_scope(env, (napi_callback_scope)never);
  napi_open_callback_scope(env, NULL, NULL, &scope);
  s[n++] = napi_close_callback_scope(env, (napi_callback_scope)never);
  s[n++] = napi_close_callback_scope(env, scope);
  napi_create_async_work(env, NULL, v, (napi_async_execute_callback)finalizer, NULL, NULL, &work);
  s[n++] = napi_cancel_async_work(env, work);
  s[n++] = napi_delete_async_work(env, work);
  s[n++] = napi_delete_async_work(env, work);
  s[n++] = napi_queue_async_work(env, work);
  s[n++] = napi_cancel_async_work(env, (napi_async_work)never);
  s[n++] = napi_remove_async_cleanup_hook((napi_async_cleanup_hook_handle)never);
  s[n++] = napi_remove_async_cleanup_hook(NULL);
  s[n++] = napi_call_threadsafe_function((napi_threadsafe_function)never, NULL, napi_tsfn_blocking);
  s[n++] = napi_acquire_threadsafe_function(NULL);
  s[n++] = napi_release_threadsafe_function((napi_threadsafe_function)never, napi_tsfn_abort);
  s[n++] = napi_unref_threadsafe_function(env, (napi_threadsafe_function)never);
  return list(env, s, n);
}

typedef struct {
  napi_env env;
  napi_value v;
  napi_status s[128];
  size_t n;
} job;

static void other(job* j) {
  void* out[4];
  j->n = calls(j->env, j->v, out, j->s);
}

#ifdef _WIN32
static DWORD WINAPI entry(void* p) {
  other((job*)p);
  return 0;
}
#else
static void* entry(void* p) {
  other((job*)p);
  return NULL;
}
#endif

static napi_value other_thread(napi_env env, napi_callback_info info) {
  job j;
  size_t argc = 1;
  j.env = env;
  napi_get_cb_info(env, info, &argc, &j.v, NULL, NULL);
#ifdef _WIN32
  HANDLE t = CreateThread(NULL, 0, entry, &j, 0, NULL);
  WaitForSingleObject(t, INFINITE);
  CloseHandle(t);
#else
  pthread_t t;
  if (pthread_create(&t, NULL, entry, &j) != 0) return NULL;
  pthread_join(t, NULL);
#endif
  return list(env, j.s, j.n);
}

// The env of a worker that has ended (or of another runtime).
static napi_env saved;

static napi_value save_env(napi_env env, napi_callback_info info) {
  (void)info;
  saved = env;
  return NULL;
}

static napi_value use_saved_env(napi_env env, napi_callback_info info) {
  napi_status s[128];
  void* out[4];
  size_t argc = 1;
  napi_value v;
  napi_get_cb_info(env, info, &argc, &v, NULL, NULL);
  size_t n = calls(saved, v, out, s);
  return list(env, s, n);
}

// 2^23 handles with no scope: the last ones find no place.
static napi_value too_many_handles(napi_env env, napi_callback_info info) {
  napi_status s[1] = { napi_ok };
  napi_handle_scope scope;
  napi_value v;
  (void)info;
  napi_open_handle_scope(env, &scope);
  for (uint32_t i = 0; i < 9000000 && s[0] == napi_ok; i++) s[0] = napi_create_double(env, i, &v);
  napi_close_handle_scope(env, scope);
  return list(env, s, 1);
}

// 2^29 bytes, which is longer than a string can be, and a 0.
static char* long_name(size_t* length) {
  *length = (size_t)1 << 29;
  char* text = malloc(*length + 1);
  if (text == NULL) return NULL;
  memset(text, 'a', *length);
  text[*length] = 0;
  return text;
}

// ... with its length.
static napi_value long_text(napi_env env, napi_callback_info info) {
  napi_status s[8];
  size_t n = 0, length;
  napi_value v;
  bool pending;
  (void)info;
  char* text = long_name(&length);
  if (text == NULL) return NULL;
  s[n++] = napi_create_string_utf8(env, text, length, &v);
  s[n++] = napi_create_string_latin1(env, text, length, &v);
  s[n++] = napi_create_function(env, text, length, nothing, NULL, &v);
  s[n++] = napi_define_class(env, text, length, nothing, NULL, 0, NULL, &v);
  s[n++] = napi_is_exception_pending(env, &pending);
  s[n++] = pending ? napi_pending_exception : napi_ok;
  free(text);
  return list(env, s, n);
}

// ... as a name that ends with a 0.
static napi_value long_names(napi_env env, napi_callback_info info) {
  napi_status s[12];
  size_t n = 0, length;
  napi_value object, v;
  bool has;
  (void)info;
  char* text = long_name(&length);
  if (text == NULL) return NULL;
  napi_create_object(env, &object);
  s[n++] = napi_create_string_utf8(env, text, NAPI_AUTO_LENGTH, &v);
  s[n++] = napi_set_named_property(env, object, text, object);
  s[n++] = napi_has_named_property(env, object, text, &has);
  s[n++] = napi_get_named_property(env, object, text, &v);
  napi_property_descriptor p = { text, NULL, NULL, NULL, NULL, object, napi_default, NULL };
  s[n++] = napi_define_properties(env, object, 1, &p);
  s[n++] = napi_throw_error(env, NULL, text);
  s[n++] = napi_is_exception_pending(env, &has);
  s[n++] = has ? napi_pending_exception : napi_ok;
  free(text);
  return list(env, s, n);
}

NAPI_MODULE_INIT() {
  static const struct {
    const char* name;
    napi_callback f;
  } all[] = {
    { "nullEnv", null_env }, { "nullResults", null_results }, { "nullValues", null_values },
    { "whilePending", while_pending }, { "oldHandles", old_handles }, { "keepInfo", keep_info },
    { "oldIds", old_ids }, { "otherThread", other_thread }, { "saveEnv", save_env },
    { "useSavedEnv", use_saved_env }, { "tooManyHandles", too_many_handles },
    { "longText", long_text }, { "longNames", long_names },
  };
  for (size_t i = 0; i < COUNT(all); i++) {
    napi_value f;
    if (napi_create_function(env, all[i].name, NAPI_AUTO_LENGTH, all[i].f, NULL, &f) != napi_ok) return NULL;
    if (napi_set_named_property(env, exports, all[i].name, f) != napi_ok) return NULL;
  }
  return exports;
}
