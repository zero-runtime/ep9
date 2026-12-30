# ep9_napi: Node-API

The C API of node's native addons (version 10) on the public functions of `ep9_vm`. `ep9 run` exports the names of `exports.txt`, so an
addon in C, C++ or Rust finds them as it does in node. What works, who may load an addon and the larger differences are in
[the README of ep9_rt](../ep9_rt/README.md), part "Native addons (Node-API)".

```text
 addon ──► src/abi/*.rs (one function of C each) ──► call.rs: env and Cx of the thread, status ──► Cx of ep9_vm
   ▲                                                                                                 │
   └── call.rs, trampoline ◄── JS calls a function of the addon ◄─────────────────────────────────────┘
 life.rs: the end of a runtime    refs.rs: references, finalizers    threads.rs: thread-safe functions, async work
```

What an addon holds is never the address of a cell. A `napi_value` is a place of the handle stack; a reference, a scope, a deferred, a
thread-safe function and the like are numbers with a generation (`slab.rs`); a `napi_callback_info` is the number of one call.

## Small differences to node 24.22.1

The number is the status of the call (0 is `napi_ok`, 9 `napi_generic_failure`, 10 `napi_pending_exception`).

| Call | node | ep9 |
|---|---|---|
| `napi_object_seal` of a typed array with elements | 0 | 10, TypeError |
| `napi_object_freeze` of one | TypeError "Cannot freeze array buffer views with elements" | TypeError "Cannot redefine property" |
| `napi_object_seal`, `napi_object_freeze` of a proxy that refuses | 10, TypeError | 9, no exception |
| `node_api_set_prototype` with a number or `undefined` | 0 | 9 |
| `node_api_set_prototype` on a proxy whose trap throws | 9 | 10 |
| a view of length 0 on a detached buffer | 0 | 10 |
| `napi_cancel_async_work` a second time | 0 | 9 |
| `napi_cancel_async_work` of work that has ended | 9 | 1 |
| `napi_get_all_property_names` with `napi_key_writable` or `napi_key_configurable` on a proxy or a String object | the filter does nothing | the filter works |
| `napi_get_last_error_info`: `engine_error_code` | a number of V8 | 0 |
| `napi_new_instance` of a value that is no constructor | 10, the TypeError names the call | 10, "The value is not a constructor" |
| a function of an addon | has own properties `arguments` and `caller` (null); `toString()` has its name | has neither |
| the keys of the prototype of `napi_define_class` | `constructor` comes last | comes first |
| `import()` in the text of `napi_run_script` | TypeError `ERR_VM_DYNAMIC_IMPORT_CALLBACK_MISSING` | loads the module |
| `import` of an addon `with { type: 'json' }` | loads it | refuses it |
| the finalizer of an external SharedArrayBuffer that lives at the end of the main thread | runs | does not run |
