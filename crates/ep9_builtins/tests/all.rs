//! Every test file of this folder but those of `all_serial.rs`, as the modules of 1 test binary.
//!
//! Why: a release test binary is 1 fat-LTO link of the whole engine. The CI job "release tests"
//! made 59 of them, 1 for each file; with this file and `all_serial.rs` it makes 2 (CI-TIME).
//!
//! `Cargo.toml` gives both `test = false`, and each file stays a test target of its own. So
//! `cargo test -p ep9_builtins` runs each test once, in the binary of its file, and
//! `--test all` and `--test all_serial -- --test-threads=1` run each test once, in 2 binaries.
//! A new test file needs its 2 lines here or in `all_serial.rs`: a test of `table.rs` fails
//! without them, and it says which list (`table.rs` runs in a plain `cargo test` too).
#![allow(clippy::duplicate_mod)] // each file says `mod common;`

#[path = "array_buffer.rs"]
mod array_buffer;
#[path = "array_from_async.rs"]
mod array_from_async;
#[path = "async_fn.rs"]
mod async_fn;
#[path = "async_gen.rs"]
mod async_gen;
#[path = "atomics.rs"]
mod atomics;
#[path = "base64.rs"]
mod base64;
#[path = "bigint.rs"]
mod bigint;
#[path = "boolean.rs"]
mod boolean;
#[path = "bound.rs"]
mod bound;
#[path = "class_fields.rs"]
mod class_fields;
#[path = "collections.rs"]
mod collections;
#[path = "date.rs"]
mod date;
#[path = "disposable.rs"]
mod disposable;
#[path = "eval_lazy.rs"]
mod eval_lazy;
#[path = "facts_export.rs"]
mod facts_export;
#[path = "far_keys.rs"]
mod far_keys;
#[path = "function.rs"]
mod function;
#[path = "function_to_string.rs"]
mod function_to_string;
#[path = "gc_at_poll.rs"]
mod gc_at_poll;
#[path = "generator.rs"]
mod generator;
#[path = "getter_direct.rs"]
mod getter_direct;
#[path = "global.rs"]
mod global;
#[path = "guarded_global.rs"]
mod guarded_global;
#[path = "import_hook.rs"]
mod import_hook;
#[path = "intern_at_load.rs"]
mod intern_at_load;
#[path = "iterator.rs"]
mod iterator;
#[path = "json.rs"]
mod json;
#[path = "json_raw.rs"]
mod json_raw;
#[path = "lazy_namespace.rs"]
mod lazy_namespace;
#[path = "lookup_cache.rs"]
mod lookup_cache;
#[path = "math.rs"]
mod math;
#[path = "module.rs"]
mod module;
#[path = "module_hooks.rs"]
mod module_hooks;
#[path = "module_source.rs"]
mod module_source;
#[path = "number.rs"]
mod number;
#[path = "object.rs"]
mod object;
#[path = "object_fronts.rs"]
mod object_fronts;
#[path = "presets_object_model.rs"]
mod presets_object_model;
#[path = "primitive_wrappers.rs"]
mod primitive_wrappers;
#[path = "private_ic.rs"]
mod private_ic;
#[path = "proxy.rs"]
mod proxy;
#[path = "realm.rs"]
mod realm;
#[path = "realm_r5.rs"]
mod realm_r5;
#[path = "redeclare.rs"]
mod redeclare;
#[path = "reference_order.rs"]
mod reference_order;
#[path = "reflect.rs"]
mod reflect;
#[path = "regexp.rs"]
mod regexp;
#[path = "rx_mjsunit.rs"]
mod rx_mjsunit;
#[path = "snapshot.rs"]
mod snapshot;
#[path = "spec_builtins2.rs"]
mod spec_builtins2;
#[path = "spec_builtins3.rs"]
mod spec_builtins3;
#[path = "spec_builtins4.rs"]
mod spec_builtins4;
#[path = "spec_builtins5.rs"]
mod spec_builtins5;
#[path = "string.rs"]
mod string;
#[path = "symbol.rs"]
mod symbol;
#[path = "table.rs"]
mod table;
#[path = "typed_array.rs"]
mod typed_array;
#[path = "typed_array_from_of.rs"]
mod typed_array_from_of;
#[path = "typed_array_hooks.rs"]
mod typed_array_hooks;
#[path = "typed_array_proto.rs"]
mod typed_array_proto;
#[path = "vm_small.rs"]
mod vm_small;
#[path = "weakref.rs"]
mod weakref;
#[path = "with_stmt.rs"]
mod with_stmt;
