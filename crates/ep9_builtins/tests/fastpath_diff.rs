//! FASTDIFF: the fast-path differential tests (09-milestones.md:108 "every human fast path
//! matches its spec-layer path: 0 mismatches"; 10-quality.md:71, every PR from M2; plan v12
//! V12-D30 and rule 73; M7-P0 CALLHOST).
//!
//! A human fast path is hand-written code that skips spec steps under a guard, with the spec
//! steps beside it in the same build. [`INVENTORY`] lists every one at B0 (the grep
//! `fast path` over `ep9_vm` and `ep9_builtins`, the RX0b list of `regexp/symbols.rs` and the
//! JSON string slice of `json/parse.rs`), the fast paths that the same "is this still the
//! intrinsic?" test guards (`builtins::existing_function`, `Cx::is_builtin`), the
//! M7-P0 CALLHOST paths and the M7-P3 CONSTRUCT row. Each row says how its spec steps run:
//!
//! ```text
//! Off::Switch  Cx::set_human_fast_paths(false) turns it off (ep9_vm call::human_fast_paths):
//!              each case runs with the fast paths on and off, and both runs must agree
//! Off::Guard   it does not read the switch yet; each case has a second form whose guard
//!              fails (an own property, a wrapper function, a boxed value), so the spec
//!              steps run; the two forms must agree, and each form on and off too
//! ```
//!
//! A run gives the printed lines and the uncaught exception ("Name: message"). The cases of
//! the Switch rows also run under GC stress (a collection at each allocation), on and off.
//! Route P0-FASTHITS: a run also gives the hit count of each Switch fast path (ep9_vm feature
//! `fastdiff-hits`, `internals::take_fastdiff_hits`). Over its cases, a Switch row must count at
//! least 1 hit with the fast paths on and 0 with them off: 0 mismatches from cases that never
//! took the fast path is no evidence.
//!
//! The JSON report (schema `ep9-fastdiff/v1`, the form that `cargo xtask m2-exit` item 5
//! reads): the ep9 commit and whether its tree was dirty (`commit`, `dirty`; `null` when git
//! cannot say), `fast_paths[]` with each fast path's `name`, `cases` and `mismatches` (and for
//! a Switch row `hits_on` and `hits_off`), and the totals. It goes to `$EP9_FASTDIFF_JSON` if set, else to
//! `$CARGO_TARGET_TMPDIR/fastdiff.json`. `EP9_FASTDIFF_DUMP=<dir>` also writes each case
//! form as a `.js` file (with `print`), so node can run it.
//!
//! Grep hits that are not a human fast path (no spec steps beside them in the same build):
//! the profile records of `profile.rs` (they name the T0 operator fast bodies, row
//! `t0-operators`), the IC hit counters of `ic.rs` (row `ic-named`), `feedback.rs` (the
//! T0 call count, row `t0-call`), `interp/slow/mod.rs:265` (a VM or BytecodeGen bug report),
//! `fuse.rs:652` and `fuse.rs:969` (the fuse readers of a fast path: rows `regexp-flags` and
//! the H31 fuses), `realm.rs:52`, `builtins.rs:1504` and `abi/regexp.rs:18` (the identity
//! test itself), and `facts_export.rs:539` (a facts lookup, no fast path).

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::PathBuf;

use ep9_frontend::{CompileOptions, SourceOpts, Strictness};
use ep9_heap::HeapConfig;
use ep9_vm::{Args, Cx, Isolate, IsolateConfig, JsResult, Local};

/// How the spec steps of a fast path run in its cases.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Off {
    /// `Cx::set_human_fast_paths(false)` turns it off.
    Switch,
    /// The second form of each case fails its guard.
    Guard,
}

/// One human fast path.
struct FastPath {
    id: &'static str,
    /// Where it is (at B0, or the M7-P0 file for a CALLHOST path).
    site: &'static str,
    off: Off,
    what: &'static str,
}

/// One case: `src`, and for a Guard row `spec`, the form whose guard fails.
struct Case {
    path: &'static str,
    name: &'static str,
    src: &'static str,
    spec: Option<&'static str>,
}

/// The 2 forms of an `iter-direct` case: with the built-in `next` of the array iterators, and with a
/// function around it, so that each step is a call and a result object.
macro_rules! iter_direct {
    ($path:literal, $name:literal, $body:literal) => {
        Case {
            path: $path,
            name: $name,
            src: concat!("var WRAP = false;\n", $body),
            spec: Some(concat!("var WRAP = true;\n", $body)),
        }
    };
}

const INVENTORY: &[FastPath] = &[
    // ---- M7-P0 CALLHOST (the switch) ----
    FastPath {
        id: "host-entry",
        site: "crates/ep9_vm/src/interp/slow/call.rs host_entry",
        off: Off::Switch,
        what: "the decode-free entry of a host callee in the 9 fixed-operand call shapes, and of \
               an unprefixed Construct of a host constructor (host_construct, M8-P2 \
               TS-HOSTCALL)",
    },
    FastPath {
        id: "forward-apply",
        site: "crates/ep9_vm/src/interp/slow/call.rs forward (apply); crates/ep9_vm/src/call.rs \
               forward_frame (the T0 form in interp/ops.rs call_fast, M7-P4 LEVER-3; x86-64 \
               without spike-native: interp/ops.rs forward_or_call, M8-P0)",
        off: Off::Switch,
        what: "f.apply(thisArg, list) of a bytecode f with an unmodified arguments object, a \
               packed Array, undefined or null: the frame pushed from the source; of a host \
               function f of the same realm: its host call from the source",
    },
    FastPath {
        id: "forward-call",
        site: "crates/ep9_vm/src/interp/slow/call.rs forward (call); crates/ep9_vm/src/call.rs \
               forward_frame (the T0 form in interp/ops.rs call_fast, M7-P4 LEVER-3; x86-64 \
               without spike-native: interp/ops.rs forward_or_call, M8-P0)",
        off: Off::Switch,
        what: "f.call(thisArg, ...args) of a bytecode f: the frame pushed from the registers; of \
               a host function f of the same realm: its host call from the registers",
    },
    // ---- M9 OXC-W2-HOSTCALL (the switch) ----
    FastPath {
        id: "host-call-property",
        site: "crates/ep9_vm/src/interp/slow/call.rs call_property (from the cold body of \
               CallProperty0-2, interp/ops.rs call_property_cold and forward_or_call)",
        off: Off::Switch,
        what: "a host callee of an unprefixed CallProperty0, CallProperty1 or CallProperty2 \
               that is not apply or call of a function: the host call with the argument count and \
               the operand places known, no opcode decode; `charCodeAt` on a flat string with an int32 index in range: the code unit with no host call (M15-P1 CHARCODE)",
    },
    // ---- the lane host-calls (the switch) ----
    FastPath {
        id: "host-leaf",
        site: "crates/ep9_vm/src/leaf.rs (from interp/slow/call.rs call_fixed, bound_answer for a \
               bound function, and call_forwarder for f.call and f.apply)",
        off: Off::Switch,
        what: "a call of a host function with a leaf form (ep9_builtins/src/leaves.rs) for \
               this argument count: the result with no host frame, when the form knows it; all \
               forms and their ways out: tests/host_leaf.rs",
    },
    // ---- B0, the switch ----
    FastPath {
        id: "args-create",
        site: "crates/ep9_vm/src/arguments.rs:64 (create_fast, :252)",
        off: Off::Switch,
        what: "a new arguments object takes the realm's cached shape (V10-D11)",
    },
    FastPath {
        id: "clfal-length",
        site: "crates/ep9_vm/src/arguments.rs:578 (list_length)",
        off: Off::Switch,
        what: "CreateListFromArrayLike reads the length of an unmodified arguments object in \
               place",
    },
    FastPath {
        id: "clfal-elements",
        site: "crates/ep9_vm/src/arguments.rs:598 (list_element; abi/mod.rs create_list_from_array_like)",
        off: Off::Switch,
        what: "CreateListFromArrayLike reads a present Array or arguments element in place \
               (switched from M7-P0 fixer r2, Codex r1 CALLHOST-1)",
    },
    // ---- B0, a guard form ----
    FastPath {
        id: "t0-call",
        site: "crates/ep9_vm/src/interp/ops.rs:402 (call_fast; x86-64 form call.rs:960)",
        off: Off::Guard,
        what: "the T0 JS-to-JS call: the frame pushed in the handler",
    },
    // ---- M7-P3 CONSTRUCT, a guard form ----
    FastPath {
        id: "construct-site",
        site: "crates/ep9_vm/src/construct_ic.rs fast (the Construct handler, interp/ops.rs)",
        off: Off::Guard,
        what: "`new F(...)` of a plain bytecode constructor at a monomorphic site: `this` from \
               the site's initial shape, the stub and callee frames written in the handler",
    },
    FastPath {
        id: "t0-operators",
        site: "crates/ep9_vm/src/profile.rs:513-666 (the T0 operator fast bodies); interp/slow/ops_misc.rs:130, :137",
        off: Off::Guard,
        what: "int32 and number pairs of the arithmetic, compare, ToBoolean and strict equality \
               handlers; the ToBoolean cell test (T'): a symbol or an object is true with no call",
    },
    FastPath {
        id: "ic-named",
        site: "crates/ep9_vm/src/ic.rs:1964 (IC hits)",
        off: Off::Guard,
        what: "a named load or store answered by the inline cache",
    },
    FastPath {
        id: "ic-global",
        site: "crates/ep9_vm/src/ic.rs:693-770 (the global IC hits, M7-P2 GLOBALS)",
        off: Off::Guard,
        what: "a global load or store (LdaGlobal, LdaGlobalInsideTypeof, StaGlobal) answered by \
               the inline cache",
    },
    FastPath {
        id: "keyed-access",
        site: "crates/ep9_vm/src/interp/ops.rs:1166 (the GetKeyedProperty array path); keyed_ic.rs:161 (fast_set), :230 (the store grow case)",
        off: Off::Guard,
        what: "an int32 key on a dense element store; the StoreKeyed grow case (a hole fill, or an append at or past length inside the capacity, no kind transition)",
    },
    FastPath {
        id: "define-own",
        site: "crates/ep9_vm/src/property.rs:14, :783 (define)",
        off: Off::Guard,
        what: "CreateDataPropertyOrThrow: a new key on an extensible object, or a configurable \
               data property",
    },
    FastPath {
        id: "iter-array",
        site: "crates/ep9_vm/src/interp/slow/iter.rs:17, :67 (Builtin::Array); abi/iter.rs:16",
        off: Off::Guard,
        what: "GetIterator of an Array with %Array.prototype.values%: an element copy",
    },
    FastPath {
        id: "iter-string",
        site: "crates/ep9_vm/src/interp/slow/iter.rs:67 (Builtin::String)",
        off: Off::Guard,
        what: "GetIterator of a string primitive: a code point split",
    },
    FastPath {
        id: "iter-typed-array",
        site: "crates/ep9_vm/src/interp/slow/iter.rs (Builtin::TypedArray, copy_typed_array; \
               M9-P4 TA-SPREAD-FAST)",
        off: Off::Guard,
        what: "CreateArrayFromIterable of an in-bounds TypedArray whose method is this realm's \
               %TypedArray.prototype.values%, with the intrinsic %ArrayIteratorPrototype%.next: \
               an element copy",
    },
    FastPath {
        id: "array-tostring",
        site: "crates/ep9_vm/src/natives.rs:1546",
        off: Off::Guard,
        what: "Array.prototype.toString with the builtin join: join without a call",
    },
    FastPath {
        id: "instanceof",
        site: "crates/ep9_vm/src/instance_ic.rs:336; property.rs:1277",
        off: Off::Guard,
        what: "instanceof with the builtin @@hasInstance: OrdinaryHasInstance in place",
    },
    FastPath {
        id: "regexp-exec",
        site: "crates/ep9_builtins/src/regexp.rs:24; regexp/exec.rs:373",
        off: Off::Guard,
        what: "RegExpExec with the builtin exec: RegExpBuiltinExec into a MatchRecord",
    },
    FastPath {
        id: "regexp-split",
        site: "crates/ep9_builtins/src/regexp/symbols.rs:11, :794",
        off: Off::Guard,
        what: "@@split with %RegExp% and the builtin exec: one search per piece",
    },
    FastPath {
        id: "regexp-flags",
        site: "crates/ep9_builtins/src/regexp/symbols.rs:45, :60, :1008; ep9_vm regexp.rs:1026, :1064",
        off: Off::Guard,
        what: "the flags text from [[RegExpRecord]] for a RegExp with its initial shape (RX0b)",
    },
    FastPath {
        id: "regexp-subject",
        site: "crates/ep9_builtins/src/regexp/symbols.rs:182, :276, :1008; regexp/exec.rs:58",
        off: Off::Guard,
        what: "the subject S read in place by range (RX0b)",
    },
    FastPath {
        id: "json-string",
        site: "crates/ep9_builtins/src/json/parse.rs:743",
        off: Off::Guard,
        what: "a JSON string with no escape: a slice of the text",
    },
    // ---- M7-P1 OBJ1 (the literal clone) ----
    FastPath {
        id: "nested-literal",
        site: "crates/ep9_vm/src/literal_site.rs:732 (nested_object; NestedPlan, M7-P1 OBJ1)",
        off: Off::Guard,
        what: "an object literal with flat nested arrays built from the recorded shape and the checked boilerplate",
    },
    // ---- TypedArray TA-2 TA-KEYED, a guard form ----
    FastPath {
        id: "keyed-view",
        site: "crates/ep9_vm/src/keyed_ic.rs view::get, view::set (from fast_get and fast_set; \
               TypedArray TA-2 TA-KEYED)",
        off: Off::Guard,
        what: "an int32 key on a TypedArray: the element or undefined at GetKeyedProperty; at \
               SetKeyedProperty the in-bounds store of an int32 (integer types) or a Number \
               (Float32, Float64)",
    },
    // ---- OXC-PERF a CHARCODE-FAST, a guard form ----
    FastPath {
        id: "char-code-at",
        site: "crates/ep9_vm/src/abi/strings.rs char_code_at (the int32 fast path)",
        off: Off::Guard,
        what: "String.prototype.charCodeAt on a String value with an int32 pos: the code unit \
               or NaN, with no ToString or ToIntegerOrInfinity call",
    },
    // ---- OXC-PERF wave 2 STR-SEARCH-SIMD (the switch) ----
    FastPath {
        id: "unit-search",
        site: "crates/ep9_vm/src/abi/strings.rs search (string/search.rs Kernel::detect)",
        off: Off::Switch,
        what: "the first-unit scan of Cx::string_index_of (indexOf, includes) runs the SIMD \
               body of the CPU (SSE2 or AVX2 on x86-64, NEON on aarch64); off: the scalar body",
    },
    // ---- OXC-PERF wave 3 W3-JSON-QUOTE (the switch) ----
    FastPath {
        id: "json-quote",
        site: "crates/ep9_vm/src/abi/json.rs json_quote_into (string/json_quote.rs \
               Kernel::detect)",
        off: Off::Switch,
        what: "QuoteJSONString of JSON.stringify (values and keys) runs the SIMD body of the \
               CPU on the flat payload (SSE2 or AVX2 on x86-64, NEON on aarch64; SWAR \
               elsewhere) into a one-byte text; off: the per-unit reference loop",
    },
    // ---- ARRAY-DENSE-FAST (the switch) ----
    FastPath {
        id: "array-dense-shift",
        site: "crates/ep9_vm/src/abi/dense.rs dense_shift, dense_replace, dense_pop (from \
               ep9_builtins array.rs shift, unshift, splice, pop)",
        off: Off::Switch,
        what: "Array.prototype.shift, unshift, splice and pop on an extensible Array that is not \
               a prototype, with a dense store, a writable length and no hole among the indices \
               that move (or no index key on a prototype): the steps after the length in one move of \
               the elements, or of the start of the store",
    },
    FastPath {
        id: "array-dense-search",
        site: "crates/ep9_vm/src/abi/dense.rs dense_index_of, dense_last_index_of, \
               dense_includes (from ep9_builtins array.rs indexOf, lastIndexOf, includes)",
        off: Off::Switch,
        what: "the element loops of indexOf, lastIndexOf and includes on an Array with a dense \
               store: each index with no HasProperty or Get steps, up to a hole or an index past \
               length if a prototype may have an index key: the spec steps run for that index",
    },
    // ---- PROMISE-SPECIES-FAST (the switch) ----
    FastPath {
        id: "promise-then",
        site: "crates/ep9_vm/src/abi/jobs.rs promise_species_is_intrinsic, \
               perform_promise_then_derived, settle_derived (from ep9_builtins promise.rs then)",
        off: Off::Switch,
        what: "Promise.prototype.then on a promise of %Promise.prototype% with no own \
               constructor, while Promise.prototype.constructor and Promise[Symbol.species] are \
               the intrinsic ones: the new promise with no Get, no species getter call and no \
               resolving functions; its reaction job settles it directly",
    },
    // ---- THENABLE-JOB-SHORTCUT (the switch) ----
    FastPath {
        id: "promise-thenable-job",
        site: "crates/ep9_vm/src/abi/jobs.rs promise_resolve_thenable_job_in (the THENABLE job \
               of resolve_promise)",
        off: Off::Switch,
        what: "the job of NewPromiseResolveThenableJob for a promise of %Promise.prototype% \
               whose then is the realm's builtin Promise.prototype.then, while the species chain \
               is intact: one reaction with the promise to resolve as its capability, no \
               resolving functions, no call of then; off: CreateResolvingFunctions and the call",
    },
    // ---- JSON-STRINGIFY-FAST (the switch) ----
    FastPath {
        id: "json-members",
        site: "crates/ep9_vm/src/abi/json.rs json_members (from ep9_builtins \
               json/stringify.rs serialize_object)",
        off: Off::Switch,
        what: "SerializeJSONObject with no PropertyList and no ReplacerFunction, on a plain \
               object (kind OBJECT, a fast shape, no elements): K and each Get from the shape \
               and the fields, with [[Get]] for an accessor and after user code changed the \
               shape; off: EnumerableOwnProperties, then Get of each key",
    },
    // ---- JSON-PARSE-FAST (the switch) ----
    FastPath {
        id: "json-parse",
        site: "crates/ep9_builtins/src/json/parse/fast.rs (from json/parse.rs parse); \
               crates/ep9_vm/src/abi/json_parse.rs json_parse_text, json_member; \
               crates/ep9_vm/src/abi/json_object.rs json_object, json_array, json_add_key",
        off: Off::Switch,
        what: "JSON.parse with no callable reviver: the text read in place, each object and \
               array made at its end from its values in one step, the keys from a tree of the \
               last texts, short strings from a table of the last ones; a key that the tree does \
               not take goes on through the transition of the shape; off: the loop of \
               json/parse.rs on a copy of the text",
    },
    // ---- RX-GLUE-FAST (the switch) ----
    FastPath {
        id: "regexp-literal",
        site: "crates/ep9_vm/src/regexp.rs new_regexp (object_shape, flags_text, alloc_regexp; \
               the program index of compiled)",
        off: Off::Switch,
        what: "a new RegExp object takes the cached shape of its prototype (lastIndex in its \
               one in-object field) and the cached flags text; a seen (pattern string, flags) \
               finds its program in the index of the GC epoch; off: new_slot_object, the \
               lastIndex define and the LRU scan",
    },
    FastPath {
        id: "regexp-last-index",
        site: "crates/ep9_vm/src/regexp.rs last_index, set_last_index (Cx::regexp_last_index, \
               Cx::regexp_set_last_index; from ep9_builtins regexp/exec.rs get_last_index, \
               put_last_index)",
        off: Off::Switch,
        what: "Get and Set of lastIndex on a RegExp object read and write its own field (a \
               writable one for a Set); off: the Get and the Set",
    },
    FastPath {
        id: "regexp-method-get",
        site: "crates/ep9_vm/src/regexp.rs proto_value (Cx::regexp_exec_is_builtin, \
               Cx::regexp_symbol_method; from ep9_builtins regexp/exec.rs regexp_exec and \
               string/pattern.rs get_method)",
        off: Off::Switch,
        what: "Get(R, exec) of RegExpExec and Get(R, @@match, @@replace, ...) of GetMethod for \
               a RegExp with only lastIndex own and the realm's %RegExp.prototype%: its own \
               data property there, read at each call; off: the Gets",
    },
    FastPath {
        id: "regexp-result",
        site: "crates/ep9_vm/src/regexp.rs match_array (Cx::regexp_match_array; from \
               ep9_builtins regexp/exec.rs result_array)",
        off: Off::Switch,
        what: "the result array of RegExpBuiltinExec for a pattern with no named group: the \
               cached shape (index, input, groups, indices), the fields stored in place; off: \
               ArrayCreate and CreateDataPropertyOrThrow per property",
    },
    // ---- ASYNC-AWAIT-FAST (the switch) ----
    FastPath {
        id: "await-resume",
        site: "crates/ep9_vm/src/abi/jobs.rs perform_await, await_job, resume_await (called \
               by interp/slow/async_fn.rs and async_gen.rs at an await)",
        off: Off::Switch,
        what: "Await in an async function or an async generator puts the object in the \
               reaction, or in an AWAIT job for a settled promise, in place of its two \
               closures, and the job resumes it; off: the closures, PerformPromiseThen and \
               the closures' call",
    },
    // ---- ITER-RESULT-SHAPE (the switch) ----
    FastPath {
        id: "iter-result",
        site: "crates/ep9_vm/src/object.rs new_iter_result (from natives.rs, generator.rs, the \
               CreateIterResultObject arm of interp/slow/runtime.rs and abi/iter.rs \
               create_iterator_result)",
        off: Off::Switch,
        what: "CreateIteratorResultObject takes the kept shape of the current realm and writes \
               its 2 in-object slots; off, or with no free place in the shape tree: an empty \
               object and 2 defines",
    },
    // ---- PROMISE-RESOLVE-FAST (the switch) ----
    FastPath {
        id: "promise-resolve",
        site: "crates/ep9_vm/src/abi/jobs.rs promise_resolve, promise_reject (from ep9_builtins \
               promise.rs resolve, reject, try, finally; await)",
        off: Off::Switch,
        what: "PromiseResolve(%Promise%, x) with no constructor Get for a plain native promise, \
               and a new promise resolved in place for any other x; Promise.reject of \
               %Promise%: a new promise rejected in place; off: the Get, NewPromiseCapability \
               and the call",
    },
    // ---- PROMISE-FINALLY-FAST (the switch) ----
    FastPath {
        id: "promise-finally",
        site: "crates/ep9_vm/src/abi/jobs.rs promise_finally_fast, finally_reaction_job, \
               finally_value_job (from ep9_builtins promise.rs finally)",
        off: Off::Switch,
        what: "Promise.prototype.finally of a plain promise adds one reaction with onFinally; \
               its jobs read then and the species path again, pass the value on and settle the \
               new promise; off: thenFinally and catchFinally, PromiseResolve, the value \
               closure and 2 calls of then",
    },
    // ---- JSON-NUM-DIRECT (the switch) ----
    FastPath {
        id: "json-number",
        site: "crates/ep9_vm/src/abi/json.rs json_push_number (from ep9_builtins \
               json/stringify.rs write_value)",
        off: Off::Switch,
        what: "Number::toString of a finite number in JSON.stringify: the digits of an int32 \
               go into the text in place, a double through a buffer on the stack; off: a \
               string cell (Cx::to_string), then its copy",
    },
    // ---- JSON-KEY-FAST (the switch) ----
    FastPath {
        id: "json-key-text",
        site: "crates/ep9_vm/src/abi/json.rs json_shape_members, json_write_members, \
               crates/ep9_vm/src/shape_cache/json.rs (from ep9_builtins \
               json/stringify.rs serialize_object)",
        off: Off::Switch,
        what: "the json-members walk with K and the quoted keys from a table by ShapeId, from \
               the second object of a shape on until the next collection; off: \
               EnumerableOwnProperties, Get of each key, QuoteJSONString(P)",
    },
    FastPath {
        id: "json-no-tojson",
        site: "crates/ep9_vm/src/abi/json.rs json_lacks_to_json, \
               crates/ep9_vm/src/shape_cache/json.rs (from ep9_builtins \
               json/stringify.rs resolve)",
        off: Off::Switch,
        what: "SerializeJSONProperty step 2.a for a plain object or an Array whose shape and \
               prototype chain have no toJSON, guarded by the chain's validity cell; off: \
               GetV(value, \"toJSON\")",
    },
    // ---- E1 NOELEM-SCOPED (the switch) ----
    // Each case first makes a Proxy a prototype (the static fuse "no-elements prototypes"
    // pops), so the paths ask the second test: is the receiver's prototype this realm's initial
    // Array.prototype or Object.prototype, and is the static fuse "no-elements initial
    // prototypes" intact? Off: the walk.
    FastPath {
        id: "noelem-push",
        site: "crates/ep9_vm/src/shape.rs push_walks (from natives.rs array_push)",
        off: Off::Switch,
        what: "Array.prototype.push on an Array adds each element with no prototype walk; off: \
               [[Set]] with the key per element (push_with_set)",
    },
    FastPath {
        id: "noelem-store",
        site: "crates/ep9_vm/src/shape.rs store_walks (from property.rs array_store, plain_store)",
        off: Off::Switch,
        what: "a store of a missing element of an Array or a plain object adds it with no \
               prototype walk; off: the [[Set]] walk with the key",
    },
    FastPath {
        id: "noelem-read",
        site: "crates/ep9_vm/src/shape.rs read_ends_at (from property.rs find_index)",
        off: Off::Switch,
        what: "a read of a hole or past the end, and `in`, stop before an initial prototype; \
               off: the walk to null",
    },
    // ---- R39 A-3 HH-10 B-1 (the switch) ----
    FastPath {
        id: "array-dense-set",
        site: "crates/ep9_vm/src/abi/dense.rs set_index_numbers (from ep9_rt url.rs \
               write_components; here the host function __setNumbers)",
        off: Off::Switch,
        what: "Set of numbers at the indices from..from+n of an extensible Array that is not a \
               prototype, with a dense store, an element at each index and a kind that takes \
               each value: the values go into the store; off: the set_index loop",
    },
    // ---- PROMISE-ALL-FAST (the switch) ----
    FastPath {
        id: "promise-all-element",
        site: "crates/ep9_vm/src/abi/jobs.rs promise_then_element, element_job (from ep9_builtins \
               promise.rs perform_list)",
        off: Off::Switch,
        what: "an element of Promise.all that is a plain promise: one reaction with the index \
               and the record of the call, whose job stores the value itself; off: \
               PromiseResolve, an element function with its 2 records, and then",
    },
    // ---- ARRAY-DENSE-COPY (the switch) ----
    FastPath {
        id: "array-dense-copy",
        site: "crates/ep9_vm/src/abi/dense.rs copy_elements, dense_reverse (from ep9_builtins \
               array.rs slice, concat, splice, reverse; interp/slow/iter.rs copy_array)",
        off: Off::Switch,
        what: "the element loops of slice, concat, splice, reverse, [...x] and a spread \
               argument on an Array with a dense store: the elements up to the next hole in \
               one block; off: HasProperty, Get and CreateDataProperty per index",
    },
    // ---- FOR-IN-KEYS (the switch) ----
    FastPath {
        id: "for-in-keys",
        site: "crates/ep9_vm/src/property.rs for_in_enumerate (from interp/slow/iter.rs \
               for_in_enumerate; its cache type lets interp/ops.rs ForInNext skip the lookup)",
        off: Off::Switch,
        what: "the key array of an earlier for-in loop over an OBJECT of the same shape, while \
               its prototypes are OBJECTs with no element and none of them changed; off: the key \
               walk per loop and a lookup per key",
    },
    // ---- STRING-PIECES, REGEXP-DIRECT, REGEXP-BATCH (the switch) ----
    FastPath {
        id: "string-pieces",
        site: "crates/ep9_vm/src/abi/strings.rs push_substrings and string_splice (from \
               ep9_builtins string/pattern.rs and regexp/fast.rs)",
        off: Off::Switch,
        what: "split and @@match append up to 64 substrings in one call to an Array that no \
               script has seen, and replace writes its parts into one new string; off: \
               CreateDataPropertyOrThrow per piece, and a text buffer",
    },
    FastPath {
        id: "regexp-direct",
        site: "crates/ep9_builtins/src/regexp/fast.rs (from regexp/proto.rs, symbols.rs, \
               iter.rs and string/pattern.rs; asks Cx::regexp_fast)",
        off: Off::Switch,
        what: "exec, test, match, matchAll, replace, search and split of an unmodified RegExp \
               with no Get and no Call before the first user code; off: the steps of §22.2.6",
    },
    FastPath {
        id: "regexp-batch",
        site: "crates/ep9_builtins/src/regexp/fast.rs batch (Cx::regexp_exec_batch)",
        off: Off::Switch,
        what: "the matches of a global match or replace, up to 64 per call of the matcher; off: \
               a RegExpExec with its lastIndex steps per match",
    },
    // ---- CALL-SPREAD (the switch) ----
    FastPath {
        id: "call-spread",
        site: "crates/ep9_vm/src/interp/slow/iter.rs plain_array_iteration (from \
               iterable_to_array) and array_from_iterable, interp/slow/call.rs spread_entry, \
               call_spread and construct",
        off: Off::Switch,
        what: "f(a, ...x), new F(...x), super(...x) and [...x] of a plain Array: the \
               @@iterator and next tests with no lookup walk, no copy of x when only the call \
               reads it, and the arguments from the registers and the list straight into the \
               callee's frame; off: GetMethod, a new list, and a decoded call site with an \
               argument buffer",
    },
    // ---- CALL-BOUND (the switch) ----
    FastPath {
        id: "call-bound",
        site: "crates/ep9_vm/src/interp/slow/call.rs call_bound (from call_fixed and host_entry; T1 \
               code: entry 22, and entry 23 in native.rs: rt_call_bound_args for a call with bound \
               arguments, which is off while any isolate has the switch off, and rt_call_bound for \
               one with none, which has no switch)",
        off: Off::Switch,
        what: "a call of a bound function whose target is a FUNCTION: the frame of the target, or \
               the host call, with the bound this and arguments read from the bound function; off: a \
               decoded call site, an argument buffer and the walk of the bound chain",
    },
    // ---- the constructs with short paths (the switch) ----
    FastPath {
        id: "construct-defaults",
        site: "crates/ep9_vm/src/construct_ic.rs PAST-DEFAULTS: past_defaults (from fast, \
               construct_direct, default_fields, construct_frames; T1 code: native.rs construct_frame)",
        off: Off::Switch,
        what: "a construct of a class whose default constructor only passes its arguments on: the frame \
               of the first constructor above it, with the class in the stub frame below; off: the \
               bytecode of each default constructor (the rest array, ConstructWithSpread)",
    },
    FastPath {
        id: "construct-default-fields",
        site: "crates/ep9_vm/src/interp/slow/call.rs default_fields",
        off: Off::Switch,
        what: "a construct of a class with instance fields and a default constructor: its frame at the \
               place after super(...), and the frame of the parent with the arguments of the construct; \
               off: the bytecode of the default constructor",
    },
    FastPath {
        id: "construct-bound",
        site: "crates/ep9_vm/src/interp/slow/call.rs construct_bound",
        off: Off::Switch,
        what: "a construct of a bound function whose target is a bytecode constructor: the frame of the \
               target; off: a decoded call site, an argument buffer and the walk of the bound chain",
    },
    FastPath {
        id: "reflect-construct",
        site: "crates/ep9_vm/src/interp/slow/call.rs reflect_construct (from short_reflect and \
               host_entry; leaf.rs CONSTRUCT)",
        off: Off::Switch,
        what: "Reflect.construct of a bytecode constructor with an unmodified arguments object or a \
               packed Array: the frame of the constructor, pushed from the list; off: the builtin",
    },
    FastPath {
        id: "iter-direct",
        site: "crates/ep9_vm/src/abi/iter.rs get_iterator_from_method, iterator_step_value \
               (direct_step), iterator_rest (the size of the list of Promise.all)",
        off: Off::Guard,
        what: "a built-in that iterates (new Set, new Map, Promise.all, Array.from): %Array.prototype.\
               values% and the next of an array iterator run in place while no JS can run in the \
               step: an element of an Array that is there, or the end. It reads the switch too",
    },
    // ---- the builtins lane: ASCII text and Number arguments (guard forms) ----
    FastPath {
        id: "locale-compare-ascii",
        site: "crates/ep9_intl/src/collator.rs locale_compare_ascii (from ep9_builtins \
               string/proto.rs locale_compare)",
        off: Off::Guard,
        what: "String.prototype.localeCompare of two printable ASCII texts with no locales and \
               no options, when the default locale has the root order of ASCII: a table, no \
               collator",
    },
    FastPath {
        id: "parse-int-number",
        site: "crates/ep9_builtins/src/number.rs parse_int_of_number",
        off: Off::Guard,
        what: "parseInt of a Number whose text has no exponent, radix undefined, 0 or 10: the \
               integer part, no text",
    },
    FastPath {
        id: "ascii-case",
        site: "crates/ep9_vm/src/abi/strings.rs string_ascii_case (from ep9_builtins \
               string/case.rs convert)",
        off: Off::Guard,
        what: "toLowerCase and toUpperCase of a one-byte ASCII string: a byte loop, or the \
               string itself",
    },
    FastPath {
        id: "from-char-code-one",
        site: "crates/ep9_vm/src/abi/strings.rs string_of_unit (from ep9_builtins string.rs \
               from_char_code)",
        off: Off::Guard,
        what: "String.fromCharCode of one argument: the single-character table for a Latin-1 \
               unit, no unit list",
    },
    // ---- THEN-GET-FAST (the switch) ----
    FastPath {
        id: "promise-then-get",
        site: "crates/ep9_vm/src/abi/jobs.rs plain_then (from resolve_promise)",
        off: Off::Switch,
        what: "the resolve of a promise with a promise that has no own property and the \
               prototype %Promise.prototype%, while the data property then of that is the \
               builtin: no Get of then; off: the Get",
    },
    // ---- JOIN-HOLES (the switch) ----
    FastPath {
        id: "join-holes",
        site: "crates/ep9_vm/src/natives.rs next_element (from join_steps; ep9_builtins \
               array.rs locale_texts)",
        off: Off::Switch,
        what: "join and toLocaleString after 64 elements in a row with no text: the next index \
               with an element, own or of the prototype chain, when each object of the chain is an \
               Array or an ordinary object with no index key among its names; off: a Get per index",
    },
];

/// Prints `typeof this`, the count and the joined arguments (the forwarded callee).
const SHOW: &str = "function show() { return [this === undefined ? 'u' : \
                    (this === globalThis ? 'g' : typeof this), arguments.length, \
                    Array.prototype.join.call(arguments, ',')].join('|'); }\n";

const CASES: &[Case] = &[
    // ---- host-entry ----
    Case {
        path: "host-entry",
        name: "the 9 shapes",
        src: "var o = { m: Math.max, s: 'abc' };\n\
              print(Math.max(), Math.max(1), Math.max(1, 2), Math.max(1, 2, 3));\n\
              print(o.m(), o.m(4), o.m(4, 5), o.m(4, 5, 6, 7));\n\
              var max = Math.max; print(max(), max(8), max(8, 9), max(8, 9, 10));\n\
              print('abcdef'.slice(1), 'abcdef'.slice(1, 3), parseInt('12'), String(5));",
        spec: None,
    },
    Case {
        path: "host-entry",
        name: "a host throw and its stack",
        src: "function f() { return null.x; }\n\
              try { Array.prototype.forEach.call(null, f); } catch (e) { print(e.name, e.message); }\n\
              try { [1].forEach(f); } catch (e) { print(e.name, e.stack.split('\\n').length); }\n\
              try { Symbol().toString.call(1); } catch (e) { print(e.name); }",
        spec: None,
    },
    Case {
        path: "host-entry",
        name: "receivers and realms",
        src: "var s = Object.prototype.toString;\n\
              print(s.call(1), s.call('x'), s.call(null), s.call(undefined), s.call([]));\n\
              var o = { t: s }; print(o.t(), [1, 2].join(), [1, [2, 3]].toString());",
        spec: None,
    },
    // ---- host-entry: M8-P2 TS-HOSTCALL (the Construct arm, the lean host call) ----
    Case {
        path: "host-entry",
        name: "host calls and constructs with 0, 1, 3 and many arguments",
        src: "var s = 'abcdef';\n\
              print(s.charAt(), s.charCodeAt(1), s.replace('b', 'B'), s.substring(1, 4), s.concat(1, 2, 3, 4, 5, 6, 7, 8, 9));\n\
              print(new Array().length, new Array(3).length, new Array(1, 2, 3).join(), new Array(1, 2, 3, 4, 5, 6, 7, 8, 9, 10).join());\n\
              print(new Date(0).getTime(), String(new Number(5)), new Boolean(0).valueOf(), new Map([[1, 2]]).get(1));\n\
              class D extends Array { constructor(n) { super(n); } }\n\
              var d = new D(2); print(d instanceof D, d.length, Object.getPrototypeOf(d) === D.prototype);",
        spec: None,
    },
    Case {
        path: "host-entry",
        name: "a host construct that throws and a host function that is not a constructor",
        src: "try { new Array(-1); } catch (e) { print(e.name, e.message); }\n\
              try { new Map(1); } catch (e) { print(e.name); }\n\
              try { new Math.max(); } catch (e) { print(e.name, e.message); }\n\
              try { new ''.charAt(0); } catch (e) { print(e.name, e.message); }\n\
              try { new Symbol(); } catch (e) { print(e.name, e.stack.split('\\n').length); }",
        spec: None,
    },
    Case {
        path: "host-entry",
        name: "a host builtin that re-enters JS",
        src: "print([3, 1, 2].sort(function (a, b) { return a - b; }).join(), [1, 2].map(function (x) { return x * 2; }).join());\n\
              var log = [];\n\
              var it = { [Symbol.iterator]: function* () { log.push('it'); yield [1, 'a']; yield [2, 'b']; } };\n\
              var m = new Map(it); print(m.get(1), m.get(2), m.size, log.join());\n\
              print(new Set({ [Symbol.iterator]: function* () { yield 1; yield 1; yield 2; } }).size);",
        spec: None,
    },
    Case {
        path: "host-entry",
        name: "a stack overflow of host calls and host constructs gives RangeError",
        src: "function r() { return [0].map(r); }\n\
              try { r(); } catch (e) { print(e.name); }\n\
              var it = { [Symbol.iterator]: function () { new Map(it); return [][Symbol.iterator](); } };\n\
              try { new Map(it); } catch (e) { print(e.name); }\n\
              print('after');",
        spec: None,
    },
    // ---- host-leaf (the lane host-calls) ----
    Case {
        path: "host-leaf",
        name: "each kind of form in a hot loop, and its way out in the same loop",
        src: "var m = new Map([[1, 'a'], ['k', 'b']]), s = 'ab\\u0100\\ud83c\\udca1', a = [], o = { p: 1 }, h = o.hasOwnProperty, out = [], n = 0;\n\
              var keys = [1, 'k', 1.5, '1', null, o]; for (var i = 0; i < 60; i++) {\n\
                var k = keys[i % 6]; out.push(Math.floor(i / 7), Math.max(i, k), m.get(k), m.has(k), s.codePointAt(i % 7), s.charAt(i % 7), String.fromCharCode(i * 9), String(k));\n\
                a.push(k); if (i % 3 == 0) out.push(a.pop()); out.push(Array.isArray(k), o.hasOwnProperty('p'), h.call(o, k), h.apply(o, ['p']), 'aBc'.toLowerCase(), 'abc'.toLowerCase()); }\n\
              print(out.join('|')); print(a.length); try { Math.floor(Symbol()); } catch (e) { print(e.name, e.stack); }",
        spec: None,
    },
    // ---- host-call-property (M9 OXC-W2-HOSTCALL) ----
    Case {
        path: "host-call-property",
        name: "host methods with 0, 1 and 2 arguments on each receiver kind, in a hot loop",
        src: "var s = 'abcdef', a = [3, 1, 2], o = { m: Math.max, t: Object.prototype.toString }, sym = Symbol('q');\n\
              print(s.charCodeAt(1), s.charAt(), s.slice(1, 3), s.indexOf('c'), (5).toFixed(2), (255).toString(16), true.toString());\n\
              print(a.join(), a.push(4, 5), a.pop(), a.indexOf(1), a.concat(9).length, Math.max(1, 2), Math.abs(-3), o.m(7), o.t(), sym.toString());\n\
              var n = 0; for (var i = 0; i < 30000; i++) n += s.charCodeAt(i % 7) + a.indexOf(i % 4) + Math.max(i % 5, 2);\n\
              print(n, JSON.stringify({ k: [1, 'x'] }), Object.keys(o).length, 'x'.concat(), Number.isInteger(n), Array.isArray(a));",
        spec: None,
    },
    Case {
        path: "host-call-property",
        name: "apply and call of a function receiver, a patched method, a bytecode method, a Wide call",
        src: "function f(x) { return 'f' + x; }\n\
              print(f.toString().length > 0, f.call(null, 1), f.apply(null, [2]), f.bind(null, 3)(), Function.prototype.call.call(f, null, 4));\n\
              var p = String.prototype.charCodeAt; String.prototype.charCodeAt = function (i) { return 'p' + i; };\n\
              print('ab'.charCodeAt(1)); String.prototype.charCodeAt = p; print('ab'.charCodeAt(1));\n\
              var o = { m: function (a, b) { return [this === o, a, b].join(); } }; print(o.m(), o.m(1), o.m(1, 2));\n\
              function w() {\n\
              var a0 = 0, a1 = 1, a2 = 2, a3 = 3, a4 = 4, a5 = 5, a6 = 6, a7 = 7, a8 = 8, a9 = 9, a10 = 10, a11 = 11, a12 = 12, a13 = 13,\n\
                  a14 = 14, a15 = 15, a16 = 16, a17 = 17, a18 = 18, a19 = 19, a20 = 20, a21 = 21, a22 = 22, a23 = 23, a24 = 24, a25 = 25, a26 = 26, a27 = 27,\n\
                  a28 = 28, a29 = 29, a30 = 30, a31 = 31, a32 = 32, a33 = 33, a34 = 34, a35 = 35, a36 = 36, a37 = 37, a38 = 38, a39 = 39, a40 = 40, a41 = 41,\n\
                  a42 = 42, a43 = 43, a44 = 44, a45 = 45, a46 = 46, a47 = 47, a48 = 48, a49 = 49, a50 = 50, a51 = 51, a52 = 52, a53 = 53, a54 = 54, a55 = 55,\n\
                  a56 = 56, a57 = 57, a58 = 58, a59 = 59, a60 = 60, a61 = 61, a62 = 62, a63 = 63, a64 = 64, a65 = 65, a66 = 66, a67 = 67, a68 = 68, a69 = 69,\n\
                  a70 = 70, a71 = 71, a72 = 72, a73 = 73, a74 = 74, a75 = 75, a76 = 76, a77 = 77, a78 = 78, a79 = 79, a80 = 80, a81 = 81, a82 = 82, a83 = 83,\n\
                  a84 = 84, a85 = 85, a86 = 86, a87 = 87, a88 = 88, a89 = 89, a90 = 90, a91 = 91, a92 = 92, a93 = 93, a94 = 94, a95 = 95, a96 = 96, a97 = 97,\n\
                  a98 = 98, a99 = 99, a100 = 100, a101 = 101, a102 = 102, a103 = 103, a104 = 104, a105 = 105, a106 = 106, a107 = 107, a108 = 108, a109 = 109, a110 = 110, a111 = 111,\n\
                  a112 = 112, a113 = 113, a114 = 114, a115 = 115, a116 = 116, a117 = 117, a118 = 118, a119 = 119, a120 = 120, a121 = 121, a122 = 122, a123 = 123, a124 = 124, a125 = 125,\n\
                  a126 = 126, a127 = 127, a128 = 128, a129 = 129, a130 = 130, a131 = 131, a132 = 132, a133 = 133, a134 = 134, a135 = 135, a136 = 136, a137 = 137, a138 = 138, a139 = 139;\n\
                return ['xyz'.charAt(a139 % 3), 'q'.concat(a138, a137), [a136].join(), 'abc'.charCodeAt(a1 + a0)];\n\
              }\n\
              print(w().join(), w().join());",
        spec: None,
    },
    Case {
        path: "host-call-property",
        name: "a function receiver: static methods, apply and call, bound functions, a throw",
        src: "function f(x) { return typeof this + x + arguments.length; } var b = f.bind('B', 1), o = { p: 1 }, out = [], T = [];\n\
              for (var i = 0; i < 30; i++) out.push(Array.isArray(o), Array.isArray([i]), Object.keys(o).length, Number.isInteger(i), String.fromCharCode(65 + i), Date.UTC(70, 0), Promise.resolve(i) instanceof Promise, Array.of(i, 2).length,\n\
                f.call(o), f.call(o, i), f.apply(o), f.apply(o, [i]), f.apply(o, []), f.call(), b.call(o), b.call(o, 2), b.apply(o, [2, 3]), Reflect.apply(f, o, []), f.toString === b.toString, f.hasOwnProperty('name'), Object.is(f, f));\n\
              for (var g of [() => Array.from(5, 5), () => Object.create(1), () => Reflect.apply(1), () => f.apply(o, 1), () => Object.call.call(1), () => Symbol.keyFor(1), () => class { }.call(1)]) try { T.push(g()); } catch (e) { T.push(e.name + e.message); }\n\
              Function.prototype.w = Function.prototype.call; var h = Function.prototype.call; Array.c = h; out.push(f.w(o, 5), Array.c(null, 3).length, h.call(f, o, 6), h.apply(f, [o, 7])); Function.prototype.call = function () { return 'mine'; }; out.push(f.call(o, 8)); Function.prototype.call = h; out.push(f.call(o, 9));\n\
              print(out.join(), T.join());",
        spec: None,
    },
    Case {
        path: "host-call-property",
        name: "a host method that throws: its name, message and stack",
        src: "function g(s) { var c = s.charAt(0); return c + s.repeat(-1); }\n\
              try { g('ab'); } catch (e) { print(e.name, e.message, e.stack); }\n\
              function h() { return [].reduce(function () {}); }\n\
              try { h(); } catch (e) { print(e.name, e.message, e.stack); }\n\
              try { [1, 2].map(function (x) { if (x > 1) throw new Error('in ' + x); return x; }); } catch (e) { print(e.message, e.stack); }\n\
              try { 'a'.normalize('x'); } catch (e) { print(e.name, e.stack); }",
        spec: None,
    },
    Case {
        path: "host-call-property",
        name: "a stack overflow through host method callbacks gives RangeError",
        src: "function r() { return 'a'.replace('a', r); }\n\
              try { r(); } catch (e) { print(e.name); }\n\
              function q(x) { return [x].map(q); }\n\
              try { q(1); } catch (e) { print(e.name); }\n\
              print('after');",
        spec: None,
    },
    // ---- forward-apply (task 4 cases) ----
    Case {
        path: "forward-apply",
        name: "mapped and unmapped arguments",
        src: "function g(a, b) { return show.apply(this, arguments); }\n\
              function h(a, b) { a = 9; return show.apply(this, arguments); }\n\
              function k(a, b) { 'use strict'; a = 9; return show.apply(this, arguments); }\n\
              function m(a) { arguments[0] = 'M'; return show.apply(this, arguments); }\n\
              var o = { g: g, h: h, k: k, m: m };\n\
              for (var i = 0; i < 3; i++) print(o.g(1, 2, 3), o.h(1, 2), o.k(1, 2), o.m(1, 2), g());",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "length changed",
        src: "function a() { arguments.length = 5; return show.apply(this, arguments); }\n\
              function b() { arguments.length = 1; return show.apply(this, arguments); }\n\
              function c() { arguments.length = '2'; return show.apply(this, arguments); }\n\
              function d() { delete arguments.length; return show.apply(this, arguments); }\n\
              for (var i = 0; i < 3; i++) print(a(1, 2), b(1, 2), c(1, 2, 3), d(1, 2));",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "an index deleted and proto elements",
        src: "function del() { delete arguments[1]; return show.apply(this, arguments); }\n\
              for (var i = 0; i < 2; i++) print(del(1, 2, 3));\n\
              Object.prototype[1] = 'P'; Array.prototype[0] = 'A';\n\
              print(del(1, 2, 3), show.apply(null, [, 2]), show.apply(null, [1, , 3]));\n\
              delete Object.prototype[1]; delete Array.prototype[0];\n\
              print(del(1, 2, 3), show.apply(null, [, 2]));",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "a getter on an index",
        src: "var n = 0;\n\
              function g() { Object.defineProperty(arguments, 0, { get: function () { n++; return 'G'; } }); return show.apply(this, arguments); }\n\
              var arr = [1, 2]; Object.defineProperty(arr, 1, { get: function () { n++; return 'H'; } });\n\
              for (var i = 0; i < 2; i++) print(g(1, 2), show.apply(null, arr), n);",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "holes and array-likes",
        src: "var holey = [1, , 3]; var sparse = []; sparse[3] = 'x';\n\
              for (var i = 0; i < 2; i++) {\n\
                print(show.apply(null, holey), show.apply(null, sparse), show.apply(null, { length: 2, 0: 'a', 1: 'b' }));\n\
                print(show.apply(null, new String('xy')), show.apply(null, { length: 1.5, 0: 'z' }), show.apply(null, { length: -1 }));\n\
              }\n\
              try { show.apply(null, 1); } catch (e) { print(e.name); }\n\
              try { show.apply(null, 'ab'); } catch (e) { print(e.name); }",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "a Proxy",
        src: "var log = [];\n\
              var p = new Proxy([1, 2], { get: function (t, k) { log.push(String(k)); return t[k]; } });\n\
              for (var i = 0; i < 2; i++) print(show.apply(null, p), log.join());\n\
              var pf = new Proxy(show, {}); print(pf.apply(null, [1]), Function.prototype.apply.call(pf, null, [2]));",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "bound functions",
        src: "var b = show.bind({ x: 1 }, 'B');\n\
              var ap = Function.prototype.apply.bind(show);\n\
              for (var i = 0; i < 2; i++) print(b.apply(null, [1]), b.apply(), ap(null, [7, 8]), ap({}, null));",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "0, 1 and many arguments",
        src: "var big = []; for (var i = 0; i < 1000; i++) big.push(i);\n\
              function sum() { var s = 0; for (var i = 0; i < arguments.length; i++) s += arguments[i]; return s; }\n\
              function via() { return sum.apply(null, arguments); }\n\
              for (var i = 0; i < 2; i++) print(show.apply(null), show.apply(null, null), show.apply(null, []),\n\
                show.apply(null, [1]), sum.apply(null, big), via(1, 2, 3, 4, 5, 6, 7, 8, 9, 10));",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "this binding and callee kinds",
        src: "function sloppy() { return typeof this; }\n\
              function strict() { 'use strict'; return this === undefined ? 'u' : typeof this; }\n\
              function* gen(a, b) { yield a; yield b; }\n\
              var arrow = () => typeof this; class C {}\n\
              for (var i = 0; i < 2; i++) {\n\
                print(sloppy.apply(5), sloppy.apply('s', []), sloppy.apply(null), strict.apply(5), strict.apply(undefined, [1]));\n\
                var it = gen.apply(null, [1, 2]); print(it.next().value, it.next().value, arrow.apply(1));\n\
                try { C.apply(null, []); } catch (e) { print(e.name, e.message); }\n\
                try { Function.prototype.apply.call(1, null, []); } catch (e) { print(e.name, e.message); }\n\
                print(Math.max.apply(null, [1, 5, 3]), Reflect.apply(show, 1, [2]));\n\
              }",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "a stack overflow gives RangeError",
        src: "function r(n) { return n === 0 ? 0 : 1 + r.apply(null, [n - 1]); }\n\
              function q() { return q.apply(this, arguments); }\n\
              try { r(1e7); } catch (e) { print(e.name, e.message); }\n\
              try { q(1, 2); } catch (e) { print(e.name, e.message); }\n\
              print(r(500));",
        spec: None,
    },
    // ---- forward-call ----
    Case {
        path: "forward-call",
        name: "this, counts and callee kinds",
        src: "function sloppy() { return typeof this; }\n\
              function strict() { 'use strict'; return this === undefined ? 'u' : typeof this; }\n\
              class C {}\n\
              for (var i = 0; i < 3; i++) {\n\
                print(show.call(), show.call(null), show.call({}, 1), show.call(1, 2, 3), show.call(null, 1, 2, 3, 4, 5));\n\
                print(sloppy.call(5), sloppy.call(undefined), strict.call(5), strict.call());\n\
                try { C.call(null); } catch (e) { print(e.name, e.message); }\n\
                try { Function.prototype.call.call({}); } catch (e) { print(e.name, e.message); }\n\
                print(Math.max.call(null, 4, 2), show.bind(1).call(2, 3), Function.prototype.call.call(show, 7, 8));\n\
              }",
        spec: None,
    },
    Case {
        path: "forward-call",
        name: "the deltablue form and a stack overflow",
        src: "function Base(s) { this.s = s; } Base.prototype.get = function () { return this.s; };\n\
              function D(s, t) { D.sup.call(this, s); this.t = t; } D.sup = Base;\n\
              D.prototype = Object.create(Base.prototype); D.prototype.get = function () { return Base.prototype.get.call(this) + this.t; };\n\
              for (var i = 0; i < 3; i++) print(new D(i, 'x').get());\n\
              function r(n) { return n === 0 ? 0 : 1 + r.call(null, n - 1); }\n\
              try { r(1e7); } catch (e) { print(e.name, e.message); }\n\
              print(r(500));",
        spec: None,
    },
    // ---- args-create ----
    Case {
        path: "args-create",
        name: "the object made each way",
        src: "function m(a, b) { return arguments; }\n\
              function u(a, b) { 'use strict'; return arguments; }\n\
              for (var i = 0; i < 3; i++) {\n\
                var x = m(1, 2, 3), y = u(1, 2);\n\
                print(Object.getOwnPropertyNames(x).join(), Object.getOwnPropertyNames(y).join(), x.length, y.length);\n\
                print(JSON.stringify(Object.getOwnPropertyDescriptor(x, 'callee').writable), typeof x[Symbol.iterator], [...x].join());\n\
                try { y.callee; } catch (e) { print(e.name); }\n\
                print(Object.prototype.toString.call(x), Object.getPrototypeOf(y) === Object.prototype);\n\
              }",
        spec: None,
    },
    // M9-P2 LEVER-9 (V8 ARGS-CREATE): @@iterator is %Array.prototype.values% (the isolate-wide
    // root, filled on the first object), on the spec path and the fast path, also after the
    // `values` property of Array.prototype is replaced; then the elements and a mapped alias.
    Case {
        path: "args-create",
        name: "@@iterator is %Array.prototype.values%",
        src: "var V = Array.prototype.values;\n\
              function m(a, b) { return arguments; }\n\
              function u(a) { 'use strict'; return arguments; }\n\
              function w(a) { a = 9; return [...arguments].join(); }\n\
              for (var i = 0; i < 3; i++) {\n\
                var x = m(1, 2, 3), y = u(4), z = m();\n\
                print(x[Symbol.iterator] === V, y[Symbol.iterator] === V, z[Symbol.iterator] === x[Symbol.iterator]);\n\
                print(Object.getOwnPropertySymbols(x).length, JSON.stringify(Object.getOwnPropertyDescriptor(y, Symbol.iterator).enumerable), [...x].join(), [...y].join(), w(5, 6));\n\
              }\n\
              Array.prototype.values = function () { return 'other'; };\n\
              for (var j = 0; j < 2; j++) print(m(7)[Symbol.iterator] === V, u(8)[Symbol.iterator] === V, [...m(1, 2)].join(), w(3));\n\
              Array.prototype.values = V;",
        spec: None,
    },
    // ---- clfal-length ----
    Case {
        path: "clfal-length",
        name: "Reflect.apply and apply with an arguments object",
        src: "function f() { return Reflect.apply(show, null, arguments); }\n\
              function g() { arguments.length = 2; return Reflect.apply(show, null, arguments); }\n\
              function h() { Object.defineProperty(arguments, 'length', { get: function () { return 1; } }); return Reflect.apply(show, null, arguments); }\n\
              for (var i = 0; i < 3; i++) print(f(1, 2, 3), g(1, 2, 3), h(1, 2, 3), f());",
        spec: None,
    },
    Case {
        path: "clfal-elements",
        name: "in place or through [[Get]]",
        src: "function f() { return Reflect.apply(show, null, arguments); }\n\
              function g() { delete arguments[1]; return Reflect.apply(show, null, arguments); }\n\
              var a = [4, 5]; Object.defineProperty(a, 0, { get: function () { return 6; } });\n\
              Object.prototype[1] = 'p'; var h = [7]; h.length = 2;\n\
              print(f(1, 2, 3), g(1, 2, 3), Reflect.apply(show, null, [4, 5]), Reflect.apply(show, null, a), Reflect.apply(show, null, h));\n\
              delete Object.prototype[1];",
        spec: None,
    },
    // ---- the Guard rows ----
    Case {
        path: "t0-call",
        name: "a JS call in the handler or from Rust",
        src: "function f(a, b) { return [typeof this, a, b, arguments.length].join(); }\n\
              var o = { f: f }; print(o.f(1), o.f(1, 2, 3), f(), f.length);",
        spec: Some(
            "function f(a, b) { return [typeof this, a, b, arguments.length].join(); }\n\
             var o = { f: f }; print(Reflect.apply(f, o, [1]), Reflect.apply(f, o, [1, 2, 3]), Reflect.apply(f, undefined, []), f.length);",
        ),
    },
    // M8-P3 LEVER-6: the x86-64 call path sets the accumulator to undefined at its start, so
    // each cold exit passes undefined (a non-function, a host function, a class constructor,
    // a primitive receiver of a sloppy function): the call forms with 0, 1, 2 and a list of
    // arguments, each after an accumulator value.
    Case {
        path: "t0-call",
        name: "the cold exits of the call handlers after an accumulator value",
        src: "function sl(a, b) { return [typeof this, a, b].join(); }\n\
              function st(a) { 'use strict'; return [typeof this, a].join(); }\n\
              class K {} var o = { sl: sl, st: st, mx: Math.max, k: K, n: 7 }, r = [];\n\
              for (var i = 0; i < 12; i++) {\n\
                var t = 'x' + i; r.push(o.sl(), o.sl(t), o.sl(t, i), o.mx(i, 3), sl(), sl(i), sl(i, t), st(t));\n\
                r.push(sl.call(5), st.call(5, i), Math.max(), o.mx(1, 2, i, t.length));\n\
                try { o.k(); } catch (e) { r.push(e.name); } try { o.n(t); } catch (e) { r.push(e.name); }\n\
              }\n\
              print(r.join('|'));",
        spec: Some(
            "function sl(a, b) { return [typeof this, a, b].join(); }\n\
             function st(a) { 'use strict'; return [typeof this, a].join(); }\n\
             class K {} var o = { sl: sl, st: st, mx: Math.max, k: K, n: 7 }, r = [], R = Reflect;\n\
             for (var i = 0; i < 12; i++) {\n\
               var t = 'x' + i; r.push(R.apply(sl, o, []), R.apply(sl, o, [t]), R.apply(sl, o, [t, i]), R.apply(Math.max, o, [i, 3]), R.apply(sl, undefined, []), R.apply(sl, undefined, [i]), R.apply(sl, undefined, [i, t]), R.apply(st, undefined, [t]));\n\
               r.push(R.apply(sl, 5, []), R.apply(st, 5, [i]), R.apply(Math.max, Math, []), R.apply(Math.max, o, [1, 2, i, t.length]));\n\
               try { R.apply(K, o, []); } catch (e) { r.push(e.name); } try { R.apply(o.n, o, [t]); } catch (e) { r.push(e.name); }\n\
             }\n\
             print(r.join('|'));",
        ),
    },
    // ---- construct-site: the spec form first constructs other functions at each site, 20
    // times (after the threshold calls the caller has its vector), so the site is megamorphic
    // and every construct takes the cold path ----
    Case {
        path: "construct-site",
        name: "a plain constructor",
        src: "function P(x, y) { this.x = x; this.y = y; }\n\
              P.prototype.sum = function () { return this.x + this.y; };\n\
              function mk(C, a, b) { return new C(a, b); }\n\
              var s = 0, o; for (var i = 0; i < 30; i++) { o = mk(P, i, 2); s += o.sum(); }\n\
              print(s, Object.keys(o).join(), Object.getPrototypeOf(o) === P.prototype, o instanceof P, o.constructor === P, JSON.stringify(o));",
        spec: Some(
            "function P(x, y) { this.x = x; this.y = y; }\n\
             P.prototype.sum = function () { return this.x + this.y; };\n\
             function mk(C, a, b) { return new C(a, b); } for (var k = 0; k < 20; k++) mk(function D() {}, 0, 0);\n\
             var s = 0, o; for (var i = 0; i < 30; i++) { o = mk(P, i, 2); s += o.sum(); }\n\
             print(s, Object.keys(o).join(), Object.getPrototypeOf(o) === P.prototype, o instanceof P, o.constructor === P, JSON.stringify(o));",
        ),
    },
    Case {
        path: "construct-site",
        name: "missing and extra arguments, arguments and new.target",
        src: "function A(a, b, c) { this.n = arguments.length; this.t = new.target === A; this.v = [a, b, c].join('/'); this.s = show.apply(this, arguments); }\n\
              function mk0(C) { return new C(); } function mk1(C) { return new C(1); } function mk4(C) { return new C(1, 2, 3, 4); }\n\
              var r; for (var i = 0; i < 20; i++) { r = [mk0(A), mk1(A), mk4(A)]; }\n\
              print(JSON.stringify(r));",
        spec: Some(
            "function A(a, b, c) { this.n = arguments.length; this.t = new.target === A; this.v = [a, b, c].join('/'); this.s = show.apply(this, arguments); }\n\
             function mk0(C) { return new C(); } function mk1(C) { return new C(1); } function mk4(C) { return new C(1, 2, 3, 4); }\n\
             for (var k = 0; k < 20; k++) { mk0(function D() {}); mk1(function D() {}); mk4(function D() {}); }\n\
             var r; for (var i = 0; i < 20; i++) { r = [mk0(A), mk1(A), mk4(A)]; }\n\
             print(JSON.stringify(r));",
        ),
    },
    Case {
        path: "construct-site",
        name: "a new prototype, a prototype that is not an object, a returned object",
        src: "function P() { this.k = 1; }\n\
              function R(o) { this.k = 2; return o; }\n\
              function mk(C, a) { return new C(a); } function mkr(C, a) { return new C(a); }\n\
              var out = '', rs = [];\n\
              for (var i = 0; i < 30; i++) {\n\
                if (i === 10) P.prototype = { tag: 'b' };\n\
                if (i === 20) P.prototype = 5;\n\
                var p = mk(P); out += Object.getPrototypeOf(p) === Object.prototype ? 'O' : (p.tag || 'a');\n\
                var x = mkr(R, i % 3 === 0 ? { z: i } : (i % 3 === 1 ? i : null)); rs.push(x.z === undefined ? x.k : x.z);\n\
              }\n\
              print(out, rs.join());",
        spec: Some(
            "function P() { this.k = 1; }\n\
             function R(o) { this.k = 2; return o; }\n\
             function mk(C, a) { return new C(a); } function mkr(C, a) { return new C(a); }\n\
             for (var k = 0; k < 20; k++) { mk(function D() {}); mkr(function D() {}); }\n\
             var out = '', rs = [];\n\
             for (var i = 0; i < 30; i++) {\n\
               if (i === 10) P.prototype = { tag: 'b' };\n\
               if (i === 20) P.prototype = 5;\n\
               var p = mk(P); out += Object.getPrototypeOf(p) === Object.prototype ? 'O' : (p.tag || 'a');\n\
               var x = mkr(R, i % 3 === 0 ? { z: i } : (i % 3 === 1 ? i : null)); rs.push(x.z === undefined ? x.k : x.z);\n\
             }\n\
             print(out, rs.join());",
        ),
    },
    Case {
        path: "construct-site",
        name: "class constructors, field initializers and a derived class",
        src: "class B { constructor(x) { this.x = x; } get dbl() { return this.x * 2; } }\n\
              class F { a = 1; b = this.a + 1; constructor(c) { this.c = c; } }\n\
              class E extends B { constructor(x) { super(x); this.e = new.target === E; } }\n\
              function mkB(C, a) { return new C(a); } function mkF(C, a) { return new C(a); } function mkE(C, a) { return new C(a); }\n\
              var s = 0, f, e; for (var i = 0; i < 20; i++) { s += mkB(B, i).dbl; f = mkF(F, i); e = mkE(E, i); }\n\
              print(s, JSON.stringify(f), JSON.stringify(e), e instanceof B, Object.keys(f).join());",
        spec: Some(
            "class B { constructor(x) { this.x = x; } get dbl() { return this.x * 2; } }\n\
             class F { a = 1; b = this.a + 1; constructor(c) { this.c = c; } }\n\
             class E extends B { constructor(x) { super(x); this.e = new.target === E; } }\n\
             function mkB(C, a) { return new C(a); } function mkF(C, a) { return new C(a); } function mkE(C, a) { return new C(a); }\n\
             for (var k = 0; k < 20; k++) { mkB(class D {}); mkF(class D {}); mkE(class D {}); }\n\
             var s = 0, f, e; for (var i = 0; i < 20; i++) { s += mkB(B, i).dbl; f = mkF(F, i); e = mkE(E, i); }\n\
             print(s, JSON.stringify(f), JSON.stringify(e), e instanceof B, Object.keys(f).join());",
        ),
    },
    Case {
        path: "construct-site",
        name: "a throw in the constructor and a stack overflow of constructs",
        src: "function T(n) { if (n === 15) throw new RangeError('at ' + n); this.n = n; }\n\
              function mk(C, a) { return new C(a); }\n\
              var r = []; for (var i = 0; i < 20; i++) { try { r.push(mk(T, i).n); } catch (e) { r.push(e.name + ':' + e.message); } }\n\
              function D(n) { this.d = n > 0 ? mkd(D, n - 1) : null; }\n\
              function mkd(C, a) { return new C(a); }\n\
              var depth = 'none'; try { mkd(D, 1e6); } catch (e) { depth = e.name; }\n\
              print(r.join(), depth, mkd(D, 3).d.d.d.d);",
        spec: Some(
            "function T(n) { if (n === 15) throw new RangeError('at ' + n); this.n = n; }\n\
             function mk(C, a) { return new C(a); } for (var k = 0; k < 20; k++) mk(function X() {});\n\
             var r = []; for (var i = 0; i < 20; i++) { try { r.push(mk(T, i).n); } catch (e) { r.push(e.name + ':' + e.message); } }\n\
             function D(n) { this.d = n > 0 ? mkd(D, n - 1) : null; }\n\
             function mkd(C, a) { return new C(a); } for (var k = 0; k < 20; k++) mkd(function X() {});\n\
             var depth = 'none'; try { mkd(D, 1e6); } catch (e) { depth = e.name; }\n\
             print(r.join(), depth, mkd(D, 3).d.d.d.d);",
        ),
    },
    Case {
        path: "construct-site",
        name: "a long list of constructed cells across collections",
        src: "function N(v, next) { this.v = v; this.next = next; }\n\
              function mk(C, a, b) { return new C(a, b); }\n\
              var l = null; for (var i = 0; i < 50000; i++) l = mk(N, i, l);\n\
              var s = 0, n = 0; for (var p = l; p; p = p.next) { s += p.v; n++; }\n\
              print(n, s, l.v, Object.keys(l).join());",
        spec: Some(
            "function N(v, next) { this.v = v; this.next = next; }\n\
             function mk(C, a, b) { return new C(a, b); } for (var k = 0; k < 20; k++) mk(function D() {});\n\
             var l = null; for (var i = 0; i < 50000; i++) l = mk(N, i, l);\n\
             var s = 0, n = 0; for (var p = l; p; p = p.next) { s += p.v; n++; }\n\
             print(n, s, l.v, Object.keys(l).join());",
        ),
    },
    Case {
        path: "t0-operators",
        name: "number pairs or ToPrimitive",
        src: "var a = 7, b = 3;\n\
              print(a + b, a - b, a * b, a / b, a % b, a ** b, a | b, a & b, a ^ b, a << b, a >> b, a >>> b);\n\
              print(a < b, a <= b, a > b, a >= b, a === b, a == b, !a, -a, ~a);\n\
              var c = 2147483647; print(c + 1, -c - 2, c * 2, 0 * -1, 1 / (0 * -1));",
        spec: Some(
            "var a = { valueOf: function () { return 7; } }, b = new Number(3);\n\
             print(a + b, a - b, a * b, a / b, a % b, a ** b, a | b, a & b, a ^ b, a << b, a >> b, a >>> b);\n\
             print(a < b, a <= b, a > b, a >= b, a.valueOf() === b.valueOf(), a == b, !a.valueOf(), -a, ~a);\n\
             var c = new Number(2147483647); print(c + 1, -c - 2, c * 2, 0 * -1, 1 / (0 * -1));",
        ),
    },
    // A double below 2^63 takes one conversion in the fast body, the others go cold.
    Case {
        path: "t0-operators",
        name: "the bit operators on doubles: ToInt32 of each range",
        src: "var V = [0, -0, 1, -1, 31, 32, 33, 0.5, -0.5, 1.9, -1.9, 2147483647, 2147483648, -2147483648, -2147483649, 4294967295, 4294967296, 4294967297.5, -4294967295, 3345072188, 9007199254740991, 9007199254740992, -9007199254740993, 1125899906842624.5, 9223372036854774784, 9223372036854775808, -9223372036854775808, -9223372036854774784, 9223372036854777856, -9223372036854777856, 18446744073709551616, 1e19, 1e25, -1e25, 1.7976931348623157e308, 5e-324, NaN, Infinity, -Infinity];\n\
              var out = [], h = 0; function m(v) { if (Object.is(v, -0) || v !== v) throw 1; h = (h * 31 + v) % 1000000007; return v; }\n\
              for (var i = 0; i < V.length; i++) { var x = V[i], r = [];\n\
              for (var j = 0; j < V.length; j++) { var y = V[j]; m(x & y); m(x | y); m(x ^ y); m(x << y); m(x >> y); m(x >>> y); }\n\
              r.push(~x, x & 255, x | 1, x ^ -1, x << 3, x >> 2, x >>> 0, x >>> 1, x & 0xffffffff, x ^ 0xc761c23c); out.push(h + ':' + r.join()); }\n\
              print(out.join('\\n'));",
        spec: Some(
            "var V = [0, -0, 1, -1, 31, 32, 33, 0.5, -0.5, 1.9, -1.9, 2147483647, 2147483648, -2147483648, -2147483649, 4294967295, 4294967296, 4294967297.5, -4294967295, 3345072188, 9007199254740991, 9007199254740992, -9007199254740993, 1125899906842624.5, 9223372036854774784, 9223372036854775808, -9223372036854775808, -9223372036854774784, 9223372036854777856, -9223372036854777856, 18446744073709551616, 1e19, 1e25, -1e25, 1.7976931348623157e308, 5e-324, NaN, Infinity, -Infinity];\n\
              var out = [], h = 0; function m(v) { if (Object.is(v, -0) || v !== v) throw 1; h = (h * 31 + v) % 1000000007; return v; }\n\
              for (var i = 0; i < V.length; i++) { var x = V[i], r = [];\n\
              for (var j = 0; j < V.length; j++) { var y = V[j]; var X = Object(x), Y = Object(y); m(X & Y); m(X | Y); m(X ^ Y); m(X << Y); m(X >> Y); m(X >>> Y); }\n\
              var X = Object(x); r.push(~X, X & 255, X | 1, X ^ -1, X << 3, X >> 2, X >>> 0, X >>> 1, X & 0xffffffff, X ^ 0xc761c23c); out.push(h + ':' + r.join()); }\n\
              print(out.join('\\n'));",
        ),
    },
    Case {
        path: "ic-named",
        name: "an IC hit or Reflect.get and Reflect.set",
        src: "function P(x) { this.x = x; } var s = 0;\n\
              for (var i = 0; i < 20; i++) { var p = new P(i); p.y = p.x + 1; s += p.x + p.y; }\n\
              print(s);",
        spec: Some(
            "function P(x) { Reflect.set(this, 'x', x); } var s = 0;\n\
             for (var i = 0; i < 20; i++) { var p = new P(i); Reflect.set(p, 'y', Reflect.get(p, 'x') + 1); s += Reflect.get(p, 'x') + Reflect.get(p, 'y'); }\n\
             print(s);",
        ),
    },
    Case {
        path: "ic-named",
        name: "a megamorphic load (the stub cache probe of the GetNamedProperty handler and of the fused GetNamedPropertyStar handler: `var v = o.x`) or Reflect.get",
        src: "function mk(i) { var o = {}; o['p' + i] = i; o.x = i; return o; }\n\
              function getx(o) { return o.x; } function getxs(o) { var v = o.x; return v; }\n\
              var os = []; for (var i = 0; i < 12; i++) os.push(mk(i));\n\
              var s = 0, t = 0; for (var r = 0; r < 30; r++) for (var i = 0; i < 12; i++) { s += getx(os[i]); t += getxs(os[i]); }\n\
              var P = { x: 100 }; var c = Object.create(P); c.k = 1; s += getx(c) + getx(c); t += getxs(c) + getxs(c);\n\
              P.x = 7; s += getx(c); t += getxs(c); Object.defineProperty(c, 'x', { value: 9 }); s += getx(c); t += getxs(c);\n\
              print(s, getx({}), getx(Object.create(null)), getx('str'), getx(5));\n\
              print(t, getxs({}), getxs(Object.create(null)), getxs('str'), getxs(5));",
        spec: Some(
            "function mk(i) { var o = {}; o['p' + i] = i; o.x = i; return o; }\n\
             function getx(o) { return Reflect.get(Object(o), 'x', o); } function getxs(o) { var v = Reflect.get(Object(o), 'x', o); return v; }\n\
             var os = []; for (var i = 0; i < 12; i++) os.push(mk(i));\n\
             var s = 0, t = 0; for (var r = 0; r < 30; r++) for (var i = 0; i < 12; i++) { s += getx(os[i]); t += getxs(os[i]); }\n\
             var P = { x: 100 }; var c = Object.create(P); c.k = 1; s += getx(c) + getx(c); t += getxs(c) + getxs(c);\n\
             P.x = 7; s += getx(c); t += getxs(c); Object.defineProperty(c, 'x', { value: 9 }); s += getx(c); t += getxs(c);\n\
             print(s, getx({}), getx(Object.create(null)), getx('str'), getx(5));\n\
             print(t, getxs({}), getxs(Object.create(null)), getxs('str'), getxs(5));",
        ),
    },
    Case {
        path: "ic-named",
        name: "the smi handler kinds of a named load and of the fused GetNamedPropertyStar (in-object and out-of-line fields, array and string length) or Reflect.get",
        src: "function fresh(n) { var o = {}; for (var i = 0; i < n; i++) o['p' + i] = i; o.x = n; return o; }\n\
              function gx(o) { return o.x; } function len(o) { return o.length; }\n\
              function gxs(o) { var v = o.x; return v; } function lens(o) { var n = o.length; return n; }\n\
              var s = 0, r = [], q = [];\n\
              for (var k = 0; k < 3; k++) for (var n = 0; n < 14; n++) { s += gx(fresh(n)); q.push(gxs(fresh(n))); }\n\
              var a = [1, 2, 3], t = 'abcd';\n\
              for (var k = 0; k < 20; k++) { a.push(k); r.push(len(a), len(t + k), len(fresh(k & 3))); q.push(lens(a), lens(t + k), lens(fresh(k & 3))); }\n\
              print(s, r.join());\n\
              print(q.join());",
        spec: Some(
            "function fresh(n) { var o = {}; for (var i = 0; i < n; i++) o['p' + i] = i; o.x = n; return o; }\n\
             function gx(o) { return Reflect.get(Object(o), 'x', o); } function len(o) { return Reflect.get(Object(o), 'length', o); }\n\
             function gxs(o) { var v = Reflect.get(Object(o), 'x', o); return v; } function lens(o) { var n = Reflect.get(Object(o), 'length', o); return n; }\n\
             var s = 0, r = [], q = [];\n\
             for (var k = 0; k < 3; k++) for (var n = 0; n < 14; n++) { s += gx(fresh(n)); q.push(gxs(fresh(n))); }\n\
             var a = [1, 2, 3], t = 'abcd';\n\
             for (var k = 0; k < 20; k++) { a.push(k); r.push(len(a), len(t + k), len(fresh(k & 3))); q.push(lens(a), lens(t + k), lens(fresh(k & 3))); }\n\
             print(s, r.join());\n\
             print(q.join());",
        ),
    },
    // M8-P0 TS-STORE: a megamorphic 0x24 store probes the stub cache in the handler's cold
    // body (`ic::handler_mega_store`), and an add that needs a larger SLOTS cell grows it on the
    // miss path and stores through its case (`ic::grow_add`). The spec form stores with
    // Reflect.set (the generic [[Set]]); a strict failure throws a TypeError in both forms.
    Case {
        path: "ic-named",
        name: "an add with growth of the SLOTS cell (monomorphic, polymorphic and megamorphic store sites; the store probe of the SetNamedProperty handler) or Reflect.set",
        src: "function fresh(n) { var o = {}; for (var i = 0; i < n; i++) o['p' + i] = i; return o; }\n\
              function addx(o, v) { o.x = v; return o; }\n\
              function addyz(o, v) { o.y = v; o.z = v + 1; return o; }\n\
              function addw(o, v) { o.w = v; return o; }\n\
              var r = [], s = 0;\n\
              for (var n = 0; n < 20; n++) for (var k = 0; k < 3; k++) { var o = addyz(addx(fresh(n), n * 10 + k), k); s += o.x + o.y + o.z + Object.keys(o).length; if (k === 2 && n % 5 === 0) r.push(Object.keys(o).join()); }\n\
              for (var k = 0; k < 16; k++) { s += addw(fresh(4), k).w + addw(fresh(8 + (k & 1) * 4), k).w; }\n\
              var m = []; for (var k = 0; k < 12; k++) { var o = fresh(6); addx(o, k); addyz(o, k); m.push(o.x + o.y + o.z); }\n\
              print(s, m.join(), r.join(' | '));",
        spec: Some(
            "function fresh(n) { var o = {}; for (var i = 0; i < n; i++) o['p' + i] = i; return o; }\n\
             function addx(o, v) { Reflect.set(o, 'x', v); return o; }\n\
             function addyz(o, v) { Reflect.set(o, 'y', v); Reflect.set(o, 'z', v + 1); return o; }\n\
             function addw(o, v) { Reflect.set(o, 'w', v); return o; }\n\
             var r = [], s = 0;\n\
             for (var n = 0; n < 20; n++) for (var k = 0; k < 3; k++) { var o = addyz(addx(fresh(n), n * 10 + k), k); s += o.x + o.y + o.z + Object.keys(o).length; if (k === 2 && n % 5 === 0) r.push(Object.keys(o).join()); }\n\
             for (var k = 0; k < 16; k++) { s += addw(fresh(4), k).w + addw(fresh(8 + (k & 1) * 4), k).w; }\n\
             var m = []; for (var k = 0; k < 12; k++) { var o = fresh(6); addx(o, k); addyz(o, k); m.push(o.x + o.y + o.z); }\n\
             print(s, m.join(), r.join(' | '));",
        ),
    },
    Case {
        path: "ic-named",
        name: "an add to a frozen, sealed, non-extensible or dictionary receiver, after a setter or a read-only property appears on the prototype, and with a Proxy on the chain, or Reflect.set",
        src: "function fresh(n, p) { var o = p === undefined ? {} : Object.create(p); for (var i = 0; i < n; i++) o['p' + i] = i; return o; }\n\
              function addx(o, v) { o.x = v; return o.x; }\n\
              function saddx(o, v) { 'use strict'; o.x = v; return o.x; }\n\
              var r = [], log = [];\n\
              for (var n = 0; n < 9; n++) for (var k = 0; k < 2; k++) { r.push(addx(fresh(n), k)); r.push(saddx(fresh(n), k)); }\n\
              var f = Object.freeze(fresh(4)), se = Object.seal(fresh(4)), ne = Object.preventExtensions(fresh(4));\n\
              r.push(addx(f, 1), addx(se, 2), addx(ne, 3));\n\
              [f, se, ne].forEach(function (o) { try { saddx(o, 4); } catch (e) { r.push(e.name); } });\n\
              var d = fresh(6); for (var n = 0; n < 40; n++) d['z' + n] = n; for (n = 0; n < 40; n++) delete d['z' + n]; delete d.p2; r.push(addx(d, 5), saddx(fresh(6), 6), Object.keys(d).join());\n\
              var P = {}, os = [];\n\
              for (var n = 0; n < 9; n++) os.push(fresh(n, P));\n\
              for (var k = 0; k < 2; k++) os.forEach(function (o, i) { r.push(addx(fresh(i, P), k)); });\n\
              Object.defineProperty(P, 'x', { set: function (v) { log.push('set' + v); }, get: function () { return 'g'; }, configurable: true });\n\
              os.forEach(function (o, i) { r.push(addx(o, i), saddx(fresh(i, P), i)); });\n\
              Object.defineProperty(P, 'x', { value: 'ro', writable: false, configurable: true });\n\
              os.forEach(function (o, i) { r.push(addx(fresh(i, P), i)); try { saddx(fresh(i, P), i); } catch (e) { r.push(e.name); } });\n\
              delete P.x;\n\
              var px = new Proxy({}, { set: function (t, k, v, rcv) { log.push('px' + String(k) + v); return Reflect.set(t, k, v, rcv); } });\n\
              for (var n = 0; n < 9; n++) { var c = fresh(0, px); c.q = n; r.push(addx(c, n), saddx(c, n + 1), Object.keys(c).join()); }\n\
              print(r.join(), log.join());",
        spec: Some(
            "function fresh(n, p) { var o = p === undefined ? {} : Object.create(p); for (var i = 0; i < n; i++) o['p' + i] = i; return o; }\n\
             function addx(o, v) { Reflect.set(o, 'x', v); return o.x; }\n\
             function saddx(o, v) { 'use strict'; if (!Reflect.set(o, 'x', v)) throw new TypeError('x'); return o.x; }\n\
             var r = [], log = [];\n\
             for (var n = 0; n < 9; n++) for (var k = 0; k < 2; k++) { r.push(addx(fresh(n), k)); r.push(saddx(fresh(n), k)); }\n\
             var f = Object.freeze(fresh(4)), se = Object.seal(fresh(4)), ne = Object.preventExtensions(fresh(4));\n\
             r.push(addx(f, 1), addx(se, 2), addx(ne, 3));\n\
             [f, se, ne].forEach(function (o) { try { saddx(o, 4); } catch (e) { r.push(e.name); } });\n\
             var d = fresh(6); for (var n = 0; n < 40; n++) d['z' + n] = n; for (n = 0; n < 40; n++) delete d['z' + n]; delete d.p2; r.push(addx(d, 5), saddx(fresh(6), 6), Object.keys(d).join());\n\
             var P = {}, os = [];\n\
             for (var n = 0; n < 9; n++) os.push(fresh(n, P));\n\
             for (var k = 0; k < 2; k++) os.forEach(function (o, i) { r.push(addx(fresh(i, P), k)); });\n\
             Object.defineProperty(P, 'x', { set: function (v) { log.push('set' + v); }, get: function () { return 'g'; }, configurable: true });\n\
             os.forEach(function (o, i) { r.push(addx(o, i), saddx(fresh(i, P), i)); });\n\
             Object.defineProperty(P, 'x', { value: 'ro', writable: false, configurable: true });\n\
             os.forEach(function (o, i) { r.push(addx(fresh(i, P), i)); try { saddx(fresh(i, P), i); } catch (e) { r.push(e.name); } });\n\
             delete P.x;\n\
             var px = new Proxy({}, { set: function (t, k, v, rcv) { log.push('px' + String(k) + v); return Reflect.set(t, k, v, rcv); } });\n\
             for (var n = 0; n < 9; n++) { var c = fresh(0, px); c.q = n; r.push(addx(c, n), saddx(c, n + 1), Object.keys(c).join()); }\n\
             print(r.join(), log.join());",
        ),
    },
    // M8-P0 TS-STORE, the 0x25 form (JIT review B1): class fields and the properties of an
    // object literal with a `__proto__` are DefineNamedOwnProperty (0x25) adds. They need a
    // larger SLOTS cell, so they grow on the miss path (`ic::grow_add` without the validity
    // cell check): the literal at monomorphic sites (`ic::grow_store`), the fields of the second
    // pass at megamorphic sites (`ic::mega_store`, after the probe in the handler cold body).
    // A define skips the prototype chain, so the setter `x` on the prototype must not run. The
    // spec form defines with Reflect.defineProperty (CreateDataProperty). node v26 gives the
    // same line for both forms: 6,3,...,6,14 twice, then 9,0,...,9,11, and an empty log.
    Case {
        path: "ic-named",
        name: "a define with growth of the SLOTS cell (class fields and an object literal; the store probe of the DefineNamedOwnProperty handler) past a setter on the prototype, or Reflect.defineProperty",
        src: "var log = [], r = []; var P = {};\n\
              Object.defineProperty(P, 'x', { set: function (v) { log.push('set' + v); }, configurable: true });\n\
              class A { constructor(n) { for (var i = 0; i < n; i++) this['q' + i] = i; } }\n\
              class B extends A { x = 1; y = 2; z = 3; constructor(n) { super(n); } }\n\
              Object.setPrototypeOf(B.prototype, Object.create(A.prototype, { x: { set: function (v) { log.push('bset' + v); }, configurable: true } }));\n\
              for (var k = 0; k < 2; k++) for (var n = 0; n < 12; n++) { var b = new B(n); r.push(b.x + b.y + b.z, Object.keys(b).length); }\n\
              for (var n = 0; n < 12; n++) { var l = { __proto__: P, a: n, b: n + 1, c: n + 2, d: n + 3, e: n + 4, f: n + 5, g: n + 6, h: n + 7, x: n }; r.push(Object.keys(l).length, l.x); }\n\
              print(r.join(), log.join());",
        spec: Some(
            "function dp(o, k, v) { Reflect.defineProperty(o, k, { value: v, writable: true, enumerable: true, configurable: true }); }\n\
             var log = [], r = []; var P = {};\n\
             Object.defineProperty(P, 'x', { set: function (v) { log.push('set' + v); }, configurable: true });\n\
             class A { constructor(n) { for (var i = 0; i < n; i++) this['q' + i] = i; } }\n\
             class B extends A { constructor(n) { super(n); dp(this, 'x', 1); dp(this, 'y', 2); dp(this, 'z', 3); } }\n\
             Object.setPrototypeOf(B.prototype, Object.create(A.prototype, { x: { set: function (v) { log.push('bset' + v); }, configurable: true } }));\n\
             for (var k = 0; k < 2; k++) for (var n = 0; n < 12; n++) { var b = new B(n); r.push(b.x + b.y + b.z, Object.keys(b).length); }\n\
             for (var n = 0; n < 12; n++) { var l = Object.create(P); dp(l, 'a', n); dp(l, 'b', n + 1); dp(l, 'c', n + 2); dp(l, 'd', n + 3); dp(l, 'e', n + 4); dp(l, 'f', n + 5); dp(l, 'g', n + 6); dp(l, 'h', n + 7); dp(l, 'x', n); r.push(Object.keys(l).length, l.x); }\n\
             print(r.join(), log.join());",
        ),
    },
    // M10-P2 LEVER-12 NAMED-STORE-MEGA: a one-byte megamorphic 0x24 or 0x25 probes the stub
    // cache in its fast body (`ic::store_or_mega`) and on a hit stores with no cold-body call.
    // Field stores and adds at megamorphic sloppy and strict 0x24 sites (12 shapes; each round
    // after the first one hits); then a read-only `y` on the prototype: the 0x24 add misses
    // (its validity cell) and fails, a TypeError when strict; then class fields, 0x25 adds at
    // a megamorphic site past that read-only `y` (a define does not check the chain). The spec
    // form stores with Reflect.set and defines with Reflect.defineProperty. node v26 gives the
    // same line for both forms.
    Case {
        path: "ic-named",
        name: "megamorphic stores, adds and defines (the store probe of the SetNamedProperty and DefineNamedOwnProperty fast bodies) past a read-only property on the prototype, or Reflect.set and Reflect.defineProperty",
        src: "function mk(i) { var o = {}; o['p' + i] = i; o.x = i; return o; }\n\
              function setx(o, v) { o.x = v; return o.x; }\n\
              function ssetx(o, v) { 'use strict'; o.x = v; return o.x; }\n\
              function addy(o, v) { o.y = v; return o.y; }\n\
              function saddy(o, v) { 'use strict'; o.y = v; return o.y; }\n\
              var os = [], r = [], s = 0;\n\
              for (var i = 0; i < 12; i++) os.push(mk(i));\n\
              for (var k = 0; k < 20; k++) for (var i = 0; i < 12; i++) s += setx(os[i], k + i) + ssetx(os[i], k - i) + addy(mk(i), k) + saddy(mk(i), -k);\n\
              var P = { pp: 0 };\n\
              function under(i) { var c = Object.create(P); c['p' + i] = i; return c; }\n\
              for (var k = 0; k < 2; k++) for (var i = 0; i < 12; i++) r.push(addy(under(i), k), saddy(under(i), k));\n\
              Object.defineProperty(P, 'y', { value: 'ro', writable: false, configurable: true });\n\
              for (var i = 0; i < 12; i++) { r.push(addy(under(i), i)); try { saddy(under(i), i); } catch (e) { r.push(e.name); } }\n\
              class A { constructor(n) { for (var i = 0; i < n; i++) this['q' + i] = i; } }\n\
              class B extends A { y = 5; constructor(n) { super(n); } }\n\
              Object.setPrototypeOf(B.prototype, Object.create(A.prototype, { y: { value: 'ro', writable: false, configurable: true } }));\n\
              for (var k = 0; k < 3; k++) for (var n = 0; n < 12; n++) { var b = new B(n); r.push(b.y, Object.keys(b).length); }\n\
              print(s, r.join());",
        spec: Some(
            "function mk(i) { var o = {}; o['p' + i] = i; o.x = i; return o; }\n\
             function setx(o, v) { Reflect.set(o, 'x', v); return o.x; }\n\
             function ssetx(o, v) { 'use strict'; if (!Reflect.set(o, 'x', v)) throw new TypeError('x'); return o.x; }\n\
             function addy(o, v) { Reflect.set(o, 'y', v); return o.y; }\n\
             function saddy(o, v) { 'use strict'; if (!Reflect.set(o, 'y', v)) throw new TypeError('y'); return o.y; }\n\
             var os = [], r = [], s = 0;\n\
             for (var i = 0; i < 12; i++) os.push(mk(i));\n\
             for (var k = 0; k < 20; k++) for (var i = 0; i < 12; i++) s += setx(os[i], k + i) + ssetx(os[i], k - i) + addy(mk(i), k) + saddy(mk(i), -k);\n\
             var P = { pp: 0 };\n\
             function under(i) { var c = Object.create(P); c['p' + i] = i; return c; }\n\
             for (var k = 0; k < 2; k++) for (var i = 0; i < 12; i++) r.push(addy(under(i), k), saddy(under(i), k));\n\
             Object.defineProperty(P, 'y', { value: 'ro', writable: false, configurable: true });\n\
             for (var i = 0; i < 12; i++) { r.push(addy(under(i), i)); try { saddy(under(i), i); } catch (e) { r.push(e.name); } }\n\
             function dp(o, k, v) { Reflect.defineProperty(o, k, { value: v, writable: true, enumerable: true, configurable: true }); }\n\
             class A { constructor(n) { for (var i = 0; i < n; i++) this['q' + i] = i; } }\n\
             class B extends A { constructor(n) { super(n); dp(this, 'y', 5); } }\n\
             Object.setPrototypeOf(B.prototype, Object.create(A.prototype, { y: { value: 'ro', writable: false, configurable: true } }));\n\
             for (var k = 0; k < 3; k++) for (var n = 0; n < 12; n++) { var b = new B(n); r.push(b.y, Object.keys(b).length); }\n\
             print(s, r.join());",
        ),
    },
    // E8 PRIVATE-NAME-IC: a private name asks the stub cache in the cold bodies of the 4 keyed
    // opcodes and in the runtime calls (`ic/private.rs`): the load, the store, the add (with
    // growth of the SLOTS cell), the brand check of a method and an accessor, and `#x in o`. Two
    // evaluations of one class put their names on one object. The spec form runs the same program
    // on objects in dictionary mode, which get no case (`case_shape`), so each access is the own
    // operation. node v26 gives the same line for both forms.
    Case {
        path: "ic-named",
        name: "private names (load, store, add, brand check and `in` through the stub cache) or the same on dictionary-mode objects",
        src: "function mk(n) { var o = {}; for (var i = 0; i < n; i++) o['p' + i] = i; return o; }\n\
              class Base { constructor(o) { return o; } }\n\
              function make() { return class C extends Base {\n\
              #x = 1; #y = 'a'; #z; #m() { return this.#x; } get #g() { return this.#y; } set #g(v) { this.#y = v; }\n\
              static has(o) { return #x in o; } static get(o) { return o.#x; } static set(o, v) { o.#x = v; return o.#x; }\n\
              static m(o) { return o.#m(); } static g(o, v) { o.#g = v; o.#z = o.#g; return o.#z; } }; }\n\
              function t(f) { try { return String(f()); } catch (e) { return e.name + ': ' + e.message; } }\n\
              var A = make(), B = make(), r = [];\n\
              for (var k = 0; k < 4; k++) for (var n = 0; n < 12; n++) {\n\
              var o = mk(n); new A(o); r.push(A.has(o), B.has(o), t(function () { return B.get(o); }), t(function () { return B.set(o, 0); }), t(function () { return B.m(o); }));\n\
              new B(o); A.set(o, n); B.set(o, k + 0.5); r.push(A.get(o), B.get(o), A.m(o), B.m(o), A.g(o, 'g' + n), B.g(o, k));\n\
              r.push(A.set(o, 's' + k), A.set(o, o) === o, A.set(o, undefined), t(function () { return new A(o); }), t(function () { return A.get(mk(n)); }), Object.keys(o).join(''));\n\
              Object.freeze(o); r.push(A.set(o, n), B.get(o), A.has(o), B.g(o, n)); }\n\
              [null, undefined, 1, 'x'].forEach(function (v) { r.push(t(function () { return A.get(v); }), t(function () { return A.set(v, 1); }), t(function () { return A.has(v); })); });\n\
              print(r.join('|'));",
        spec: Some(
            "function mk(n) { var o = {}, i; for (i = 0; i < 40; i++) o['d' + i] = 0; for (i = 0; i < n; i++) o['p' + i] = i; for (i = 0; i < 40; i++) delete o['d' + i]; return o; }\n\
             class Base { constructor(o) { return o; } }\n\
             function make() { return class C extends Base {\n\
             #x = 1; #y = 'a'; #z; #m() { return this.#x; } get #g() { return this.#y; } set #g(v) { this.#y = v; }\n\
             static has(o) { return #x in o; } static get(o) { return o.#x; } static set(o, v) { o.#x = v; return o.#x; }\n\
             static m(o) { return o.#m(); } static g(o, v) { o.#g = v; o.#z = o.#g; return o.#z; } }; }\n\
             function t(f) { try { return String(f()); } catch (e) { return e.name + ': ' + e.message; } }\n\
             var A = make(), B = make(), r = [];\n\
             for (var k = 0; k < 4; k++) for (var n = 0; n < 12; n++) {\n\
             var o = mk(n); new A(o); r.push(A.has(o), B.has(o), t(function () { return B.get(o); }), t(function () { return B.set(o, 0); }), t(function () { return B.m(o); }));\n\
             new B(o); A.set(o, n); B.set(o, k + 0.5); r.push(A.get(o), B.get(o), A.m(o), B.m(o), A.g(o, 'g' + n), B.g(o, k));\n\
             r.push(A.set(o, 's' + k), A.set(o, o) === o, A.set(o, undefined), t(function () { return new A(o); }), t(function () { return A.get(mk(n)); }), Object.keys(o).join(''));\n\
             Object.freeze(o); r.push(A.set(o, n), B.get(o), A.has(o), B.g(o, n)); }\n\
             [null, undefined, 1, 'x'].forEach(function (v) { r.push(t(function () { return A.get(v); }), t(function () { return A.set(v, 1); }), t(function () { return A.has(v); })); });\n\
             print(r.join('|'));",
        ),
    },
    // ---- ic-global (M7-P2 GLOBALS) ----
    // Each form runs its harness (the counters, the loops, the called functions) in a function
    // scope, so only the binding under test is global, and the functions that read or write it
    // run 12 or more times: past the feedback threshold (8 calls), so the src form reaches the
    // global IC hit path, and the spec form (Reflect on globalThis, or a with-scope lookup)
    // does not hit the global IC (fixer r2b: Claude reviewer REV-5, JIT reviewer J5).
    Case {
        path: "ic-global",
        name: "a var, a function and a builtin: IC hits or Reflect on globalThis",
        src: "var g = 1; function inc() { g = g + 1; return g; }\n\
              (function () {\n\
                function rd() { return g + (typeof Math).length + parseInt('7'); }\n\
                function step() { inc(); return rd(); }\n\
                var s = 0; for (var i = 0; i < 30; i++) s += step();\n\
                print(s, g, typeof notThere);\n\
              })();",
        spec: Some(
            "var g = 1, inc;\n\
             (function () {\n\
               var R = Reflect, G = globalThis;\n\
               R.set(G, 'inc', function () { R.set(G, 'g', R.get(G, 'g') + 1); return R.get(G, 'g'); });\n\
               function rd() { return R.get(G, 'g') + (typeof R.get(G, 'Math')).length + R.get(G, 'parseInt')('7'); }\n\
               function step() { R.get(G, 'inc')(); return rd(); }\n\
               var s = 0; for (var i = 0; i < 30; i++) s += step();\n\
               print(s, R.get(G, 'g'), typeof R.get(G, 'notThere'));\n\
             })();",
        ),
    },
    Case {
        path: "ic-global",
        name: "the global object's shape changes between hits (polymorphic), then deletes",
        src: "var g = 3;\n\
              (function () {\n\
                function f() { return typeof h1 === 'undefined' ? g : g + h1; }\n\
                var G = globalThis, s = 0; for (var r = 0; r < 12; r++) s += f();\n\
                G.h1 = 1; s += f() + f(); G.h2 = 2; s += f() + f();\n\
                G.h3 = 3; s += f() + f(); g = 10; s += f();\n\
                delete G.h1; s += f() + f(); delete G.h3; s += f() + f();\n\
                print(s, typeof h1, typeof h2, typeof h3);\n\
              })();",
        spec: Some(
            "var g = 3;\n\
             (function () {\n\
               var R = Reflect, G = globalThis;\n\
               function f() { return R.has(G, 'h1') ? R.get(G, 'g') + R.get(G, 'h1') : R.get(G, 'g'); }\n\
               var s = 0; for (var r = 0; r < 12; r++) s += f();\n\
               G.h1 = 1; s += f() + f(); G.h2 = 2; s += f() + f();\n\
               G.h3 = 3; s += f() + f(); R.set(G, 'g', 10); s += f();\n\
               delete G.h1; s += f() + f(); delete G.h3; s += f() + f();\n\
               print(s, typeof R.get(G, 'h1'), typeof R.get(G, 'h2'), typeof R.get(G, 'h3'));\n\
             })();",
        ),
    },
    Case {
        path: "ic-global",
        name: "let and const bindings and the TDZ: IC hits or a with-scope lookup",
        src: "(function () {\n\
                function early() { return T; }\n\
                var e = 0; for (var i = 0; i < 12; i++) { try { early(); } catch (x) { if (x.name === 'ReferenceError') e++; } }\n\
                print(e);\n\
              })();\n\
              let T = 4; let L = 2; const C = 5;\n\
              (function () {\n\
                function early() { return T; } function f() { L = L + C; return L; } function setC() { C = 1; }\n\
                var s = 0; for (var i = 0; i < 20; i++) s += f() + early();\n\
                var e = 0; for (var i = 0; i < 12; i++) { try { setC(); } catch (x) { if (x.name === 'TypeError') e++; } }\n\
                print(s, e, L, C, typeof T);\n\
              })();",
        spec: Some(
            "(function () {\n\
               function early() { with ({}) return T; }\n\
               var e = 0; for (var i = 0; i < 12; i++) { try { early(); } catch (x) { if (x.name === 'ReferenceError') e++; } }\n\
               print(e);\n\
             })();\n\
             let T = 4; let L = 2; const C = 5;\n\
             (function () {\n\
               function early() { with ({}) return T; } function f() { with ({}) { L = L + C; return L; } }\n\
               function setC() { with ({}) C = 1; }\n\
               var s = 0; for (var i = 0; i < 20; i++) s += f() + early();\n\
               var e = 0; for (var i = 0; i < 12; i++) { try { setC(); } catch (x) { if (x.name === 'TypeError') e++; } }\n\
               with ({}) print(s, e, L, C, typeof T);\n\
             })();",
        ),
    },
    Case {
        path: "ic-global",
        name: "a lazy namespace key (Temporal): the first load installs it, later loads hit",
        src: "(function () {\n\
                function t() { return typeof Temporal; } function g() { return Temporal; }\n\
                var a, b, c = 0; for (var i = 0; i < 20; i++) { a = g(); b = t(); if (a === g()) c++; }\n\
                print(b, Object.prototype.toString.call(a), c, a === globalThis.Temporal);\n\
                function w(v) { Temporal = v; } for (var i = 0; i < 20; i++) w(i);\n\
                print(g(), t());\n\
              })();",
        spec: Some(
            "(function () {\n\
               var R = Reflect, G = globalThis;\n\
               function t() { return typeof R.get(G, 'Temporal'); } function g() { return R.get(G, 'Temporal'); }\n\
               var a, b, c = 0; for (var i = 0; i < 20; i++) { a = g(); b = t(); if (a === g()) c++; }\n\
               print(b, Object.prototype.toString.call(a), c, a === G.Temporal);\n\
               function w(v) { R.set(G, 'Temporal', v); } for (var i = 0; i < 20; i++) w(i);\n\
               print(g(), t());\n\
             })();",
        ),
    },
    // M8-P3 LEVER-6: `typeof g` at a polymorphic global site (the x86-64 fast body of
    // `LdaGlobalInsideTypeof` leaves it to its cold body, which hits there), a lexical binding
    // and a name that is not there.
    Case {
        path: "ic-global",
        name: "typeof of a global at a polymorphic site, a let binding and a missing name",
        src: "var g = 'v'; let L = 1;\n\
              (function () {\n\
                function t() { return typeof g + typeof L + typeof q; }\n\
                var G = globalThis, r = [];\n\
                for (var i = 0; i < 12; i++) { r.push(t()); G['p' + (i % 4)] = i; }\n\
                G.q = 0; r.push(t()); delete G.q; r.push(t()); g = 2; r.push(t());\n\
                print(r.join());\n\
              })();",
        spec: Some(
            "var g = 'v'; let L = 1;\n\
             (function () {\n\
               var R = Reflect, G = globalThis;\n\
               function t() { return typeof R.get(G, 'g') + typeof L + typeof R.get(G, 'q'); }\n\
               var r = [];\n\
               for (var i = 0; i < 12; i++) { r.push(t()); G['p' + (i % 4)] = i; }\n\
               G.q = 0; r.push(t()); delete G.q; r.push(t()); g = 2; r.push(t());\n\
               print(r.join());\n\
             })();",
        ),
    },
    Case {
        path: "keyed-access",
        name: "an int32 key or a string key",
        src: "var a = [1, 2, 3]; var s = 0; for (var i = 0; i < 3; i++) { a[i] = a[i] * 2; s += a[i]; }\n\
              print(s, a.join(), a[5], a[-1]);",
        spec: Some(
            "var a = [1, 2, 3]; var s = 0; for (var i = 0; i < 3; i++) { a[String(i)] = a[String(i)] * 2; s += a[String(i)]; }\n\
             print(s, a.join(), a['5'], a['-1']);",
        ),
    },
    // The ELEMKINDS levels (M7-P3 fixer r1): `keyed_ic::fast_set` sends a FROZEN array cold
    // in each state of the site (no vector, monomorphic, megamorphic); a SEALED one stores.
    Case {
        path: "keyed-access",
        name: "a frozen or sealed array at a store site",
        src: "function once(a) { a[0] = 9; return a[0]; } print(once(Object.freeze([1, 2])));\n\
              function st(a, i, v) { a[i] = v; return a[i]; } function sst(a, i, v) { 'use strict'; a[i] = v; return a[i]; }\n\
              var p = [1, 2, 3]; for (var i = 0; i < 20; i++) { st(p, i % 3, i); sst(p, i % 3, i); }\n\
              var f = Object.freeze([1, 2, 3]), s = Object.seal([1.5, 2.5]);\n\
              print(st(f, 0, 9), st(s, 1, 0.25), st(p, 2, 7), sst(s, 0, 'x'));\n\
              try { sst(f, 1, 9); } catch (e) { print(e.name); }\n\
              print(f.join(), s.join(), p.join(), Object.isFrozen(f), Object.isSealed(s), Object.isFrozen(s));",
        spec: Some(
            "function once(a) { a[String(0)] = 9; return a[String(0)]; } print(once(Object.freeze([1, 2])));\n\
             function st(a, i, v) { a[String(i)] = v; return a[String(i)]; } function sst(a, i, v) { 'use strict'; a[String(i)] = v; return a[String(i)]; }\n\
             var p = [1, 2, 3]; for (var i = 0; i < 20; i++) { st(p, i % 3, i); sst(p, i % 3, i); }\n\
             var f = Object.freeze([1, 2, 3]), s = Object.seal([1.5, 2.5]);\n\
             print(st(f, 0, 9), st(s, 1, 0.25), st(p, 2, 7), sst(s, 0, 'x'));\n\
             try { sst(f, 1, 9); } catch (e) { print(e.name); }\n\
             print(f.join(), s.join(), p.join(), Object.isFrozen(f), Object.isSealed(s), Object.isFrozen(s));",
        ),
    },
    Case {
        path: "keyed-access",
        name: "a frozen array at a megamorphic store site",
        src: "function st(a, v) { a[0] = v; return a[0]; } function sst(a, v) { 'use strict'; a[0] = v; return a[0]; }\n\
              var m = []; for (var j = 0; j < 8; j++) { var x = j % 2 ? [j + 0.5, j] : [j, j]; x['k' + j] = j; m.push(x); }\n\
              for (var r = 0; r < 4; r++) for (var j = 0; j < 8; j++) { st(m[j], r); sst(m[j], r); }\n\
              var g = Object.freeze([4, 5]), h = Object.freeze([4.5, 5]), q = Object.seal(['a', 'b']);\n\
              print(st(g, 1), st(h, 2), st(q, 3), sst(q, 4), g.join(), h.join(), q.join());\n\
              try { sst(g, 1); } catch (e) { print(e.name); } try { sst(h, 1); } catch (e) { print(e.name); }\n\
              print(m.map(function (a) { return a[0]; }).join());",
        spec: Some(
            "function st(a, v) { a[String(0)] = v; return a[String(0)]; } function sst(a, v) { 'use strict'; a[String(0)] = v; return a[String(0)]; }\n\
             var m = []; for (var j = 0; j < 8; j++) { var x = j % 2 ? [j + 0.5, j] : [j, j]; x['k' + j] = j; m.push(x); }\n\
             for (var r = 0; r < 4; r++) for (var j = 0; j < 8; j++) { st(m[j], r); sst(m[j], r); }\n\
             var g = Object.freeze([4, 5]), h = Object.freeze([4.5, 5]), q = Object.seal(['a', 'b']);\n\
             print(st(g, 1), st(h, 2), st(q, 3), sst(q, 4), g.join(), h.join(), q.join());\n\
             try { sst(g, 1); } catch (e) { print(e.name); } try { sst(h, 1); } catch (e) { print(e.name); }\n\
             print(m.map(function (a) { return a[0]; }).join());",
        ),
    },
    Case {
        path: "define-own",
        name: "a literal or defineProperty",
        src: "var o = { a: 1, b: 2 }; o.c = 3;\n\
              print(JSON.stringify(Object.getOwnPropertyDescriptors(o)), Object.keys(o).join());",
        spec: Some(
            "var o = {}; var d = { writable: true, enumerable: true, configurable: true };\n\
             Object.defineProperty(o, 'a', Object.assign({ value: 1 }, d)); Object.defineProperty(o, 'b', Object.assign({ value: 2 }, d));\n\
             Object.defineProperty(o, 'c', Object.assign({ value: 3 }, d));\n\
             print(JSON.stringify(Object.getOwnPropertyDescriptors(o)), Object.keys(o).join());",
        ),
    },
    Case {
        path: "iter-array",
        name: "spread and for-of of an Array",
        src: "var a = [1, , 3]; var out = []; for (var v of a) out.push(v);\n\
              print([...a].length, out.join(), Array.from(a).join(), [...[]].length);",
        spec: Some(
            "var a = [1, , 3]; a[Symbol.iterator] = function () { return Array.prototype.values.call(this); };\n\
             var out = []; for (var v of a) out.push(v);\n\
             print([...a].length, out.join(), Array.from(a).join(), [...[]].length);",
        ),
    },
    Case {
        path: "iter-string",
        name: "spread of a string",
        src: "var s = 'a\\u{1F600}b\\uD800c'; print([...s].length, [...s].map(function (c) { return c.length; }).join());",
        spec: Some(
            "var s = new String('a\\u{1F600}b\\uD800c'); print([...s].length, [...s].map(function (c) { return c.length; }).join());",
        ),
    },
    Case {
        path: "iter-typed-array",
        name: "spread of each element type",
        src: "var TA = Object.getPrototypeOf(Int8Array.prototype);\n\
              function own(t) { return t; }\n\
              var T = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float16Array, Float32Array, Float64Array];\n\
              for (var i = 0; i < T.length; i++) { var a = [...own(new T[i]([1.5, -2, 300, NaN, -0]))]; print(T[i].name, a.length, a.join(), 1 / a[4]); }\n\
              var b = [own(new BigInt64Array([1n, -2n, 2n ** 63n])), own(new BigUint64Array([1n, -2n]))];\n\
              for (var j = 0; j < b.length; j++) print([...b[j]].join(), typeof [...b[j]][0]);\n\
              print([...own(new Int8Array(0))].length, Math.max(...own(new Uint8Array([3, 9, 4]))), Array.from(own(new Int16Array([7, 8]))).join());",
        spec: Some(
            "var TA = Object.getPrototypeOf(Int8Array.prototype);\n\
             function own(t) { var p = Object.getPrototypeOf(t); t[Symbol.iterator] = function () { return p[Symbol.iterator].call(this); }; return t; }\n\
             var T = [Int8Array, Uint8Array, Uint8ClampedArray, Int16Array, Uint16Array, Int32Array, Uint32Array, Float16Array, Float32Array, Float64Array];\n\
             for (var i = 0; i < T.length; i++) { var a = [...own(new T[i]([1.5, -2, 300, NaN, -0]))]; print(T[i].name, a.length, a.join(), 1 / a[4]); }\n\
             var b = [own(new BigInt64Array([1n, -2n, 2n ** 63n])), own(new BigUint64Array([1n, -2n]))];\n\
             for (var j = 0; j < b.length; j++) print([...b[j]].join(), typeof [...b[j]][0]);\n\
             print([...own(new Int8Array(0))].length, Math.max(...own(new Uint8Array([3, 9, 4]))), Array.from(own(new Int16Array([7, 8]))).join());",
        ),
    },
    Case {
        path: "iter-typed-array",
        name: "a length-tracking, out-of-bounds, growable or subclass view",
        src: "var TA = Object.getPrototypeOf(Int8Array.prototype);\n\
              function own(t) { return t; }\n\
              var rab = new ArrayBuffer(4, { maxByteLength: 8 }), lt = own(new Uint8Array(rab)); lt.set([1, 2, 3, 4]);\n\
              var fx = own(new Uint8Array(rab, 1, 2)); print([...lt].join(), [...fx].join());\n\
              rab.resize(8); print([...lt].join(), [...fx].join());\n\
              rab.resize(2); print([...lt].join());\n\
              try { [...fx]; } catch (e) { print(e.name, e.message); }\n\
              var off = own(new Uint16Array(rab, 2)); rab.resize(0);\n\
              try { print([...off].length); } catch (e) { print(e.name, e.message); }\n\
              var gsab = new SharedArrayBuffer(2, { maxByteLength: 4 }), g = own(new Int8Array(gsab)); gsab.grow(4); print([...g].join());\n\
              class X extends Int16Array {} var x = own(new X([7, 8])); print([...x].join(), Object.getPrototypeOf([...x]) === Array.prototype);",
        spec: Some(
            "var TA = Object.getPrototypeOf(Int8Array.prototype);\n\
             function own(t) { var p = Object.getPrototypeOf(t); t[Symbol.iterator] = function () { return p[Symbol.iterator].call(this); }; return t; }\n\
             var rab = new ArrayBuffer(4, { maxByteLength: 8 }), lt = own(new Uint8Array(rab)); lt.set([1, 2, 3, 4]);\n\
             var fx = own(new Uint8Array(rab, 1, 2)); print([...lt].join(), [...fx].join());\n\
             rab.resize(8); print([...lt].join(), [...fx].join());\n\
             rab.resize(2); print([...lt].join());\n\
             try { [...fx]; } catch (e) { print(e.name, e.message); }\n\
             var off = own(new Uint16Array(rab, 2)); rab.resize(0);\n\
             try { print([...off].length); } catch (e) { print(e.name, e.message); }\n\
             var gsab = new SharedArrayBuffer(2, { maxByteLength: 4 }), g = own(new Int8Array(gsab)); gsab.grow(4); print([...g].join());\n\
             class X extends Int16Array {} var x = own(new X([7, 8])); print([...x].join(), Object.getPrototypeOf([...x]) === Array.prototype);",
        ),
    },
    Case {
        path: "iter-typed-array",
        name: "a patched values, next or @@iterator",
        src: "var TA = Object.getPrototypeOf(Int8Array.prototype);\n\
              function own(t) { return t; }\n\
              var t = own(new Int8Array([1, 2, 3])), v = TA.values;\n\
              TA.values = function () { return [9][Symbol.iterator](); }; print([...t].join());\n\
              TA.values = v;\n\
              var AIP = Object.getPrototypeOf([][Symbol.iterator]()), n = AIP.next;\n\
              AIP.next = function () { var r = n.call(this); if (!r.done) r.value = r.value * 10; return r; }; print([...t].join());\n\
              AIP.next = n;\n\
              TA[Symbol.iterator] = function* () { yield 5; }; print([...t].join());\n\
              TA[Symbol.iterator] = v; Int8Array.prototype[Symbol.iterator] = function* () { yield 6; }; print([...t].join(), [...own(new Uint8Array([4]))].join());\n\
              delete Int8Array.prototype[Symbol.iterator]; print([...t].join());",
        spec: Some(
            "var TA = Object.getPrototypeOf(Int8Array.prototype);\n\
             function own(t) { var p = Object.getPrototypeOf(t); t[Symbol.iterator] = function () { return p[Symbol.iterator].call(this); }; return t; }\n\
             var t = own(new Int8Array([1, 2, 3])), v = TA.values;\n\
             TA.values = function () { return [9][Symbol.iterator](); }; print([...t].join());\n\
             TA.values = v;\n\
             var AIP = Object.getPrototypeOf([][Symbol.iterator]()), n = AIP.next;\n\
             AIP.next = function () { var r = n.call(this); if (!r.done) r.value = r.value * 10; return r; }; print([...t].join());\n\
             AIP.next = n;\n\
             TA[Symbol.iterator] = function* () { yield 5; }; print([...t].join());\n\
             TA[Symbol.iterator] = v; Int8Array.prototype[Symbol.iterator] = function* () { yield 6; }; print([...t].join(), [...own(new Uint8Array([4]))].join());\n\
             delete Int8Array.prototype[Symbol.iterator]; print([...t].join());",
        ),
    },
    Case {
        path: "array-tostring",
        name: "the builtin join or a wrapper",
        src: "print([1, [2, 3], null, undefined].toString(), String([4, 5]));",
        spec: Some(
            "var a = [1, [2, 3], null, undefined]; a.join = function () { return Array.prototype.join.call(this); };\n\
             var b = [4, 5]; b.join = function () { return Array.prototype.join.call(this); };\n\
             print(a.toString(), String(b));",
        ),
    },
    Case {
        path: "instanceof",
        name: "the builtin @@hasInstance or a wrapper",
        src: "function F() {} var o = new F();\n\
              print(o instanceof F, o instanceof Object, 1 instanceof F, F instanceof Function);",
        spec: Some(
            "var h = Function.prototype[Symbol.hasInstance];\n\
             function F() {} var o = new F();\n\
             Object.defineProperty(F, Symbol.hasInstance, { value: function (v) { return h.call(this, v); } });\n\
             print(o instanceof F, h.call(Object, o), 1 instanceof F, h.call(Function, F));",
        ),
    },
    Case {
        path: "regexp-exec",
        name: "the builtin exec or a wrapper",
        src: "var r = /(a)(b)?/g; var m = r.exec('xab'); print(m.index, m.join(), r.lastIndex);\n\
              print('aXa'.replace(/a/g, 'b'), /a/.test('ba'), 'aba'.match(/a/g).join(), 'xa'.search(/a/));",
        spec: Some(
            "var e = RegExp.prototype.exec; function w(rx) { rx.exec = function (s) { return e.call(this, s); }; return rx; }\n\
             var r = w(/(a)(b)?/g); var m = r.exec('xab'); print(m.index, m.join(), r.lastIndex);\n\
             print('aXa'.replace(w(/a/g), 'b'), w(/a/).test('ba'), 'aba'.match(w(/a/g)).join(), 'xa'.search(w(/a/)));",
        ),
    },
    Case {
        path: "regexp-split",
        name: "one search per piece or a sticky exec per position",
        src: "print('a,b,,c'.split(/,/).join('|'), 'abc'.split(/(b)/).join('|'), 'a1b2'.split(/\\d/, 1).join('|'), ''.split(/x/).length);",
        spec: Some(
            "var e = RegExp.prototype.exec; RegExp.prototype.exec = function (s) { return e.call(this, s); };\n\
             print('a,b,,c'.split(/,/).join('|'), 'abc'.split(/(b)/).join('|'), 'a1b2'.split(/\\d/, 1).join('|'), ''.split(/x/).length);",
        ),
    },
    Case {
        path: "regexp-flags",
        name: "the flags text from the record or the getters",
        src: "var r = /a/gimsuy; print(r.flags, 'aAa'.replace(/a/gi, 'x'), 'aa'.match(/a/g).length);",
        spec: Some(
            "var r = /a/gimsuy; r.own = 1; var s = /a/gi; s.own = 1; var t = /a/g; t.own = 1;\n\
             print(r.flags, 'aAa'.replace(s, 'x'), 'aa'.match(t).length);",
        ),
    },
    Case {
        path: "regexp-subject",
        name: "S read by range or copied whole (GetSubstitution)",
        src: "print('abcabc'.replace(/b/g, function (m) { return '[' + m + ']'; }),\n\
               'abcabc'.replace(/b/g, function (m, i, s) { return '[' + s.slice(0, i) + '|' + s.slice(i + 1) + ']'; }));",
        spec: Some("print('abcabc'.replace(/b/g, '[$&]'), 'abcabc'.replace(/b/g, \"[$`|$']\"));"),
    },
    Case {
        path: "json-string",
        name: "no escape or an escape",
        src: "var v = JSON.parse('{\"ab\":\"cd\",\"e\":[\"f\",\"\"]}'); print(v.ab, v.e.join('|'), JSON.parse('\"xyz\"'));",
        spec: Some(
            "var v = JSON.parse('{\"a\\\\u0062\":\"c\\\\u0064\",\"e\":[\"\\\\u0066\",\"\"]}'); print(v.ab, v.e.join('|'), JSON.parse('\"x\\\\u0079z\"'));",
        ),
    },
    Case {
        path: "nested-literal",
        name: "flat nested arrays or computed ones",
        src: "function f(t) { return { a: [1, 2.5, , 's'], b: t, c: [7, 8] }; }\n\
              var p = f(0), o; for (var i = 1; i < 20; i++) { o = f(i); o.c[0] += i; }\n\
              print(JSON.stringify(o), o.a === p.a, 2 in o.a, o.c[0] + p.c[0], Object.keys(o).join());",
        spec: Some(
            "function f(t) { var one = 1; return { a: [one, 2.5, , 's'], b: t, c: [one * 7, 8] }; }\n\
             var p = f(0), o; for (var i = 1; i < 20; i++) { o = f(i); o.c[0] += i; }\n\
             print(JSON.stringify(o), o.a === p.a, 2 in o.a, o.c[0] + p.c[0], Object.keys(o).join());",
        ),
    },
    // ---- the T0 forward (M7-P4 LEVER-3: `call::forward_frame` in the T0 call fast path;
    // each loop runs past the feedback threshold, so both the T0 form and the cold path run) ----
    Case {
        path: "forward-apply",
        name: "the T0 forward: unmapped arguments in a loop",
        src: "function u(a, b) { 'use strict'; return show.apply(this, arguments); }\n\
              function w() { 'use strict'; return show.apply(undefined, arguments); }\n\
              function st() { 'use strict'; return [this === undefined ? 'u' : typeof this, arguments.length].join(); }\n\
              function s5() { 'use strict'; return st.apply(5, arguments); }\n\
              var o = { u: u }, r = [];\n\
              for (var i = 0; i < 300; i++) r.push(o.u(i, 2, 3), u(), w(i), s5(i, i), st.apply(undefined, [i]));\n\
              print(r.length, r.slice(0, 5).join(' / '), r.slice(-5).join(' / '));",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "the T0 forward: packed Arrays in a loop",
        src: "var a0 = [], a1 = ['x'], a3 = [1, 'two', {}], d = [1.5, 2.5], big = [], r = [];\n\
              for (var j = 0; j < 40; j++) big.push(j);\n\
              function st() { 'use strict'; return [typeof this, arguments.length, arguments[2]].join(); }\n\
              for (var i = 0; i < 300; i++) {\n\
                r.push(show.apply(null, a0), show.apply(a1, a1), show.apply(1, a3), show.apply('s', d), show.apply(null, big), st.apply(1, a3));\n\
                if (i == 150) { a3.length = 2; a1.push('y'); d[5] = 1; big[2] = 0.5; }\n\
                if (i == 200) { delete a1[0]; Array.prototype[0] = 'P'; }\n\
              }\n\
              delete Array.prototype[0];\n\
              print(r.length, r.slice(0, 6).join(' / '), r.slice(-6).join(' / '));",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "the T0 forward: a mapped object and a changed list",
        src: "function m(a, b) { return show.apply(this, arguments); }\n\
              function u(a, b) { 'use strict'; arguments[0] = 'U'; if (a === 3) arguments.length = 1; return show.apply(this, arguments); }\n\
              function x() { 'use strict'; arguments[5] = 'far'; return show.apply(null, arguments); }\n\
              function y() { 'use strict'; delete arguments[0]; return show.apply(null, arguments); }\n\
              var r = [];\n\
              for (var i = 0; i < 200; i++) r.push(m(i, 1), u(i, 2), u(3, 4), x(1), y(1, 2));\n\
              print(r.length, r.slice(0, 5).join(' / '), r.slice(-5).join(' / '));",
        spec: None,
    },
    Case {
        path: "forward-call",
        name: "the T0 forward: call in a loop",
        src: "function st() { 'use strict'; return [this === undefined ? 'u' : typeof this, arguments.length, Array.prototype.join.call(arguments)].join(':'); }\n\
              function two(a, b) { return a + b; }\n\
              var o = { m: show }, r = [];\n\
              for (var i = 0; i < 300; i++) r.push(show.call(), show.call(o), show.call(null, i), show.call(o, 1, 2),\n\
                show.call(o, 1, 2, 3, 4, 5), st.call(i, 'a'), st.call(undefined), two.call(null, i), two.call(null, i, 1, 2));\n\
              print(r.length, r.slice(0, 9).join(' / '), r.slice(-9).join(' / '));",
        spec: None,
    },
    Case {
        path: "forward-apply",
        name: "the T0 forward: a stack overflow of apply and call",
        src: "function deep(n) { return deep.apply(null, [n + 1]); }\n\
              function deepc(n) { return deepc.call(null, n + 1); }\n\
              function deepa() { 'use strict'; return deepa.apply(null, arguments); }\n\
              try { deep(0); } catch (e) { print(e.name, e.message); }\n\
              try { deepc(0); } catch (e) { print(e.name, e.message); }\n\
              try { deepa(1, 2); } catch (e) { print(e.name, e.message); }\n\
              print(show.apply(null, [1, 2]), show.call(null, 3));",
        spec: None,
    },
    // M7-P4 LEVER-2 (TSPASS2): the IC hit of a prefixed site. `f` loads 300 other names
    // first, so the name constant of `o.x` needs a `Wide` operand, and its loop body is longer
    // than 255 bytes (`Wide` JumpIfFalse, JumpIfToBooleanFalse and JumpLoop): the `Wide` fast
    // body (aarch64) or cold block (x86-64, `tails::wide`) runs them. Mono, falsy, a string
    // ToBoolean (cold), a getter (cold), 8 shapes (megamorphic), a prototype load and its change.
    Case {
        path: "ic-named",
        name: "a prefixed (Wide) IC hit or Reflect.get",
        src: "function f(o, n) {\n\
              o.a0; o.a1; o.a2; o.a3; o.a4; o.a5; o.a6; o.a7; o.a8; o.a9;\n\
              o.a10; o.a11; o.a12; o.a13; o.a14; o.a15; o.a16; o.a17; o.a18; o.a19;\n\
              o.a20; o.a21; o.a22; o.a23; o.a24; o.a25; o.a26; o.a27; o.a28; o.a29;\n\
              o.a30; o.a31; o.a32; o.a33; o.a34; o.a35; o.a36; o.a37; o.a38; o.a39;\n\
              o.a40; o.a41; o.a42; o.a43; o.a44; o.a45; o.a46; o.a47; o.a48; o.a49;\n\
              o.a50; o.a51; o.a52; o.a53; o.a54; o.a55; o.a56; o.a57; o.a58; o.a59;\n\
              o.a60; o.a61; o.a62; o.a63; o.a64; o.a65; o.a66; o.a67; o.a68; o.a69;\n\
              o.a70; o.a71; o.a72; o.a73; o.a74; o.a75; o.a76; o.a77; o.a78; o.a79;\n\
              o.a80; o.a81; o.a82; o.a83; o.a84; o.a85; o.a86; o.a87; o.a88; o.a89;\n\
              o.a90; o.a91; o.a92; o.a93; o.a94; o.a95; o.a96; o.a97; o.a98; o.a99;\n\
              o.a100; o.a101; o.a102; o.a103; o.a104; o.a105; o.a106; o.a107; o.a108; o.a109;\n\
              o.a110; o.a111; o.a112; o.a113; o.a114; o.a115; o.a116; o.a117; o.a118; o.a119;\n\
              o.a120; o.a121; o.a122; o.a123; o.a124; o.a125; o.a126; o.a127; o.a128; o.a129;\n\
              o.a130; o.a131; o.a132; o.a133; o.a134; o.a135; o.a136; o.a137; o.a138; o.a139;\n\
              o.a140; o.a141; o.a142; o.a143; o.a144; o.a145; o.a146; o.a147; o.a148; o.a149;\n\
              o.a150; o.a151; o.a152; o.a153; o.a154; o.a155; o.a156; o.a157; o.a158; o.a159;\n\
              o.a160; o.a161; o.a162; o.a163; o.a164; o.a165; o.a166; o.a167; o.a168; o.a169;\n\
              o.a170; o.a171; o.a172; o.a173; o.a174; o.a175; o.a176; o.a177; o.a178; o.a179;\n\
              o.a180; o.a181; o.a182; o.a183; o.a184; o.a185; o.a186; o.a187; o.a188; o.a189;\n\
              o.a190; o.a191; o.a192; o.a193; o.a194; o.a195; o.a196; o.a197; o.a198; o.a199;\n\
              o.a200; o.a201; o.a202; o.a203; o.a204; o.a205; o.a206; o.a207; o.a208; o.a209;\n\
              o.a210; o.a211; o.a212; o.a213; o.a214; o.a215; o.a216; o.a217; o.a218; o.a219;\n\
              o.a220; o.a221; o.a222; o.a223; o.a224; o.a225; o.a226; o.a227; o.a228; o.a229;\n\
              o.a230; o.a231; o.a232; o.a233; o.a234; o.a235; o.a236; o.a237; o.a238; o.a239;\n\
              o.a240; o.a241; o.a242; o.a243; o.a244; o.a245; o.a246; o.a247; o.a248; o.a249;\n\
              o.a250; o.a251; o.a252; o.a253; o.a254; o.a255; o.a256; o.a257; o.a258; o.a259;\n\
              o.a260; o.a261; o.a262; o.a263; o.a264; o.a265; o.a266; o.a267; o.a268; o.a269;\n\
              o.a270; o.a271; o.a272; o.a273; o.a274; o.a275; o.a276; o.a277; o.a278; o.a279;\n\
              o.a280; o.a281; o.a282; o.a283; o.a284; o.a285; o.a286; o.a287; o.a288; o.a289;\n\
              o.a290; o.a291; o.a292; o.a293; o.a294; o.a295; o.a296; o.a297; o.a298; o.a299;\n\
              var s = 0;\n\
              for (var i = 0; i < n; i++) {\n\
              var t = o.x;\n\
              if (t) {\n\
              s += t;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
              }\n\
              }\n\
              return s;\n\
              }\n\
              var r = [f({ x: 2 }, 50), f({ x: 0 }, 5), f({ x: 'ab' }, 3)];\n\
              var g = { get x() { return 7; } }; r.push(f(g, 4));\n\
              for (var j = 0; j < 8; j++) { var o = {}; o['p' + j] = j; o.x = j + 1; r.push(f(o, 3)); }\n\
              var P = { x: 100 }; var c = Object.create(P); r.push(f(c, 2)); P.x = 5; r.push(f(c, 2));\n\
              print(r.join(' '));",
        spec: Some(
            "function f(o, n) {\n\
             o.a0; o.a1; o.a2; o.a3; o.a4; o.a5; o.a6; o.a7; o.a8; o.a9;\n\
             o.a10; o.a11; o.a12; o.a13; o.a14; o.a15; o.a16; o.a17; o.a18; o.a19;\n\
             o.a20; o.a21; o.a22; o.a23; o.a24; o.a25; o.a26; o.a27; o.a28; o.a29;\n\
             o.a30; o.a31; o.a32; o.a33; o.a34; o.a35; o.a36; o.a37; o.a38; o.a39;\n\
             o.a40; o.a41; o.a42; o.a43; o.a44; o.a45; o.a46; o.a47; o.a48; o.a49;\n\
             o.a50; o.a51; o.a52; o.a53; o.a54; o.a55; o.a56; o.a57; o.a58; o.a59;\n\
             o.a60; o.a61; o.a62; o.a63; o.a64; o.a65; o.a66; o.a67; o.a68; o.a69;\n\
             o.a70; o.a71; o.a72; o.a73; o.a74; o.a75; o.a76; o.a77; o.a78; o.a79;\n\
             o.a80; o.a81; o.a82; o.a83; o.a84; o.a85; o.a86; o.a87; o.a88; o.a89;\n\
             o.a90; o.a91; o.a92; o.a93; o.a94; o.a95; o.a96; o.a97; o.a98; o.a99;\n\
             o.a100; o.a101; o.a102; o.a103; o.a104; o.a105; o.a106; o.a107; o.a108; o.a109;\n\
             o.a110; o.a111; o.a112; o.a113; o.a114; o.a115; o.a116; o.a117; o.a118; o.a119;\n\
             o.a120; o.a121; o.a122; o.a123; o.a124; o.a125; o.a126; o.a127; o.a128; o.a129;\n\
             o.a130; o.a131; o.a132; o.a133; o.a134; o.a135; o.a136; o.a137; o.a138; o.a139;\n\
             o.a140; o.a141; o.a142; o.a143; o.a144; o.a145; o.a146; o.a147; o.a148; o.a149;\n\
             o.a150; o.a151; o.a152; o.a153; o.a154; o.a155; o.a156; o.a157; o.a158; o.a159;\n\
             o.a160; o.a161; o.a162; o.a163; o.a164; o.a165; o.a166; o.a167; o.a168; o.a169;\n\
             o.a170; o.a171; o.a172; o.a173; o.a174; o.a175; o.a176; o.a177; o.a178; o.a179;\n\
             o.a180; o.a181; o.a182; o.a183; o.a184; o.a185; o.a186; o.a187; o.a188; o.a189;\n\
             o.a190; o.a191; o.a192; o.a193; o.a194; o.a195; o.a196; o.a197; o.a198; o.a199;\n\
             o.a200; o.a201; o.a202; o.a203; o.a204; o.a205; o.a206; o.a207; o.a208; o.a209;\n\
             o.a210; o.a211; o.a212; o.a213; o.a214; o.a215; o.a216; o.a217; o.a218; o.a219;\n\
             o.a220; o.a221; o.a222; o.a223; o.a224; o.a225; o.a226; o.a227; o.a228; o.a229;\n\
             o.a230; o.a231; o.a232; o.a233; o.a234; o.a235; o.a236; o.a237; o.a238; o.a239;\n\
             o.a240; o.a241; o.a242; o.a243; o.a244; o.a245; o.a246; o.a247; o.a248; o.a249;\n\
             o.a250; o.a251; o.a252; o.a253; o.a254; o.a255; o.a256; o.a257; o.a258; o.a259;\n\
             o.a260; o.a261; o.a262; o.a263; o.a264; o.a265; o.a266; o.a267; o.a268; o.a269;\n\
             o.a270; o.a271; o.a272; o.a273; o.a274; o.a275; o.a276; o.a277; o.a278; o.a279;\n\
             o.a280; o.a281; o.a282; o.a283; o.a284; o.a285; o.a286; o.a287; o.a288; o.a289;\n\
             o.a290; o.a291; o.a292; o.a293; o.a294; o.a295; o.a296; o.a297; o.a298; o.a299;\n\
             var s = 0;\n\
             for (var i = 0; i < n; i++) {\n\
             var t = Reflect.get(o, 'x');\n\
             if (t) {\n\
             s += t;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0; i |= 0;\n\
             }\n\
             }\n\
             return s;\n\
             }\n\
             var r = [f({ x: 2 }, 50), f({ x: 0 }, 5), f({ x: 'ab' }, 3)];\n\
             var g = { get x() { return 7; } }; r.push(f(g, 4));\n\
             for (var j = 0; j < 8; j++) { var o = {}; o['p' + j] = j; o.x = j + 1; r.push(f(o, 3)); }\n\
             var P = { x: 100 }; var c = Object.create(P); r.push(f(c, 2)); P.x = 5; r.push(f(c, 2));\n\
             print(r.join(' '));",
        ),
    },
    // M9-P1 X86-WIDE-FAST: forward jumps of `interp/ops.rs` `prefix_set` at `Wide` scale (each
    // over 64 `i |= 0`): `||` (JumpIfToBooleanTrue), `&&` and `if` (JumpIfToBooleanFalse), `??`
    // and `?.` (JumpIfUndefinedOrNull), a default parameter (JumpIfNotUndefined); aarch64 runs
    // them in the `Wide` fast body, x86-64 in its cold block (`tails::wide`). The spec form passes
    // strings: no fast ToBoolean case, so the cold body runs after the fast body.
    Case {
        path: "t0-operators",
        name: "prefixed (Wide) forward jumps: ToBoolean, nullish, a default parameter",
        src: "function g(a, b, c, k, d = (k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
              k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
              k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
              k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
              k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
              k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
              k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
              k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, 'D')) {\n\
              var i = 0;\n\
              var x = (a || (i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, 0)) ? 'T' : 'F';\n\
              var y = (b && (i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, 1)) ? 'T' : 'F';\n\
              if (a) { i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0; y += 'i'; }\n\
              var z = c ?? (i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, 'N');\n\
              var w = c?.p ?? (i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, 'Q');\n\
              return [x, y, z, w, d, i, k].join(' ');\n\
              }\n\
              print(g(1, 0, null, 0), g(0, 1, 5, 0, 'e'), g(1, 1, undefined, 0), g(0, 0, { p: 'P' }, 0));",
        spec: Some(
            "function g(a, b, c, k, d = (k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
             k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
             k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
             k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
             k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
             k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
             k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0,\n\
             k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, k |= 0, 'D')) {\n\
             var i = 0;\n\
             var x = (a || (i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, 0)) ? 'T' : 'F';\n\
             var y = (b && (i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, 1)) ? 'T' : 'F';\n\
             if (a) { i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0; y += 'i'; }\n\
             var z = c ?? (i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, 'N');\n\
             var w = c?.p ?? (i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, 'Q');\n\
             return [x, y, z, w, d, i, k].join(' ');\n\
             }\n\
             print(g('1', '', null, 0), g('', '1', 5, 0, 'e'), g('1', '1', undefined, 0), g('', '', { p: 'P' }, 0));",
        ),
    },
    // SET-16 car 2 TO-BOOL' (T'): the cell test of `interp/ops.rs` `fast_truthy`, the fast body
    // of the 4 ToBoolean opcodes (a symbol or an object is true with no call), on every value kind,
    // in `?:`, `!`, `&&`, `||` and an `if` whose jump is `Wide` (over 64 `i |= 0`). The spec form
    // tests `Boolean(v)` (the builtin: `to_boolean`).
    Case {
        path: "t0-operators",
        name: "ToBoolean of every value kind: the cell test and the Wide jump",
        src: "var big = 'abcdefghijklmnopqrstuvwxyz0123456789';\n\
              var vals = [undefined, null, true, false, 0, 1, -1, 2147483647, -2147483648,\n\
              0.5, -1.5, 0.5 - 0.5, -0, NaN, Infinity, -Infinity, 5e-324, 1e300,\n\
              '', 'a', big + big.length, big.slice(3), 0n, 1n, -1n, 2n ** 64n,\n\
              Symbol(), Symbol('d'), Symbol.iterator, Symbol.for('r'),\n\
              {}, function () {}, [], new Error('e'), [][Symbol.iterator](), new Boolean(false),\n\
              new Number(0), new String(''), Object(Symbol()), Object(0n), function () {}.bind(null),\n\
              (function* () {})(), Promise.resolve(0), new Map(), new Set(),\n\
              (function () { return arguments; })(), new Proxy({}, {}), new Proxy(function () {}, {}),\n\
              new Uint8Array(2), new BigInt64Array(1), new Float64Array(1), new ArrayBuffer(4),\n\
              new Date(0), /a/, Object.create(null), new (class A {})()];\n\
              function t(v) {\n\
              var i = 0, r = '';\n\
              r += v ? 1 : 0; r += !v ? 1 : 0;\n\
              r += (v && 1) === 1 ? 1 : 0; r += (v || 'F') !== 'F' ? 1 : 0;\n\
              if (v) { i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
              i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0;\n\
              r += 'i'; }\n\
              return r;\n\
              }\n\
              var out = [];\n\
              for (var k = 0; k < vals.length; k++) out.push(t(vals[k]));\n\
              print(out.length, out.join(' '));",
        spec: Some(
            "var big = 'abcdefghijklmnopqrstuvwxyz0123456789';\n\
             var vals = [undefined, null, true, false, 0, 1, -1, 2147483647, -2147483648,\n\
             0.5, -1.5, 0.5 - 0.5, -0, NaN, Infinity, -Infinity, 5e-324, 1e300,\n\
             '', 'a', big + big.length, big.slice(3), 0n, 1n, -1n, 2n ** 64n,\n\
             Symbol(), Symbol('d'), Symbol.iterator, Symbol.for('r'),\n\
             {}, function () {}, [], new Error('e'), [][Symbol.iterator](), new Boolean(false),\n\
             new Number(0), new String(''), Object(Symbol()), Object(0n), function () {}.bind(null),\n\
             (function* () {})(), Promise.resolve(0), new Map(), new Set(),\n\
             (function () { return arguments; })(), new Proxy({}, {}), new Proxy(function () {}, {}),\n\
             new Uint8Array(2), new BigInt64Array(1), new Float64Array(1), new ArrayBuffer(4),\n\
             new Date(0), /a/, Object.create(null), new (class A {})()];\n\
             function t(v) {\n\
             var i = 0, r = ''; var b = Boolean(v);\n\
             r += b ? 1 : 0; r += !b ? 1 : 0;\n\
             r += (b && 1) === 1 ? 1 : 0; r += (b || 'F') !== 'F' ? 1 : 0;\n\
             if (b) { i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0,\n\
             i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0, i |= 0;\n\
             r += 'i'; }\n\
             return r;\n\
             }\n\
             var out = [];\n\
             for (var k = 0; k < vals.length; k++) out.push(t(vals[k]));\n\
             print(out.length, out.join(' '));",
        ),
    },
    // M7-P5 LEVER-4 (ICWIDE): `keyed_ic::fast_set` stores a missing element of an Array in
    // place (`grow_in_place`): at or past `length` and into a hole, inside the capacity, with
    // no kind transition, on an extensible array that is not a prototype, while no object on
    // the chain has an index key. The spec form names each index by a string key (cold).
    Case {
        path: "keyed-access",
        name: "a store at or past the length or into a hole of an Array, in place",
        src: "function put(a, i, v) { a[i] = v; return a.length; }\n\
              var p = [], d = [0.5], o = ['x'], h = new Array(6), r = [];\n\
              for (var i = 0; i < 20; i++) { put(p, p.length, i); put(d, d.length, i + 0.25); put(o, o.length, {k: i}); }\n\
              for (var i = 5; i >= 0; i -= 2) r.push(put(h, i, i * 3));\n\
              for (var i = 0; i < 6; i += 2) r.push(put(h, i, -i));\n\
              r.push(put(p, 25, 1), put(p, 21, 2), put(p, 20, 3), put(d, d.length, NaN), put(d, d.length, 7), put(d, d.length, 'z'));\n\
              var q = [1, 2, 3]; q.length = 1; r.push(put(q, 1, 9), put(q, 2, 8.5), put(q, 3, 'w'));\n\
              var e = []; e.length = 3; r.push(put(e, 0, 1), put(e, 3, 4));\n\
              print(r.join(), p.join(), d.join(), o.map(function (x) { return typeof x === 'object' ? x.k : x; }).join(), h.join(), q.join(), e.join());\n\
              print(20 in p, 22 in p, 24 in p, 5 in h, Object.keys(h).join(), Object.keys(e).join(), String(d[21]));",
        spec: Some(
            "function put(a, i, v) { a[String(i)] = v; return a.length; }\n\
             var p = [], d = [0.5], o = ['x'], h = new Array(6), r = [];\n\
             for (var i = 0; i < 20; i++) { put(p, p.length, i); put(d, d.length, i + 0.25); put(o, o.length, {k: i}); }\n\
             for (var i = 5; i >= 0; i -= 2) r.push(put(h, i, i * 3));\n\
             for (var i = 0; i < 6; i += 2) r.push(put(h, i, -i));\n\
             r.push(put(p, 25, 1), put(p, 21, 2), put(p, 20, 3), put(d, d.length, NaN), put(d, d.length, 7), put(d, d.length, 'z'));\n\
             var q = [1, 2, 3]; q.length = 1; r.push(put(q, 1, 9), put(q, 2, 8.5), put(q, 3, 'w'));\n\
             var e = []; e.length = 3; r.push(put(e, 0, 1), put(e, 3, 4));\n\
             print(r.join(), p.join(), d.join(), o.map(function (x) { return typeof x === 'object' ? x.k : x; }).join(), h.join(), q.join(), e.join());\n\
             print(20 in p, 22 in p, 24 in p, 5 in h, Object.keys(h).join(), Object.keys(e).join(), String(d[21]));",
        ),
    },
    Case {
        path: "keyed-access",
        name: "a store past the length of a non-extensible, sealed or frozen Array, or of an Array that is a prototype",
        src: "function put(a, i, v) { a[i] = v; return a.length; } function sput(a, i, v) { 'use strict'; a[i] = v; return a.length; }\n\
              var w = [1, 2]; for (var i = 0; i < 3; i++) put(w, w.length, i);\n\
              var n = Object.preventExtensions([1, 2]), s = Object.seal([1, 2]), f = Object.freeze([1, 2]), r = [];\n\
              r.push(put(n, 2, 3), put(s, 2, 3), put(f, 2, 3));\n\
              try { sput(n, 2, 3); } catch (x) { r.push(x.name); } try { sput(s, 2, 3); } catch (x) { r.push(x.name); }\n\
              var pa = [1, 2]; var c = Object.create(pa); r.push(put(pa, 2, 3), put(pa, 3, 4), c[2], c[3], c.length);\n\
              var t = [1, 2]; t.length = 4; Object.defineProperty(t, 'length', { writable: false }); r.push(put(t, 4, 5), put(t, 2, 6));\n\
              try { sput(t, 4, 5); } catch (x) { r.push(x.name); }\n\
              print(r.join(), w.join(), n.join(), s.join(), f.join(), pa.join(), t.join(), t.length, Object.isExtensible(n));",
        spec: Some(
            "function put(a, i, v) { a[String(i)] = v; return a.length; } function sput(a, i, v) { 'use strict'; a[String(i)] = v; return a.length; }\n\
             var w = [1, 2]; for (var i = 0; i < 3; i++) put(w, w.length, i);\n\
             var n = Object.preventExtensions([1, 2]), s = Object.seal([1, 2]), f = Object.freeze([1, 2]), r = [];\n\
             r.push(put(n, 2, 3), put(s, 2, 3), put(f, 2, 3));\n\
             try { sput(n, 2, 3); } catch (x) { r.push(x.name); } try { sput(s, 2, 3); } catch (x) { r.push(x.name); }\n\
             var pa = [1, 2]; var c = Object.create(pa); r.push(put(pa, 2, 3), put(pa, 3, 4), c[2], c[3], c.length);\n\
             var t = [1, 2]; t.length = 4; Object.defineProperty(t, 'length', { writable: false }); r.push(put(t, 4, 5), put(t, 2, 6));\n\
             try { sput(t, 4, 5); } catch (x) { r.push(x.name); }\n\
             print(r.join(), w.join(), n.join(), s.join(), f.join(), pa.join(), t.join(), t.length, Object.isExtensible(n));",
        ),
    },
    // An index key on a prototype (the static fuse "no-elements prototypes" pops): a setter or
    // a read-only element of Array.prototype or Object.prototype decides the store of a
    // missing element (§10.1.9.2), so it stays on the generic path.
    Case {
        path: "keyed-access",
        name: "a store past the length or into a hole with an index setter or a read-only index on the chain",
        src: "function put(a, i, v) { a[i] = v; return a.length; } function sput(a, i, v) { 'use strict'; a[i] = v; return a.length; }\n\
              var log = [], a = [0, 1], h = [0, , 2], b = [0];\n\
              for (var i = 0; i < 4; i++) put(b, b.length, i);\n\
              Object.defineProperty(Array.prototype, 2, { set: function (v) { log.push('set' + v); }, configurable: true });\n\
              Object.defineProperty(Object.prototype, 5, { value: 'ro', writable: false, configurable: true });\n\
              var r = [put(a, 2, 7), put(h, 1, 8), put(b, 5, 9), put(b, b.length, 10)];\n\
              try { sput([0, 1, 2, 3, 4], 5, 1); } catch (x) { r.push(x.name); }\n\
              delete Array.prototype[2]; delete Object.prototype[5];\n\
              r.push(put(a, 2, 11), put(a, a.length, 12));\n\
              print(r.join(), log.join(), a.join(), h.join(), b.join(), 2 in a, a.hasOwnProperty(2));",
        spec: Some(
            "function put(a, i, v) { a[String(i)] = v; return a.length; } function sput(a, i, v) { 'use strict'; a[String(i)] = v; return a.length; }\n\
             var log = [], a = [0, 1], h = [0, , 2], b = [0];\n\
             for (var i = 0; i < 4; i++) put(b, b.length, i);\n\
             Object.defineProperty(Array.prototype, 2, { set: function (v) { log.push('set' + v); }, configurable: true });\n\
             Object.defineProperty(Object.prototype, 5, { value: 'ro', writable: false, configurable: true });\n\
             var r = [put(a, 2, 7), put(h, 1, 8), put(b, 5, 9), put(b, b.length, 10)];\n\
             try { sput([0, 1, 2, 3, 4], 5, 1); } catch (x) { r.push(x.name); }\n\
             delete Array.prototype[2]; delete Object.prototype[5];\n\
             r.push(put(a, 2, 11), put(a, a.length, 12));\n\
             print(r.join(), log.join(), a.join(), h.join(), b.join(), 2 in a, a.hasOwnProperty(2));",
        ),
    },
    // ---- keyed-view (TypedArray TA-2 TA-KEYED; design §6.5) ----
    // The views come from the host functions of `run_hits` (no JS constructor before TA-2
    // TA-BUFFERS): `__ab(bytes, max)`, `__sab(bytes, max)`, `__ta(type, buffer, offset,
    // length)` (a Table 71 row; null prototype), `__detach(buffer)`, `__resize(buffer, n)`,
    // `__grow(sab, n)`. The spec form names each index by a string key (CanonicalNumericIndexString:
    // the cold exotic path). Each fast form was checked against node v26.13.0 with the real
    // constructors (the TA-KEYED evidence `fastdiff-node`).
    Case {
        path: "keyed-view",
        name: "an in-bounds load and store of each element type",
        src: VIEW_TYPES_FAST,
        spec: Some(VIEW_TYPES_SPEC),
    },
    Case {
        path: "keyed-view",
        name: "an out-of-bounds or negative index, sloppy and strict",
        src: "function ld(a, i) { return a[i]; } function st(a, i, v) { a[i] = v; } function sst(a, i, v) { 'use strict'; a[i] = v; }\n\
              function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
              var a = __ta(5, __ab(16), 0, 4), r = [];\n\
              for (var k = 0; k < 2; k++) for (var i = -2; i < 7; i++) { st(a, i, i * 10); sst(a, i, i * 10 + 1); r.push(sh(ld(a, i))); }\n\
              print(r.join());",
        spec: Some(
            "function ld(a, i) { return a[String(i)]; } function st(a, i, v) { a[String(i)] = v; } function sst(a, i, v) { 'use strict'; a[String(i)] = v; }\n\
             function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
             var a = __ta(5, __ab(16), 0, 4), r = [];\n\
             for (var k = 0; k < 2; k++) for (var i = -2; i < 7; i++) { st(a, i, i * 10); sst(a, i, i * 10 + 1); r.push(sh(ld(a, i))); }\n\
             print(r.join());",
        ),
    },
    Case {
        path: "keyed-view",
        name: "a detached view, and a store whose valueOf detaches",
        src: "function ld(a, i) { return a[i]; } function st(a, i, v) { a[i] = v; } function sst(a, i, v) { 'use strict'; a[i] = v; }\n\
              function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
              var b = __ab(16), a = __ta(5, b, 0, 4), f = __ta(0, b, 8, 8), r = [];\n\
              for (var k = 0; k < 2; k++) for (var i = 0; i < 4; i++) { st(a, i, i + 1); st(f, i, -i); r.push(ld(a, i), ld(f, i)); }\n\
              __detach(b);\n\
              for (var i = 0; i < 4; i++) { st(a, i, 9); sst(f, i, 9); r.push(sh(ld(a, i)), sh(ld(f, i))); }\n\
              var c = __ab(8), u = __ta(0, c, 0, 8), log = [];\n\
              for (var i = 0; i < 4; i++) st(u, i, i);\n\
              st(u, 1, { valueOf: function () { log.push('v'); __detach(c); return 5; } });\n\
              st(u, 9, { valueOf: function () { log.push('w'); return 1; } });\n\
              print(r.join(), log.join(), sh(ld(u, 0)), sh(ld(u, 1)));",
        spec: Some(
            "function ld(a, i) { return a[String(i)]; } function st(a, i, v) { a[String(i)] = v; } function sst(a, i, v) { 'use strict'; a[String(i)] = v; }\n\
             function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
             var b = __ab(16), a = __ta(5, b, 0, 4), f = __ta(0, b, 8, 8), r = [];\n\
             for (var k = 0; k < 2; k++) for (var i = 0; i < 4; i++) { st(a, i, i + 1); st(f, i, -i); r.push(ld(a, i), ld(f, i)); }\n\
             __detach(b);\n\
             for (var i = 0; i < 4; i++) { st(a, i, 9); sst(f, i, 9); r.push(sh(ld(a, i)), sh(ld(f, i))); }\n\
             var c = __ab(8), u = __ta(0, c, 0, 8), log = [];\n\
             for (var i = 0; i < 4; i++) st(u, i, i);\n\
             st(u, 1, { valueOf: function () { log.push('v'); __detach(c); return 5; } });\n\
             st(u, 9, { valueOf: function () { log.push('w'); return 1; } });\n\
             print(r.join(), log.join(), sh(ld(u, 0)), sh(ld(u, 1)));",
        ),
    },
    Case {
        path: "keyed-view",
        name: "Uint8Clamped rounding, and NaN stores read back through a Uint8Array",
        src: "function ld(a, i) { return a[i]; } function st(a, i, v) { a[i] = v; }\n\
              var a = __ta(2, __ab(8), 0, 8), V = [1.5, 2.5, -1, 300, NaN, 254.5, 255.5, 0.5, 7], r = [];\n\
              for (var k = 0; k < 2; k++) for (var i = 0; i < V.length; i++) { st(a, i % 8, V[i]); r.push(ld(a, i % 8)); }\n\
              var b = __ab(16), f = __ta(11, b, 0, 1), g = __ta(10, b, 8, 1), u = __ta(1, b, 0, 16), q = [];\n\
              for (var k = 0; k < 3; k++) { st(f, 0, NaN); st(g, 0, 0 / 0); }\n\
              for (var i = 0; i < 16; i++) q.push(ld(u, i));\n\
              print(r.join(), q.join(), ld(f, 0), ld(g, 0));",
        spec: Some(
            "function ld(a, i) { return a[String(i)]; } function st(a, i, v) { a[String(i)] = v; }\n\
             var a = __ta(2, __ab(8), 0, 8), V = [1.5, 2.5, -1, 300, NaN, 254.5, 255.5, 0.5, 7], r = [];\n\
             for (var k = 0; k < 2; k++) for (var i = 0; i < V.length; i++) { st(a, i % 8, V[i]); r.push(ld(a, i % 8)); }\n\
             var b = __ab(16), f = __ta(11, b, 0, 1), g = __ta(10, b, 8, 1), u = __ta(1, b, 0, 16), q = [];\n\
             for (var k = 0; k < 3; k++) { st(f, 0, NaN); st(g, 0, 0 / 0); }\n\
             for (var i = 0; i < 16; i++) q.push(ld(u, i));\n\
             print(r.join(), q.join(), ld(f, 0), ld(g, 0));",
        ),
    },
    Case {
        path: "keyed-view",
        name: "a shrunk resizable buffer and an auto view after a grow",
        src: "function ld(a, i) { return a[i]; } function st(a, i, v) { a[i] = v; }\n\
              function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
              var b = __ab(8, 16), auto = __ta(0, b, 0), fx = __ta(0, b, 4, 4), r = [];\n\
              for (var i = 0; i < 8; i++) st(auto, i, i + 1);\n\
              r.push(ld(auto, 7), ld(fx, 3));\n\
              __resize(b, 4);\n\
              for (var i = 0; i < 6; i++) { st(fx, i, 9); st(auto, i, -i); r.push(sh(ld(auto, i)), sh(ld(fx, i))); }\n\
              __resize(b, 16);\n\
              for (var i = 0; i < 17; i += 3) { st(auto, i, i); r.push(sh(ld(auto, i)), sh(ld(fx, i % 5))); }\n\
              var c = __ab(12, 16), w = __ta(5, c, 0), n = __ta(5, c, 4, 2);\n\
              for (var i = 0; i < 4; i++) { st(w, i, i + 100); st(n, i, i + 200); r.push(sh(ld(w, i)), sh(ld(n, i))); }\n\
              __resize(c, 4);\n\
              for (var i = 0; i < 4; i++) { st(w, i, i + 300); st(n, i, i + 400); r.push(sh(ld(w, i)), sh(ld(n, i))); }\n\
              __resize(c, 16);\n\
              for (var i = 0; i < 4; i++) { st(w, i, i + 500); r.push(sh(ld(w, i)), sh(ld(n, i))); }\n\
              print(r.join());",
        spec: Some(
            "function ld(a, i) { return a[String(i)]; } function st(a, i, v) { a[String(i)] = v; }\n\
             function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
             var b = __ab(8, 16), auto = __ta(0, b, 0), fx = __ta(0, b, 4, 4), r = [];\n\
             for (var i = 0; i < 8; i++) st(auto, i, i + 1);\n\
             r.push(ld(auto, 7), ld(fx, 3));\n\
             __resize(b, 4);\n\
             for (var i = 0; i < 6; i++) { st(fx, i, 9); st(auto, i, -i); r.push(sh(ld(auto, i)), sh(ld(fx, i))); }\n\
             __resize(b, 16);\n\
             for (var i = 0; i < 17; i += 3) { st(auto, i, i); r.push(sh(ld(auto, i)), sh(ld(fx, i % 5))); }\n\
             var c = __ab(12, 16), w = __ta(5, c, 0), n = __ta(5, c, 4, 2);\n\
             for (var i = 0; i < 4; i++) { st(w, i, i + 100); st(n, i, i + 200); r.push(sh(ld(w, i)), sh(ld(n, i))); }\n\
             __resize(c, 4);\n\
             for (var i = 0; i < 4; i++) { st(w, i, i + 300); st(n, i, i + 400); r.push(sh(ld(w, i)), sh(ld(n, i))); }\n\
             __resize(c, 16);\n\
             for (var i = 0; i < 4; i++) { st(w, i, i + 500); r.push(sh(ld(w, i)), sh(ld(n, i))); }\n\
             print(r.join());",
        ),
    },
    Case {
        path: "keyed-view",
        name: "a view as a prototype, a canonical numeric string key, a shared buffer",
        src: "function ld(a, i) { return a[i]; } function st(a, i, v) { a[i] = v; }\n\
              function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
              var p0 = __ta(0, __ab(0), 0, 0), o = Object.create(p0), p4 = __ta(5, __ab(16), 0, 4), o4 = Object.create(p4);\n\
              for (var k = 0; k < 3; k++) { st(o, 0, 1); st(p4, 2, 5); }\n\
              Object.prototype[9] = 'x'; Object.prototype['1.5'] = 'p'; Object.prototype['-0'] = 'q';\n\
              var r = [sh(ld(o, 0)), Object.keys(o).length, sh(ld(o4, 9)), sh(ld(o4, 2))];\n\
              st(o4, 2, 7); st(o4, 9, 7);\n\
              r.push(sh(ld(p4, 2)), Object.keys(o4).join('/'), sh(ld(o4, 2)));\n\
              var a = __ta(11, __ab(16), 0, 2);\n\
              for (var k = 0; k < 2; k++) { st(a, '-0', 1); st(a, '1.5', 2); st(a, '01', 3); st(a, 1, 4.5); r.push(sh(ld(a, '-0')), sh(ld(a, '1.5')), ld(a, '01'), ld(a, 1), ld(a, '1'), sh(ld(a, -0))); }\n\
              delete Object.prototype[9]; delete Object.prototype['1.5']; delete Object.prototype['-0'];\n\
              r.push(Object.keys(a).join('/'));\n\
              var s = __sab(8, 32), sf = __ta(3, s, 0, 4), sa = __ta(3, s, 0);\n\
              for (var k = 0; k < 3; k++) for (var i = 0; i < 6; i++) { st(sf, i, i * 1000 - 1); r.push(sh(ld(sa, i))); }\n\
              __grow(s, 16); st(sa, 7, -5); r.push(ld(sa, 7), ld(sf, 3), sh(ld(sf, 4)));\n\
              print(r.join());",
        spec: Some(
            "function ld(a, i) { return a[String(i)]; } function st(a, i, v) { a[String(i)] = v; }\n\
             function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
             var p0 = __ta(0, __ab(0), 0, 0), o = Object.create(p0), p4 = __ta(5, __ab(16), 0, 4), o4 = Object.create(p4);\n\
             for (var k = 0; k < 3; k++) { st(o, 0, 1); st(p4, 2, 5); }\n\
             Object.prototype[9] = 'x'; Object.prototype['1.5'] = 'p'; Object.prototype['-0'] = 'q';\n\
             var r = [sh(ld(o, 0)), Object.keys(o).length, sh(ld(o4, 9)), sh(ld(o4, 2))];\n\
             st(o4, 2, 7); st(o4, 9, 7);\n\
             r.push(sh(ld(p4, 2)), Object.keys(o4).join('/'), sh(ld(o4, 2)));\n\
             var a = __ta(11, __ab(16), 0, 2);\n\
             for (var k = 0; k < 2; k++) { st(a, '-0', 1); st(a, '1.5', 2); st(a, '01', 3); st(a, 1, 4.5); r.push(sh(ld(a, '-0')), sh(ld(a, '1.5')), ld(a, '01'), ld(a, 1), ld(a, '1'), sh(ld(a, -0))); }\n\
             delete Object.prototype[9]; delete Object.prototype['1.5']; delete Object.prototype['-0'];\n\
             r.push(Object.keys(a).join('/'));\n\
             var s = __sab(8, 32), sf = __ta(3, s, 0, 4), sa = __ta(3, s, 0);\n\
             for (var k = 0; k < 3; k++) for (var i = 0; i < 6; i++) { st(sf, i, i * 1000 - 1); r.push(sh(ld(sa, i))); }\n\
             __grow(s, 16); st(sa, 7, -5); r.push(ld(sa, 7), ld(sf, 3), sh(ld(sf, 4)));\n\
             print(r.join());",
        ),
    },
    // ---- char-code-at: the spec form passes pos as a string, so ToNumber runs ----
    Case {
        path: "char-code-at",
        name: "a rope, a slice, a two-byte string and the index edges",
        src: "var x = 'cdefghijklmno', r = 'ab' + x + '\\u0100z', sl = (x + x + x).substring(2, 30), out = [];\n\
              for (var i = -2; i <= 30; i++) out.push(r.charCodeAt(i), sl.charCodeAt(i), ('xy' + x).charCodeAt(i));\n\
              print(out.join(), r.charCodeAt(-2147483648), r.charCodeAt(2147483647));",
        spec: Some(
            "var x = 'cdefghijklmno', r = 'ab' + x + '\\u0100z', sl = (x + x + x).substring(2, 30), out = [];\n\
             for (var i = -2; i <= 30; i++) out.push(r.charCodeAt('' + i), sl.charCodeAt('' + i), ('xy' + x).charCodeAt('' + i));\n\
             print(out.join(), r.charCodeAt('-2147483648'), r.charCodeAt('2147483647'));",
        ),
    },
    // ---- unit-search ----
    Case {
        path: "unit-search",
        name: "Latin-1 and UTF-16 text, ropes and slices, each match position",
        src: "var b64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/', out = [];\n\
              for (var i = 0; i < b64.length; i++) out.push(b64.indexOf(b64[i]), b64.indexOf(b64[i], i + 1));\n\
              var x = 'cdefghijklmnopq', r = 'ab' + x + '\\u0100z' + x + x, sl = (x + x + x).substring(2, 40);\n\
              var w = '\\ud83d\\ude00' + x + '\\u0101'.repeat(40) + '\\ude00' + x;\n\
              for (var h of [r, sl, w, b64 + b64]) for (var n of ['q', 'pq', 'z', '\\u0100', '\\ude00', 'qc', 'nope', '/A', '\\u0101\\ude00'])\n\
                for (var p of [0, 5, 16, 31, 33, 60]) out.push(h.indexOf(n, p), h.includes(n, p) ? 1 : 0);\n\
              print(out.join());",
        spec: None,
    },
    // ---- json-quote ----
    Case {
        path: "json-quote",
        name: "strings with escapes, Latin-1, lone surrogates and pairs, ropes and slices",
        src: "var src = 'function f(a) {\\n\\t\\treturn \"x\\\\y\" + a; // \\u0001\\u001f\\u007f\\n}', out = [];\n\
              out.push(JSON.stringify(src), JSON.stringify(src.repeat(9)), JSON.stringify(src.substring(3, 50)));\n\
              var l1 = ''; for (var c = 0; c < 256; c++) l1 += String.fromCharCode(c);\n\
              out.push(JSON.stringify(l1), JSON.stringify(l1 + l1 + 'tail'), JSON.stringify(['\\ud800x', '\\udc00', 'a\\udbff', '\\ud83d\\ude00', '\\ud83d\\ud83d\\ude00z']));\n\
              var w = 'k'.repeat(29) + '\\ud83d\\ude00' + 'm'.repeat(40) + '\\ud800' + '\\u4e2d\\\"'.repeat(20);\n\
              out.push(JSON.stringify(w), JSON.stringify({ a: w, b: l1 }));\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "json-quote",
        name: "short keys, a two-byte gap, rawJSON, numbers, a 70k string",
        src: "var o = {}; for (var i = 0; i < 300; i++) o['k' + i] = i % 3 ? 'v' + i : { x: i, 'q\"': [i, 'e\\u00e9'] };\n\
              var out = [JSON.stringify(o), JSON.stringify(o, null, ' '), JSON.stringify([o.k1, { s: 'x' }], null, '\\u2603\\u2603')];\n\
              out.push(JSON.stringify([JSON.rawJSON('\"\\u4e2d\"'), 'after', JSON.rawJSON('12')]));\n\
              out.push(JSON.stringify(['a', JSON.rawJSON('\"\\u00e9\"'), 'b\\n']));\n\
              var big = 'abc\\\\def\"gh\\n'.repeat(7000); var t = JSON.stringify({ big: big, n: [1.5, -0, 1e21] });\n\
              out.push(t.length, t.slice(0, 40), t.slice(-40));\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- array-dense-shift ----
    Case {
        path: "array-dense-shift",
        name: "each dense form shifted to empty, a deck from slice, a subclass, a popped fuse",
        src: "var J = { __proto__: new Proxy({}, { get: function () { throw new Error('no'); } }) };\n\
              var out = [], a = [1, 2, 3], d = [1.5, -0, NaN, 2], o = [{ x: 1 }, 'b', null, undefined];\n\
              out.push(a.shift(), a.join(), a.length, 2 in a, d.shift(), 1 / d[0], d[1], d.length);\n\
              out.push(o.shift().x, o.join('|'), o.length);\n\
              var lit = []; for (var i = 0; i < 52; i++) lit.push(i);\n\
              var deck = lit.slice(0), sum = 0; while (deck.length) sum += deck.shift();\n\
              out.push(sum, deck.length, deck.shift(), deck.length);\n\
              var h = new Array(3); h[0] = 'x'; h[1] = 'y'; h[2] = 'z'; out.push(h.shift(), h.join(), h.length);\n\
              class A extends Array {} var sub = A.of(7, 8); out.push(sub.shift(), sub.length, sub instanceof A);\n\
              a.push(9); a[4] = 'e'; out.push(a.join(), a.length, a.shift(), a.join(), 3 in a);\n\
              var strs = []; for (var j = 0; j < 40; j++) strs.push('s' + j);\n\
              while (strs.length > 3) strs.shift(); out.push(strs.join());\n\
              print(out.join());",
        spec: None,
    },
    Case {
        path: "array-dense-shift",
        name: "the spec steps: a hole, levels, a read-only length, an accessor, a prototype, a proxy",
        src: "var out = [];\n\
              Array.prototype[1] = 'P'; var h = [0, , 2]; out.push(h.shift(), h.join(), h.length, h.hasOwnProperty(0));\n\
              delete Array.prototype[1];\n\
              var ne = Object.preventExtensions([1, 2, 3]); out.push(ne.shift(), ne.join(), ne.length);\n\
              var se = Object.seal([1, 2]); try { se.shift(); } catch (e) { out.push(e.name, se.join(), se.length); }\n\
              var fz = Object.freeze([1, 2]); try { fz.shift(); } catch (e) { out.push(e.name, fz.join()); }\n\
              var rl = [1, 2, 3]; Object.defineProperty(rl, 'length', { writable: false });\n\
              try { rl.shift(); } catch (e) { out.push(e.name, rl.join(), rl.length); }\n\
              var ac = [1, 2, 3]; Object.defineProperty(ac, 1, { get: function () { out.push('get'); return 'g'; },\n\
                set: function (v) { out.push('set ' + v); }, configurable: true });\n\
              out.push(ac.shift(), ac.length, ac[0]);\n\
              var pa = [5, 6, 7], child = Object.create(pa); out.push(pa.shift(), child[0], child.length);\n\
              var log = [], px = new Proxy([1, 2], { deleteProperty: function (t, k) { log.push('del ' + k); return delete t[k]; } });\n\
              out.push(Array.prototype.shift.call(px), px.length, log.join());\n\
              var al = { length: 2, 0: 'a', 1: 'b' }; out.push(Array.prototype.shift.call(al), al.length, al[0], 1 in al);\n\
              var saved = Object.getPrototypeOf(Array.prototype), seen = [];\n\
              Object.setPrototypeOf(Array.prototype, new Proxy(saved, { has: function (t, k) { seen.push(String(k)); return Reflect.has(t, k); } }));\n\
              var q = [1, , 3], r = [4, 5, 6]; out.push(q.shift(), q.join(), r.shift(), r.join());\n\
              Object.setPrototypeOf(Array.prototype, saved); out.push(seen.join('/'));\n\
              print(out.join());",
        spec: None,
    },
    Case {
        path: "array-dense-shift",
        name: "unshift, splice and pop on each dense form, and each guard of theirs",
        src: "var out = [];\n\
              function all(make) { for (var f of [a => a.unshift(9), a => a.unshift('u', 0.5), a => a.pop(), a => a.splice(1, 1).join(),\n\
                a => a.splice(0, 2, 'p', 'q', 'r').join(), a => a.splice(-1, 1, { toString: () => 'o' }).join(), a => a.splice(1).length]) {\n\
                var a = make(), r; try { r = f(a); } catch (e) { r = e.name; } out.push(r, a.join('/'), a.length, Object.keys(a).join('')); } }\n\
              all(() => [1, 2, 3, 4, 5, 6, 7]); all(() => [1.5, -0, NaN]); all(() => ['a', { toString: () => 'x' }]); all(() => []); all(() => [1]);\n\
              all(() => [1, , 3]); all(() => [, 2, 3]); all(() => [1, 2, ,]); all(() => Object.freeze([1, 2])); all(() => Object.seal([1, 2]));\n\
              all(() => Object.preventExtensions([1, 2])); all(() => Object.defineProperty([1, 2], 'length', { writable: false }));\n\
              all(() => { var p = [1, 2, 3]; Object.create(p); return p; }); all(() => { var s = [1]; s[5000] = 2; s.length = 3; return s; });\n\
              Object.defineProperty(Array.prototype, 2, { set: function (v) { out.push('set ' + v); }, get: function () { return 'G'; }, configurable: true });\n\
              all(() => [1, 2]); all(() => [1, 2, 3]); all(() => [1, , , 4]); delete Array.prototype[2];\n\
              var big = []; for (var i = 0; i < 60; i++) big.unshift(i); out.push(big.length, big[0], big[59], big.splice(10, 40).length, big.join());\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- array-dense-search ----
    Case {
        path: "array-dense-search",
        name: "IsStrictlyEqual and SameValueZero on each dense form, fromIndex, a frozen Array",
        src: "var out = [], a = [1, 2, 3, 2, 'x', -0, NaN, null, undefined, true];\n\
              for (var v of [2, 4, 0, -0, NaN, null, undefined, true, 'x', '2'])\n\
                out.push(a.indexOf(v), a.lastIndexOf(v), a.includes(v), a.indexOf(v, 3), a.lastIndexOf(v, -6), a.includes(v, -2));\n\
              var d = [0.5, 1, 1.5, NaN, -0];\n\
              for (var w of [1, 1.5, NaN, 0, '1', 2]) out.push(d.indexOf(w), d.lastIndexOf(w), d.includes(w), d.indexOf(w, 2));\n\
              var s = ['x', 'ab' + 'cd', 'abcd'], o = {}, objs = [{}, o, Symbol.iterator, 5n];\n\
              out.push(s.indexOf('abc' + 'd'), s.lastIndexOf('a' + 'bcd'), objs.indexOf(o), objs.includes({}),\n\
                objs.indexOf(Symbol.iterator), objs.includes(5n), objs.indexOf(5));\n\
              var f = Object.freeze([1, 2, 3]); out.push(f.indexOf(3), f.includes(2), f.lastIndexOf(1));\n\
              var big = []; for (var i = 0; i < 700; i++) big.push(i * 2);\n\
              out.push(big.indexOf(1398), big.lastIndexOf(0), big.includes(700), big.indexOf(-1), big.indexOf(2, -1e9), big.lastIndexOf(4, 1e9));\n\
              out.push(a.indexOf(1, Infinity), a.lastIndexOf(1, -Infinity), a.includes(1, Infinity), [].indexOf(undefined), [].includes(undefined));\n\
              print(out.join());",
        spec: None,
    },
    Case {
        path: "array-dense-search",
        name: "a hole, Array.prototype elements, a proxy trap, a fromIndex that changes the Array",
        src: "var out = [], h = [1, , 3];\n\
              out.push(h.indexOf(3), h.indexOf(undefined), h.includes(undefined), h.lastIndexOf(1), h.lastIndexOf(undefined));\n\
              Array.prototype[1] = 'P'; var p = [0, , 2];\n\
              out.push(p.indexOf('P'), p.includes('P'), p.lastIndexOf('P'), p.indexOf(undefined)); delete Array.prototype[1];\n\
              var c = [1, 2, 3, 4]; Array.prototype[3] = 4;\n\
              out.push(c.indexOf(4, { valueOf: function () { c.length = 2; return 0; } }), c.length); delete Array.prototype[3];\n\
              var e = [1, 2, 3, 4];\n\
              out.push(e.lastIndexOf(1, { valueOf: function () { e.length = 1; return 3; } }));\n\
              out.push(e.includes(undefined, { valueOf: function () { e.length = 4; return 0; } }));\n\
              var m = [1, 2, 3]; out.push(m.includes(undefined, { valueOf: function () { delete m[1]; return 0; } }));\n\
              var g = [1, 2]; out.push(g.indexOf(9, { valueOf: function () { g[100000] = 9; return 0; } }), g.length);\n\
              var log = [], saved = Object.getPrototypeOf(Array.prototype);\n\
              Object.setPrototypeOf(Array.prototype, new Proxy(saved, { has: function (t, k) { log.push('has ' + String(k)); return Reflect.has(t, k); },\n\
                get: function (t, k, r) { if (k === '1') log.push('get 1'); return Reflect.get(t, k, r); } }));\n\
              var q = [1, , 3]; out.push(q.indexOf(3), q.lastIndexOf(1), q.includes(undefined), q.indexOf(7));\n\
              Object.setPrototypeOf(Array.prototype, saved); out.push(log.join('/'));\n\
              var ac = [1, 2, 3]; Object.defineProperty(ac, 1, { get: function () { out.push('get'); return 2; }, configurable: true });\n\
              out.push(ac.indexOf(2), ac.includes(3), ac.lastIndexOf(1));\n\
              var px = new Proxy([1, 2, 3], {}), al = { length: 3, 0: 'a', 2: 'c' };\n\
              out.push(Array.prototype.indexOf.call(px, 3), Array.prototype.includes.call(px, 2), Array.prototype.lastIndexOf.call(px, 1));\n\
              out.push(Array.prototype.indexOf.call(al, 'c'), Array.prototype.includes.call(al, undefined), Array.prototype.includes.call('abc', 'b'));\n\
              print(out.join());",
        spec: None,
    },
    // ---- promise-then ----
    Case {
        path: "promise-then",
        name: "then chains: values, reasons, empty handlers, thenables, self-resolution, finally",
        src: "var log = [];\n\
              var p = Promise.resolve(1), d = p.then(function (v) { log.push('a' + v); return v + 1; });\n\
              log.push(Object.getPrototypeOf(d) === Promise.prototype, d !== p);\n\
              d.then(function (v) { log.push('b' + v); });\n\
              Promise.reject(new Error('r')).then(undefined, function (e) { log.push('c' + e.message); throw 'again'; })\n\
                .then(null, function (e) { log.push('d' + e); });\n\
              Promise.resolve(2).then(5, 6).then(function (v) { log.push('e' + v); });\n\
              Promise.reject(3).then(5).then(null, function (e) { log.push('f' + e); });\n\
              Promise.resolve(4).then(function () { return { then: function (r) { log.push('g'); r('h'); } }; })\n\
                .then(function (v) { log.push(v); });\n\
              Promise.resolve(5).then(function () { return Promise.resolve('i'); }).then(function (v) { log.push(v); });\n\
              var res; new Promise(function (r) { res = r; }).then(function (v) { log.push('k' + v); }); res('late');\n\
              var q = Promise.resolve(6); q.then(function () { log.push('m1'); }); q.then(function () { log.push('m2'); });\n\
              var self = Promise.resolve(7).then(function () { return self; });\n\
              self.then(null, function (e) { log.push(e.name + ': ' + e.message); });\n\
              Promise.reject(8).catch(function (e) { log.push('caught' + e); });\n\
              Promise.resolve(9).finally(function () { log.push('fin'); }).then(function (v) { log.push('fv' + v); });\n\
              var tagged = Promise.resolve(10); tagged.tag = 1; tagged.then(function (v) { log.push('t' + v); });\n\
              (async function () { log.push('aw' + await Promise.resolve(11)); })();\n\
              for (var i = 0; i < 50; i++) d = d.then(function (v) { return v + 1; });\n\
              d.then(function (v) { log.push('chain' + v); print(log.join()); });",
        spec: None,
    },
    Case {
        path: "promise-then",
        name: "the spec steps: a subclass, own constructor, constructor and species changed",
        src: "var out = [];\n\
              class Sub extends Promise { constructor(ex) { out.push('Sub'); super(ex); } }\n\
              var s = Sub.resolve(1); var sd = s.then(function (v) { return v; }); out.push(sd instanceof Sub);\n\
              var o = Promise.resolve(2), gets = 0;\n\
              Object.defineProperty(o, 'constructor', { get: function () { gets++; return Sub; } });\n\
              out.push(o.then(function () {}) instanceof Sub, gets);\n\
              var n = Promise.resolve(3); n.constructor = 5; try { n.then(); } catch (e) { out.push(e.name); }\n\
              try { Promise.prototype.then.call({ then: function () {} }); } catch (e) { out.push(e.name); }\n\
              var p = Promise.resolve(4);\n\
              Promise.prototype.constructor = Sub; out.push(p.then() instanceof Sub);\n\
              Promise.prototype.constructor = Promise; out.push(p.then() instanceof Sub);\n\
              Object.defineProperty(Promise.prototype, 'constructor', { get: function () { gets++; return Promise; }, configurable: true });\n\
              p.then(); out.push(gets); delete Promise.prototype.constructor;\n\
              out.push(Object.getPrototypeOf(p.then()) === Promise.prototype);\n\
              Object.defineProperty(Promise.prototype, 'constructor', { value: Promise, writable: true, configurable: true });\n\
              var desc = Object.getOwnPropertyDescriptor(Promise, Symbol.species), sp = 0;\n\
              Object.defineProperty(Promise, Symbol.species, { get: function () { sp++; return Sub; }, configurable: true });\n\
              out.push(p.then() instanceof Sub, sp);\n\
              var made = 0; function Fake(ex) { made++; ex(function (v) { out.push('fake ' + v); }, function () {}); }\n\
              Object.defineProperty(Promise, Symbol.species, { value: Fake, configurable: true });\n\
              out.push(p.then(function (v) { return v; }) instanceof Fake, made);\n\
              delete Promise[Symbol.species]; out.push(Object.getPrototypeOf(p.then()) === Promise.prototype);\n\
              Object.defineProperty(Promise, Symbol.species, desc);\n\
              var saved = Promise.prototype.then;\n\
              Promise.prototype.then = function (a, b) { out.push('patched'); return saved.call(this, a, b); };\n\
              Promise.reject(5).catch(function (e) { out.push('caught ' + e); }); Promise.prototype.then = saved;\n\
              Promise.resolve().then().then().then().then().then(function () { print(out.join()); });",
        spec: None,
    },
    // ---- promise-thenable-job ----
    Case {
        path: "promise-thenable-job",
        name: "handlers that return native promises: settled, pending, rejected, a new Promise, \
               an async function, a self-resolution, a chain of 50",
        src: "var log = [];\n\
              Promise.resolve(1).then(function (v) { log.push('a' + v); return Promise.resolve(v + 1); }).then(function (v) { log.push('a' + v); });\n\
              var res; var pend = new Promise(function (r) { res = r; });\n\
              Promise.resolve().then(function () { return pend; }).then(function (v) { log.push('b' + v); });\n\
              Promise.resolve().then(function () { return Promise.reject('no'); }).then(null, function (e) { log.push('c' + e); });\n\
              new Promise(function (r) { r(Promise.resolve('d')); }).then(function (v) { log.push(v); });\n\
              (async function () { return Promise.resolve('e'); })().then(function (v) { log.push(v); });\n\
              var own = Promise.resolve('g'); own.then = Promise.prototype.then; new Promise(function (r) { r(own); }).then(function (v) { log.push(v); });\n\
              var p2r; var p2 = new Promise(function (r) { p2r = r; }); var s = Promise.resolve().then(function () { return p2; });\n\
              s.then = undefined; p2r(s); delete s.then; s.then(null, function (e) { log.push(e.name); });\n\
              var d = Promise.resolve(0); for (var i = 0; i < 50; i++) d = d.then(function (v) { return Promise.resolve(v + 1); });\n\
              Promise.resolve().then(function () { log.push('t1'); res('late'); }).then(function () { log.push('t2'); }).then(function () { log.push('t3'); }).then(function () { log.push('t4'); });\n\
              d.then(function (v) { log.push('chain' + v); print(log.join()); });",
        spec: None,
    },
    Case {
        path: "promise-thenable-job",
        name: "the spec steps: a subclass, an own then, an object, a then wrapper, constructor \
               and species getters",
        src: "var out = [];\n\
              class Sub extends Promise { constructor(ex) { out.push('Sub'); super(ex); } }\n\
              new Promise(function (r) { r(Sub.resolve(1)); }).then(function (v) { out.push('sub' + v); });\n\
              var own = Promise.resolve(2); own.then = function (f, r) { out.push('own'); return Promise.prototype.then.call(this, f, r); };\n\
              new Promise(function (r) { r(own); }).then(function (v) { out.push('own' + v); });\n\
              new Promise(function (r) { r({ then: function (f) { out.push('obj'); f(3); } }); }).then(function (v) { out.push('obj' + v); });\n\
              var calls = 0, saved = Promise.prototype.then;\n\
              Promise.prototype.then = function (f, r) { calls++; return saved.call(this, f, r); };\n\
              new Promise(function (r) { r(Promise.resolve(4)); }).then(function (v) { out.push('w' + v + ' ' + calls); });\n\
              Promise.prototype.then = saved;\n\
              var gets = 0, sp = 0, p5 = Promise.resolve(5);\n\
              new Promise(function (r) { r(p5); }).then(function (v) { out.push('k' + v + ' ' + gets + ' ' + sp); });\n\
              Object.defineProperty(Promise.prototype, 'constructor', { get: function () { gets++; return Promise; }, configurable: true });\n\
              Object.defineProperty(Promise, Symbol.species, { get: function () { sp++; return Promise; }, configurable: true });\n\
              Promise.resolve().then().then().then().then().then(function () { print(out.join()); });",
        spec: None,
    },
    // ---- json-members ----
    Case {
        path: "json-members",
        name: "plain objects: nested, symbol, private and hidden keys, getters, a gap, the other kinds",
        src: "class C { #p = 1; x = 2; get y() { return this.#p; } }\n\
              var s = Symbol('s'), o = { a: 1, b: 'x', c: [1, { d: null, e: -0 }], f: { g: {} }, get h() { return 'H'; } };\n\
              o[s] = 3; Object.defineProperty(o, 'hid', { value: 4, enumerable: false }); o.i = new C(); o['4294967295'] = 5; o['-1'] = 6;\n\
              var n = Object.create(null); n.z = [o.c, { y: 1 }];\n\
              var idx = { b: 1 }; idx[1] = 'one'; idx[0] = 'zero';\n\
              var del = { a: 1, b: 2, c: 3 }; delete del.b;\n\
              var out = [JSON.stringify(o), JSON.stringify(n), JSON.stringify(idx), JSON.stringify(del), JSON.stringify(Object.freeze({ q: 1 }))];\n\
              out.push(JSON.stringify({ a: o.f, b: [o.c] }, null, '\\t'), JSON.stringify(new Proxy({ a: { b: 1 } }, {})), JSON.stringify([new Error('e'), new Map(), (function () { return arguments; })(7, 8)]));\n\
              out.push(JSON.stringify({ a: 1, b: { c: 2 } }, function (k, v) { return typeof v === 'number' ? v + 1 : v; }), JSON.stringify({ a: 1, b: 2, c: { a: 3 } }, ['a', 'c']));\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "json-members",
        name: "user code in the walk: getters and toJSON that change the object, the prototype, cycles, BigInt",
        src: "var out = [];\n\
              var o1 = { a: 1, get b() { this.c = 'changed'; delete this.d; this.e = 5; return 2; }, c: 3, d: 4 };\n\
              out.push(JSON.stringify(o1), JSON.stringify(o1));\n\
              Object.prototype.c = 'proto'; var o2 = { get a() { delete this.b; delete this.c; return 1; }, b: 2, c: 3, d: 4 };\n\
              out.push(JSON.stringify(o2)); delete Object.prototype.c;\n\
              var o3 = { a: { toJSON: function () { o3.b = 'B'; Object.defineProperty(o3, 'c', { get: function () { return 'g'; } }); o3.z = 1; return 1; } }, b: 2, c: 3 };\n\
              var o4 = { a: { toJSON: function () { o4.b = 'new'; return 1; } }, b: 'old' };\n\
              var o5 = { get a() { this.z = 1; delete this.z; this.c = 'c2'; return 1; }, b: 2, c: 3 };\n\
              var o6 = { a: { get x() { delete o6.b; return 1; } }, b: 2, c: 3 };\n\
              var o7 = { a: { toJSON: function () { Object.defineProperty(o7, 'b', { enumerable: false }); return 1; } }, b: 2 };\n\
              out.push(JSON.stringify(o3), JSON.stringify(o4), JSON.stringify(o5), JSON.stringify(o6), JSON.stringify(o7), JSON.stringify(o7));\n\
              function P() { this.v = 1; } P.prototype.toJSON = function (k) { return k + this.v; };\n\
              var n = 0; Object.defineProperty(Object.prototype, 'toJSON', { get: function () { n++; return undefined; }, configurable: true });\n\
              out.push(JSON.stringify({ x: new P(), y: [{}, new P()], z: { toJSON: 7 } }), n); delete Object.prototype.toJSON;\n\
              var cyc = { a: 1 }; cyc.self = cyc; try { JSON.stringify(cyc); } catch (e) { out.push(e.name); }\n\
              try { JSON.stringify({ a: { b: 1n } }); } catch (e) { out.push(e.name, e.message); }\n\
              try { JSON.stringify({ a: 1, get t() { throw new RangeError('g'); } }); } catch (e) { out.push(e.name, e.message); }\n\
              var big = {}; for (var i = 0; i < 40; i++) big['k' + i] = i % 2 ? { v: i } : 'v' + i; out.push(JSON.stringify(big).length);\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- json-parse ----
    Case {
        path: "json-parse",
        name: "records, keys, numbers, strings, a UTF-16 text",
        src: "function dump(v) { return JSON.stringify(v, function (k, x) { return typeof x === 'number' && Object.is(x, -0) ? '-0' : x; }); }\n\
              var recs = []; for (var i = 0; i < 80; i++) recs.push('{\"id\":' + i + ',\"url\":\"u' + i + '\",\"k' + (i % 9) + '\":[' + (i / 4) + ',-0,1e400,null],\"' + 'L'.repeat(20 + i % 7) + '\":{}}');\n\
              var a = JSON.parse('[' + recs.join(',') + ']');\n\
              print(a.length, dump(a[0]), dump(a[79]), Object.keys(a[40]).join());\n\
              var o = JSON.parse('{\"__proto__\":1,\"b\":2,\"1\":3,\"b\":4,\"\\\\u0061\":\"\\\\ud800\\\\u00e9\",\"\":[0.1,123456789012345678,-12.5e-3]}');\n\
              print(Object.keys(o).join(), dump(o), Object.getPrototypeOf(o) === Object.prototype);\n\
              var w = JSON.parse('[{\"\\u4e2d\":\"\\u6587\",\"x\":1},{\"\\u4e2d\":\"\\u00e9\",\"x\":2.5}]');\n\
              print(dump(w), w[1].x);",
        spec: None,
    },
    Case {
        path: "json-parse",
        name: "SyntaxErrors, a SLICED text, deep nesting",
        src: "var bad = ['', '{', '[1,]', '01', '\"\\\\u12\"', '{\"a\" 1}', '\"a\\u0001\"', 'tru', '[\\u4e2d]', '{\"\\\\q\":1}', '1 2'];\n\
              print(bad.map(function (s) { try { JSON.parse(s); return 'ok'; } catch (e) { return e.message; } }).join('|'));\n\
              var big = '[' + Array.from({ length: 30 }, function (_, i) { return '{\"n\":' + i + '}'; }).join(',') + ']';\n\
              print(JSON.parse(('x' + big).slice(1))[29].n, JSON.parse('['.repeat(3000) + ']'.repeat(3000)).length);",
        spec: None,
    },
    // ---- regexp-literal ----
    Case {
        path: "regexp-literal",
        name: "literals evaluated again, each flag set, a subclass, another prototype, compile",
        src: "function f(i) { return i % 2 ? /a(b)?/gi : /a(b)?/y; } var out = [];\n\
              for (var i = 0; i < 6; i++) { var r = f(i); out.push(r.flags, r.lastIndex, r.test('xAb'), r.lastIndex); }\n\
              var t = [/a/dgimsuy, /a/v, new RegExp('a', 'ysmigd'), RegExp(/a/gi), new RegExp(/a/m, 'g')];\n\
              out.push(t.map(function (r) { return r.flags + Object.getOwnPropertyNames(r).join(); }).join());\n\
              class R extends RegExp {} var s = new R('b', 'g'); out.push(s instanceof R, s.exec('ab').index, s.lastIndex);\n\
              function F() {} F.prototype = Object.create(RegExp.prototype); var o = Reflect.construct(RegExp, ['c'], F);\n\
              out.push(Object.getPrototypeOf(o) === F.prototype, o.test('c'));\n\
              var c = /a/g; c.lastIndex = 3; c.compile('b+', 'i'); out.push(c.source, c.flags, c.lastIndex, c.test('xBB'));\n\
              var d = Object.getOwnPropertyDescriptor(/z/, 'lastIndex'); out.push(d.value, d.writable, d.enumerable, d.configurable);\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "regexp-literal",
        name: "many patterns and flag sets, one text in 3 flag sets, SyntaxErrors",
        src: "var ok = 0; for (var r = 0; r < 2; r++) for (var i = 0; i < 300; i++) { var p = new RegExp('p' + i + '(x)?', i % 2 ? 'g' : ''); if (p.test('p' + i) && !p.test('p' + (i + 1) + 'q')) ok++; }\n\
              var s = 'a.c'; var A = new RegExp(s), B = new RegExp(s, 'i'), C = new RegExp(s, 'g'); var out = [ok, A.test('ABC'), B.test('ABC'), C.test('abc'), C.lastIndex];\n\
              for (var i = 0; i < 2; i++) { try { new RegExp('('); } catch (e) { out.push(e.name); } }\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- regexp-last-index ----
    Case {
        path: "regexp-last-index",
        name: "global and sticky loops, ToLength values, valueOf, @@search, empty matches",
        src: "var r = /a(\\d)?/g, out = [], m; while ((m = r.exec('a1xa2aa3')) !== null) out.push(m.index + ':' + r.lastIndex);\n\
              var y = /b/y; y.lastIndex = 1; out.push(y.exec('abc').index, y.lastIndex, y.exec('abc'), y.lastIndex);\n\
              var g = /a/g; [1.5, -1, -0, NaN, '1', 2 ** 53, Infinity, null, true].forEach(function (v) { g.lastIndex = v; out.push(g.test('aa') + ':' + g.lastIndex); });\n\
              var o = /a/g; o.lastIndex = { valueOf: function () { out.push('valueOf'); return 1; } }; out.push(o.test('aa'), o.lastIndex);\n\
              var q = /b/g; q.lastIndex = 5; out.push('abc'.search(q), q.lastIndex);\n\
              out.push('a\\u{1F600}b'.match(/(?:)/gu).length, 'abc'.replace(/x*/g, '-'), [...'aaaa'.matchAll(/a/g)].length);\n\
              var w = /a/g; for (var i = 0; i < 20; i++) w['p' + i] = i; delete w.p3; w.lastIndex = 1; out.push(w.exec('aaa').index, w.lastIndex);\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "regexp-last-index",
        name: "a frozen or read-only lastIndex, valueOf that freezes, a receiver that is not a RegExp",
        src: "var out = []; var f = Object.freeze(/a/g); try { f.exec('a'); } catch (e) { out.push(e.name); }\n\
              var n = Object.freeze(/(a)/); out.push(n.exec('xa').index, 'xa'.search(n), 'xa'.replace(n, 'b'));\n\
              var d = /a/g; Object.defineProperty(d, 'lastIndex', { writable: false }); try { 'aa'.match(d); } catch (e) { out.push(e.name); }\n\
              var v = /a/g; v.lastIndex = { valueOf: function () { Object.defineProperty(v, 'lastIndex', { writable: false }); return 0; } };\n\
              try { v.exec('a'); } catch (e) { out.push(e.name); }\n\
              var o = { flags: 'g', n: 0, get lastIndex() { out.push('get' + this.n); return this.n; }, set lastIndex(x) { out.push('set' + x); this.n = x; },\n\
              exec: function () { if (this.n >= 2) return null; this.n++; return [this.n === 1 ? '' : 'x']; } };\n\
              out.push(RegExp.prototype[Symbol.match].call(o, 'ab').join(':'));\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- regexp-method-get ----
    Case {
        path: "regexp-method-get",
        name: "the builtin exec and methods, then stored, a getter, deleted, own, a subclass",
        src: "var out = [/a/.test('ba'), 'xab'.match(/a(b)/).join(), 'aXa'.replace(/a/g, 'b'), 'xa'.search(/a/), 'a,b'.split(/,/).join()];\n\
              var e = RegExp.prototype.exec; RegExp.prototype.exec = function (s) { out.push('user'); return e.call(this, s); };\n\
              out.push(/a/.test('a'), 'ab'.match(/b/)[0]); RegExp.prototype.exec = e; out.push(/a/.test('a'));\n\
              Object.defineProperty(RegExp.prototype, 'exec', { get: function () { out.push('get'); return e; }, configurable: true }); out.push(/a/.test('a'));\n\
              delete RegExp.prototype.exec; out.push(/a/.test('a')); RegExp.prototype.exec = e;\n\
              var r = /a/; r.exec = function () { out.push('own'); return null; }; out.push(r.test('a'));\n\
              class A extends RegExp { exec(s) { out.push('A'); return super.exec(s); } } out.push(new A('a').test('a'));\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "regexp-method-get",
        name: "Symbol methods stored, a getter, own, null, not callable; IsRegExp and the species",
        src: "var out = []; var m = RegExp.prototype[Symbol.match];\n\
              RegExp.prototype[Symbol.match] = function (s) { out.push('user'); return m.call(this, s); }; out.push('ab'.match(/b/)[0]); RegExp.prototype[Symbol.match] = m;\n\
              var rp = RegExp.prototype[Symbol.replace]; Object.defineProperty(RegExp.prototype, Symbol.replace, { get: function () { out.push('get'); return rp; }, configurable: true });\n\
              out.push('ab'.replace(/b/, 'c')); Object.defineProperty(RegExp.prototype, Symbol.replace, { value: rp, writable: true, configurable: true });\n\
              var r = /b/; r[Symbol.split] = function (s, l) { return ['own', s, l]; }; out.push('abc'.split(r, 2).join());\n\
              var se = RegExp.prototype[Symbol.search]; RegExp.prototype[Symbol.search] = null; try { 'abc'.search(/c/); } catch (e) { out.push(e.name); }\n\
              RegExp.prototype[Symbol.search] = 5; try { 'abc'.search(/c/); } catch (e) { out.push(e.name); } RegExp.prototype[Symbol.search] = se; out.push('abc'.search(/c/));\n\
              try { 'abc'.startsWith(/a/); } catch (e) { out.push(e.name); } var o = /a/; o[Symbol.match] = false; out.push('/a/'.startsWith(o));\n\
              class S extends RegExp { static get [Symbol.species]() { out.push('species'); return RegExp; } } out.push('a,b'.split(new S(',')).join());\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- regexp-result ----
    Case {
        path: "regexp-result",
        name: "elements, keys, attributes, more than 3 groups, the d flag, named groups",
        src: "var m = /(a)|(b)/.exec('xb'), d = Object.getOwnPropertyDescriptor(m, 'index'); var out = [m.length, m[2], m.index, m.input, m.groups, Object.keys(m).join(), d.writable, d.enumerable, d.configurable, JSON.stringify(m)];\n\
              var l = 'q'.repeat(40), g = new RegExp('(a)(b)(c)(d)(e)(' + l + ')?(z)?').exec('_abcde' + l); out.push(g.length, g[6].length, g[7], Object.keys(g).length);\n\
              var x = /(x)(y)?/d.exec('axy'); out.push(JSON.stringify(x.indices), x.indices.groups, Object.keys(x).join());\n\
              var n = /(?<k>x)(y)?/d.exec('axy'); out.push(JSON.stringify(n), JSON.stringify(n.groups), JSON.stringify(n.indices.groups), Object.keys(n).join());\n\
              var u = /(\\u{1F600})(.)/u.exec('x\\u{1F600}y'); out.push(u.index, u[1].length, u[2]);\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "regexp-result",
        name: "a result changed after it is made, accessors on Array.prototype, many results",
        src: "var out = []; var m = /a(b)/.exec('ab'); m.index = 5; m.push('x'); m.foo = 1; delete m.input; out.push(JSON.stringify(m), m.index, 'input' in m, Object.keys(m).join());\n\
              Object.defineProperty(Array.prototype, 'index', { set: function () { out.push('setter'); }, get: function () { return 'p'; }, configurable: true });\n\
              var k = /(b)/.exec('abc'); out.push(k.index, Object.keys(k).join()); delete Array.prototype.index;\n\
              var keep = []; for (var i = 0; i < 300; i++) keep.push(/(\\d+)-(\\w)/.exec('n' + i + '-' + 'abc'[i % 3]));\n\
              var bad = 0; for (var i = 0; i < 300; i++) if (keep[i][1] !== String(i) || keep[i].index !== 1) bad++; out.push(bad, keep[299].join());\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- await-resume ----
    Case {
        path: "await-resume",
        name: "awaits of pending and settled promises, values, thenables and rejections; a \
               replaced then and a constructor getter",
        src: "var o = []; var pend; var pp = new Promise(function (r) { pend = r; });\n\
              async function a() { o.push('a0'); await 1; o.push('a1'); await Promise.resolve(2); o.push('a2'); await pp; o.push('a3'); await { then: function (r) { o.push('then'); r(9); } }; o.push('a4'); return 'A'; }\n\
              async function b() { try { await Promise.reject(new Error('x')); } catch (e) { o.push('b1 ' + e.message); } try { await null; throw 'y'; } finally { o.push('b2'); } }\n\
              a().then(function (v) { o.push('a=' + v); }); b().catch(function (e) { o.push('b=' + e); });\n\
              Promise.resolve().then(function () { o.push('t1'); pend('P'); }).then(function () { o.push('t2'); }).then(function () { o.push('t3'); }).then(function () { o.push('t4'); }).then(function () { o.push('t5'); }).then(function () { o.push('t6'); });\n\
              var calls = 0, gets = 0, then0 = Promise.prototype.then;\n\
              async function c() { Promise.prototype.then = function (f, r) { calls++; return then0.call(this, f, r); };\n\
                Object.defineProperty(Promise.prototype, 'constructor', { get: function () { gets++; return Promise; }, configurable: true });\n\
                var x = await Promise.resolve(1) + await 2 + await { then: function (r) { r(3); } };\n\
                Promise.prototype.then = then0; Object.defineProperty(Promise.prototype, 'constructor', { value: Promise, writable: true, configurable: true }); return x; }\n\
              var pc = c(); then0.call(pc, function (v) { o.push('c=' + v + ' calls ' + calls + ' gets ' + gets); });\n\
              async function rec(n) { return n === 0 ? 0 : 1 + await rec(n - 1); }\n\
              rec(50).then(function (v) { o.push('rec ' + v); print(o.join()); });",
        spec: None,
    },
    Case {
        path: "await-resume",
        name: "async generators: yield, await, return, a throw after an await, queued requests, \
               for await",
        src: "var o = [];\n\
              async function* g() { o.push('g0'); var x = yield 1; o.push('g1 ' + x); await Promise.resolve(); try { yield await Promise.reject('r'); } catch (e) { o.push('g2 ' + e); } yield Promise.resolve(3); return 'R'; }\n\
              var it = g(); for (var k = 0; k < 5; k++) it.next(k).then(function (r) { o.push('n ' + r.value + ' ' + r.done); });\n\
              async function* t() { await 0; throw new Error('boom'); }\n\
              var ti = t(); ti.next().catch(function (e) { o.push('t ' + e.message); }); ti.next().then(function (r) { o.push('t2 ' + r.done); });\n\
              async function* src() { yield 1; await null; yield 2; yield Promise.resolve(3); }\n\
              async function f() { for await (var v of src()) o.push('a' + v); for await (var w of [Promise.resolve(4), 5, { then: function (r) { r(6); } }]) o.push('b' + w); return 'f'; }\n\
              f().then(function (v) { o.push(v); print(o.join()); });\n\
              Promise.resolve().then(function () { o.push('T1'); }).then(function () { o.push('T2'); }).then(function () { o.push('T3'); });",
        spec: None,
    },
    // ---- iter-result ----
    Case {
        path: "iter-result",
        name: "the results of every maker: keys, attributes, prototype, next and return after \
               the end, async generators",
        src: "var P0 = Object.prototype; function show(r) { return Reflect.ownKeys(r).map(function (k) { var d = Object.getOwnPropertyDescriptor(r, k); return String(k) + '=' + (Object.hasOwn(d, 'value') ? String(d.value) : 'accessor') + d.writable + d.enumerable + d.configurable; }).join(' ') + (Object.getPrototypeOf(r) === P0) + Object.isExtensible(r); }\n\
              function makers() { return [['a', 1.5].values(), ['a'].entries(), ['a'].keys(), 'a\\u{1F600}'[Symbol.iterator](), new Uint8Array([1, 2]).values(), new Map([['k', 1]]).entries(), new Set(['s']).values(), 'a1b2'.matchAll(/\\d/g), [1, 2].values().map(function (x) { return x + 0.5; }), [1, 2].values().filter(function (x) { return x > 1; }), [1, 2].values().take(1), [1, 2].values().drop(1), [1].values().flatMap(function (x) { return [x, x]; }), (function* () { var x = yield 'y'; return x; })()]; }\n\
              makers().forEach(function (it, i) { var a = it.next(), b = it.next('sent'), c = it.next(); print(i, show(a), show(b), show(c), a !== b && b !== c); if (it.return) print(i, show(it.return(5))); });\n\
              makers().forEach(function (it, i) { if (it.return) print(i, show(it.return('early')), show(it.next())); });\n\
              print(show(Iterator.from({ next: function () {} }).return()));\n\
              var n = 0; makers().forEach(function (it) { for (var v of it) n++; }); print(n, makers().map(function (it) { return [...it].join(); }).join('|'));\n\
              Object.defineProperty(P0, 'then', { configurable: true, get: function () { if (Object.hasOwn(this, 'done')) print('then', show(this)); } });\n\
              async function* g() { yield 'x'; yield* [1]; return 'r'; }\n\
              (async function () { var it = g(); for (var i = 0; i < 4; i++) print(show(await it.next())); for await (var v of ['p', Promise.resolve('q')]) print(v); print((await Array.fromAsync([1, 2])).join()); })();",
        spec: None,
    },
    Case {
        path: "iter-result",
        name: "user literals with the same keys first, a changed result, setters, a read-only \
               and a frozen Object.prototype",
        src: "var P0 = Object.prototype; function show(r) { return Reflect.ownKeys(r).map(function (k) { var d = Object.getOwnPropertyDescriptor(r, k); return String(k) + '=' + (Object.hasOwn(d, 'value') ? String(d.value) : 'accessor') + d.writable + d.enumerable + d.configurable; }).join(' ') + (Object.getPrototypeOf(r) === P0) + Object.isExtensible(r); }\n\
              var l = []; for (var i = 0; i < 20; i++) l.push({ value: i, done: 1 });\n\
              function get(o) { return String(o.value) + o.done; } var it = ['s', 1.5, undefined, 7].values(); for (var i = 0; i < 6; i++) { var r = it.next(); print(get(l[i]), get(r), show(r)); }\n\
              [function (r) { delete r.value; }, function (r) { r.x = 1; r[0] = 2; }, function (r) { for (var i = 0; i < 70; i++) r['k' + i] = i; }, function (r) { Object.defineProperty(r, 'done', { get: function () { return 'g'; } }); }, Object.freeze, function (r) { Object.setPrototypeOf(r, null); }, function (r) { var c = Object.create(r); r.value = 2.5; print(c.value, c.done); }].forEach(function (f) {\n\
                var it = [1, 'b'].values(), a = it.next(); f(a); print(show(a)); print(show(it.next()), show(it.next())); });\n\
              ['value', 'done'].forEach(function (k) { Object.defineProperty(P0, k, { __proto__: null, configurable: true, set: function () { print('set', k); } }); }); print(show([3].values().next()), show(new Map().keys().next()));\n\
              ['value', 'done'].forEach(function (k) { Object.defineProperty(P0, k, { __proto__: null, value: 'ro', writable: false }); }); print(show([4].values().next()), show(new Set([5]).values().next())); delete P0.value; delete P0.done;\n\
              Object.freeze(P0); print(show([6].values().next()), show('s'.matchAll(/s/g).next()));",
        spec: None,
    },
    // ---- promise-resolve ----
    Case {
        path: "promise-resolve",
        name: "Promise.resolve of a promise, a value, thenables; Promise.reject; await, finally, \
               try and all",
        src: "var out = []; var p = Promise.resolve(1);\n\
              out.push(Promise.resolve(p) === p);\n\
              Promise.resolve(2).then(function (v) { out.push('v' + v); });\n\
              Promise.resolve({ then: function (r) { out.push('then'); r(3); } }).then(function (v) { out.push('t' + v); });\n\
              var t = {}; Object.defineProperty(t, 'then', { get: function () { throw 'bad'; } }); Promise.resolve(t).then(null, function (e) { out.push('g' + e); });\n\
              Promise.reject(4).then(null, function (e) { out.push('r' + e); });\n\
              (async function () { out.push('a' + await 5 + await p + await { then: function (r) { r(6); } }); })();\n\
              Promise.resolve(7).finally(function () { out.push('fin'); }).then(function (v) { out.push('f' + v); });\n\
              Promise.try(function () { return 8; }).then(function (v) { out.push('try' + v); });\n\
              Promise.all([Promise.resolve(9), 10]).then(function (v) { out.push('all' + v.join('/')); });\n\
              Promise.resolve().then().then().then().then().then().then(function () { print(out.join()); });",
        spec: None,
    },
    Case {
        path: "promise-resolve",
        name: "the spec steps: a subclass, an own constructor getter, a getter and another value \
               on Promise.prototype, Promise.reject of a subclass and of a number",
        src: "var out = [];\n\
              class P extends Promise { constructor(ex) { out.push('P'); super(ex); } }\n\
              var p = Promise.resolve(1); var a = P.resolve(p); out.push(a !== p, a instanceof P);\n\
              var q = Promise.reject.call(P, 'x'); out.push(q instanceof P); q.then(null, function (e) { out.push('q' + e); });\n\
              var own = Promise.resolve(2), gets = 0; Object.defineProperty(own, 'constructor', { get: function () { gets++; return Promise; } }); out.push(Promise.resolve(own) === own, gets);\n\
              try { Promise.reject.call(1, 'y'); } catch (e) { out.push(e.name); }\n\
              Object.defineProperty(Promise.prototype, 'constructor', { get: function () { gets++; return Promise; }, configurable: true });\n\
              out.push(Promise.resolve(p) === p, gets);\n\
              Object.defineProperty(Promise.prototype, 'constructor', { value: Object, writable: true, configurable: true });\n\
              var r = Promise.resolve(p); out.push(r !== p);\n\
              Object.defineProperty(Promise.prototype, 'constructor', { value: Promise, writable: true, configurable: true });\n\
              r.then(function (v) { out.push('r' + v); });\n\
              Promise.resolve().then().then().then().then().then(function () { print(out.join()); });",
        spec: None,
    },
    // ---- promise-finally ----
    Case {
        path: "promise-finally",
        name: "finally of fulfilled, pending and rejected promises; a callback that gives a \
               number, an object, a promise and a thenable, and one that throws; a chain; await \
               in nested async functions",
        src: "var out = []; var t = Promise.resolve(); for (let i = 0; i < 24; i++) t = t.then(function () { out.push('t' + i); });\n\
              function show(n, p) { p.then(function (v) { out.push(n + '=' + v); }, function (e) { out.push(n + '!' + e); }); }\n\
              var later; var pend = new Promise(function (r) { later = r; });\n\
              show('a', Promise.resolve(1).finally(function () { out.push('fa' + arguments.length); return 5; }));\n\
              show('b', Promise.reject(2).finally(function () { out.push('fb'); }));\n\
              show('c', pend.finally(function () { out.push('fc'); })); t.then(function () { later(3); });\n\
              show('d', Promise.resolve(4).finally(function () { return { x: 1 }; }));\n\
              show('e', Promise.resolve(5).finally(function () { return Promise.reject('E'); }));\n\
              show('f', Promise.resolve(6).finally(function () { return { then: function (r) { out.push('then'); r(0); } }; }));\n\
              show('g', Promise.resolve(7).finally(function () { throw 'G'; }));\n\
              show('h', Promise.resolve(8).finally(Math.max).finally(5).finally(function () {}));\n\
              var o = { toString: function () { return 'O'; } }, po = Promise.resolve(o), n = 0; Object.defineProperty(o, 'then', { get: function () { out.push('get' + ++n); } });\n\
              po.finally(function () {}).then(function (v) { out.push('i=' + v); });\n\
              async function f(i) { if (i) await f(i - 1).finally(function () { out.push('f' + i); }); return i; }\n\
              show('j', f(3));\n\
              pend.then().then().then().then().then().then().then(function () { print(out.join()); });",
        spec: None,
    },
    Case {
        path: "promise-finally",
        name: "the spec steps: a subclass, an own then, a patched then and species path before \
               the call, in the callback and between the jobs, a value with a then",
        src: "var out = []; var then0 = Promise.prototype.then, P = Promise.prototype; var t = Promise.resolve(); for (let i = 0; i < 30; i++) t = then0.call(t, function () { out.push('t' + i); });\n\
              function show(n, p) { then0.call(p, function (v) { out.push(n + '=' + v); }, function (e) { out.push(n + '!' + (e.name || e)); }); }\n\
              function ctor() { Object.defineProperty(P, 'constructor', { get: function () { out.push('ctor'); return Promise; }, configurable: true }); }\n\
              function back() { P.then = then0; Object.defineProperty(P, 'constructor', { value: Promise, writable: true, configurable: true }); }\n\
              class Sub extends Promise {} var s = Sub.resolve(1).finally(function () {}); out.push(s instanceof Sub); show('a', s);\n\
              var own = Promise.resolve(2); own.then = function (x, y) { out.push('own'); return then0.call(this, x, y); }; show('b', own.finally(function () {}));\n\
              P.then = function (x, y) { out.push('P' + typeof y); return then0.call(this, x, y); }; show('c', Promise.resolve(3).finally(function () {})); back();\n\
              ctor(); show('d', Promise.resolve(4).finally(function () {})); back();\n\
              var o = {}, po = Promise.resolve(o); o.then = function (r) { out.push('then'); r('adopted'); }; show('e', po.finally(function () {}));\n\
              var bad = {}, pb = Promise.resolve(bad); Object.defineProperty(bad, 'then', { get: function () { out.push('get'); throw 'B'; } }); show('f', pb.finally(function () {}));\n\
              then0.call(t, function () {\n\
                show('g', Promise.resolve(6).finally(function () { var q = P.then; P.then = function (x, y) { out.push('Q' + typeof y); P.then = q; return then0.call(this, x, y); }; }));\n\
                var u = Promise.resolve(); for (let i = 0; i < 8; i++) u = then0.call(u, function () { out.push('u' + i); });\n\
                then0.call(u, function () {\n\
                  show('h', Promise.resolve(7).finally(function () { then0.call(Promise.resolve(), ctor); }));\n\
                  var w = Promise.resolve(); for (let i = 0; i < 8; i++) w = then0.call(w, function () { out.push('w' + i); });\n\
                  then0.call(w, function () { back(); print(out.join()); });\n\
                });\n\
              });",
        spec: None,
    },
    // ---- json-number ----
    Case {
        path: "json-number",
        name: "int32 and double edges in a one-byte and a two-byte text, with a gap and a replacer",
        src: "var v = [0, -0, 2147483647, 2147483648, -2147483648, -2147483649, 4294967295, 1e21, 1e20, 1e-6, 1e-7, 5e-324, 1.7976931348623157e308, -1.5, 0.1, 900719925474099.25, NaN, Infinity];\n\
              for (var e = 1; e < 1e22; e *= 10) v.push(e - 1, e, -e, e + 1);\n\
              var out = [JSON.stringify(v), JSON.stringify(['\\u4e2d', v]), JSON.stringify({ a: v, b: 7 }, null, 1)];\n\
              out.push(JSON.stringify(v, function (k, x) { return typeof x === 'number' ? x / 3 : x; }), JSON.stringify({ 1: 2, a: 3.25 }, [1, 'a']), JSON.stringify(12), JSON.stringify(-0.5));\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "json-number",
        name: "number wrappers, raw JSON numbers, numbers from toJSON, random doubles that repeat",
        src: "var n = new Number(3); n.valueOf = function () { return 4.5; };\n\
              var out = [JSON.stringify([n, new Number(-7), JSON.rawJSON('1e1000'), { toJSON: function () { return 0.125; } }])];\n\
              var s = 1, a = []; function r() { s ^= s << 13; s ^= s >>> 17; s ^= s << 5; return s >>> 0; }\n\
              for (var i = 0; i < 60; i++) a.push(r() / 1000, r() / r(), r() * r(), r() - 2147483648, a[i] || 0);\n\
              out.push(JSON.stringify(a), JSON.stringify(a) === JSON.stringify(a.map(function (x) { return JSON.rawJSON(String(x)); })));\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- json-key-text ----
    Case {
        path: "json-key-text",
        name: "many objects of one shape: escapes, two-byte keys, accessors, symbols, a gap, undefined members",
        src: "var s = Symbol('s'), n = 0;\n\
              function make(i) { var o = { a: i, 'q\"\\n': 's' + i, u: undefined, '\\u4e2d': i, '\\ud800': null, '\\u00e9': true, '': [] }; o[s] = 1; Object.defineProperty(o, 'h', { value: 1, enumerable: false, configurable: true }); Object.defineProperty(o, 'g', { get: function () { n++; return this.a; }, enumerable: true, configurable: true }); o.z = { a: i, b: { a: -i } }; return o; }\n\
              var v = []; for (var i = 0; i < 6; i++) v.push(make(i));\n\
              var out = [JSON.stringify(v), JSON.stringify(v, null, 2), JSON.stringify(v, null, '\\u4e2d'), n];\n\
              class C { #p = 1; constructor(i) { this.x = i; this.y = this.#p; } } out.push(JSON.stringify([new C(1), new C(2), new C(3)]));\n\
              delete v[2].a; v[3]['q\"\\n'] = undefined; v[4].more = 1; Object.defineProperty(v[5], 'a', { enumerable: false });\n\
              out.push(JSON.stringify(v), JSON.stringify(v, ['a', 'q\"\\n']), JSON.stringify(v, function (k, x) { return k === 'z' ? undefined : x; }));\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "json-key-text",
        name: "user code in the walk of a shape that has a text: the object, its shape and the table change",
        src: "var out = [], log = [];\n\
              function make(i, f) { return { a: i, b: { toJSON: function (k) { log.push(k + i); if (f) f(this); return i; } }, c: i, d: 'd' }; }\n\
              function run(f) { var v = [make(0), make(1), make(2)], o = make(3, function () { f(o); }); v.push(o, make(4)); for (var r = 0; r < 2; r++) { try { out.push(JSON.stringify(v)); } catch (e) { out.push(e.name); } } }\n\
              run(function (o) { delete o.c; }); run(function (o) { o.c = 'new'; o.e = 1; }); run(function (o) { o.x = 1; delete o.x; o.d = 'again'; });\n\
              run(function (o) { Object.defineProperty(o, 'c', { get: function () { return 'got'; } }); }); run(function (o) { Object.defineProperty(o, 'd', { enumerable: false }); });\n\
              run(function (o) { Object.setPrototypeOf(o, { c: 'proto' }); delete o.c; }); run(function (o) { out.push(JSON.stringify([make(7), make(8), make(9)])); });\n\
              run(function (o) { for (var i = 0; i < 40; i++) { var x = { a: 1 }; x['k' + i] = 1; JSON.stringify([x, x]); } }); run(function (o) { throw new RangeError('x'); }); run(function (o) { o.c = o; });\n\
              print(out.join('|'), log.join());",
        spec: None,
    },
    // ---- json-no-tojson ----
    Case {
        path: "json-no-tojson",
        name: "toJSON that comes and goes between the calls: on the object, a class, the realm's prototypes, a getter, a new prototype",
        src: "var out = [], n = 0, OP = Object.prototype, AP = Array.prototype;\n\
              class B { constructor(i) { this.i = i; } } class D extends B {}\n\
              function all() { var v = []; for (var i = 0; i < 4; i++) v.push({ a: i, b: [i, [i]] }, new D(i), [{ c: i }], Object.create(null), Object.create({ z: 1 })); return v; }\n\
              var v = all(); function go() { var s; try { s = JSON.stringify(v); } catch (e) { s = e.name; } out.push(s, n); n = 0; }\n\
              function tj(k) { n++; return typeof this + k; }\n\
              go(); [OP, AP, B.prototype, D.prototype, v[0], v[2], Object.getPrototypeOf(v[4])].forEach(function (p) { p.toJSON = tj; go(); delete p.toJSON; go(); p.toJSON = 3; go(); delete p.toJSON; });\n\
              [OP, AP, B.prototype].forEach(function (p) { Object.defineProperty(p, 'toJSON', { get: function () { n++; return undefined; }, configurable: true }); go(); delete p.toJSON; go(); });\n\
              Object.setPrototypeOf(B.prototype, { toJSON: tj }); go(); Object.setPrototypeOf(B.prototype, new Proxy({}, { get: function (t, k) { n += String(k).length; return undefined; } })); go(); Object.setPrototypeOf(B.prototype, null); go();\n\
              Object.setPrototypeOf(AP, { toJSON: tj }); go(); Object.setPrototypeOf(AP, OP); go(); for (var i = 0; i < 9; i++) { OP['x' + i] = i; go(); delete OP['x' + i]; } go();\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "json-no-tojson",
        name: "toJSON that user code adds or deletes in the walk; other kinds, wrappers and a replacer",
        src: "var out = [], OP = Object.prototype, AP = Array.prototype;\n\
              function go(f, r) { var v = []; for (var i = 0; i < 3; i++) v.push({ a: i, b: [] }); v.push({ get g() { f(v); return { h: 1 }; } }); for (i = 0; i < 3; i++) v.push({ a: i, b: [i] }); try { out.push(JSON.stringify(v, r), JSON.stringify(v, r)); } catch (e) { out.push(e.name); } delete OP.toJSON; delete AP.toJSON; }\n\
              function name(k) { return 'J' + k; } function pass(k, x) { return x; }\n\
              go(function () {}); go(function () { OP.toJSON = name; }); go(function () { AP.toJSON = name; }); go(function (v) { v[5].toJSON = name; }); go(function (v) { v[5].b.toJSON = name; }); go(function (v) { Object.setPrototypeOf(v[6], { toJSON: name }); });\n\
              go(function () { OP.toJSON = name; }, pass); go(function () { OP.toJSON = function () { delete OP.toJSON; return 'once'; }; }); go(function () { throw new RangeError('x'); });\n\
              BigInt.prototype.toJSON = function () { return 'big' + this; }; go(function (v) { v[4].a = 5n; }); delete BigInt.prototype.toJSON; go(function (v) { v[4].a = 5n; });\n\
              Number.prototype.toJSON = name; out.push(JSON.stringify([1, new Number(2), { a: 3 }])); delete Number.prototype.toJSON;\n\
              class L extends Array { toJSON() { return this.length; } } out.push(JSON.stringify([L.of(1, 2), L.of(3), [4], new Date(0), function () {}, (function () { return arguments; })(5), new Map(), new Uint8Array(2)]));\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- noelem-push, noelem-store, noelem-read (E1 NOELEM-SCOPED) ----
    Case {
        path: "noelem-push",
        name: "push after a Proxy became a prototype",
        src: "({ __proto__: new Proxy({}, {}) });\n\
              var a = [], d = [0.5], o = ['x'], h = [0, , 2], r = [];\n\
              for (var i = 0; i < 20; i++) { r.push(a.push(i)); d.push(i + 0.25, i); o.push({ k: i }, 'y', i); h.push(i); }\n\
              print(r.join(), a.join(), d.join(), o.length, o[1].k, o[2], o[58].k, h.join(), 1 in h);\n\
              var n = Object.preventExtensions([1]), f = Object.freeze([1]), l = [1];\n\
              Object.defineProperty(l, 'length', { writable: false });\n\
              [n, f, l].forEach(function (x) { try { x.push(2); } catch (e) { print(e.name, x.length); } });\n\
              class A extends Array {} var s = new A(); s.push(1, 2); print(s.join(), s.length, a.push());",
        spec: None,
    },
    Case {
        path: "noelem-push",
        name: "push with an index setter, a read-only index and a new prototype on the chain",
        src: "({ __proto__: new Proxy({}, {}) });\n\
              var log = [], a = [0, 1], b = [0], c = [];\n\
              for (var i = 0; i < 4; i++) c.push(i);\n\
              Object.defineProperty(Array.prototype, 2, { set: function (v) { log.push('set' + v); }, configurable: true });\n\
              Object.defineProperty(Object.prototype, 5, { value: 'ro', writable: false, configurable: true });\n\
              var r = [a.push(7), b.push(8, 9, 10), c.push(11), a.hasOwnProperty(2), b.hasOwnProperty(2)].join();\n\
              try { [0, 1, 2, 3, 4].push(1); } catch (x) { r += ' ' + x.name; }\n\
              delete Array.prototype[2]; delete Object.prototype[5];\n\
              r += ' ' + a.push(12);\n\
              Object.setPrototypeOf(Array.prototype, { set 0(v) { log.push('proto' + v); } });\n\
              var e = []; r += ' ' + e.push(13) + e.hasOwnProperty(0);\n\
              print(r, log.join(), a.join(), b.join(), c.join());",
        spec: None,
    },
    Case {
        path: "noelem-store",
        name: "stores of missing elements after a Proxy became a prototype",
        src: "({ __proto__: new Proxy({}, {}) });\n\
              function put(a, i, v) { a[i] = v; return a.length; }\n\
              var p = [], d = [0.5], h = new Array(12), o = {}, q = Object.create(Array.prototype), z = Object.create(null), r = [];\n\
              for (var i = 0; i < 20; i++) { put(p, p.length, i); put(d, d.length, i + 0.25); o[i] = i; q[i] = i; z[i] = i; }\n\
              for (var i = 11; i >= 0; i -= 2) r.push(put(h, i, i * 3));\n\
              r.push(put(p, 25, 1), put(p, 21, 2), put(p, 5000000, 3));\n\
              var n = Object.preventExtensions([1, , 3]), m = Object.preventExtensions({ 0: 1 });\n\
              r.push(put(n, 1, 2), put(n, 3, 2)); m[1] = 2;\n\
              print(r.join(), p.slice(0, 30).join(), d.join(), h.join(), n.join(), m[1], 1 in m, 1 in n);\n\
              print(Object.keys(o).join(), Object.keys(q).join(), q.length, Object.keys(z).join());",
        spec: None,
    },
    Case {
        path: "noelem-store",
        name: "stores with an index key on a prototype, added in a warm loop",
        src: "({ __proto__: new Proxy({}, {}) });\n\
              function put(a, i, v) { a[i] = v; return a.length; } function sput(a, i, v) { 'use strict'; a[i] = v; return a.length; }\n\
              var log = [], a = [], h = new Array(12), o = {}, r = [];\n\
              for (var i = 0; i < 12; i++) {\n\
                if (i === 6) Object.defineProperty(Array.prototype, 7, { set: function (v) { log.push('set' + v); }, configurable: true });\n\
                if (i === 8) Object.defineProperty(Object.prototype, 9, { value: 'ro', writable: false, configurable: true });\n\
                put(a, i, i); put(h, i, i); o[i] = i;\n\
              }\n\
              try { sput([], 9, 1); } catch (x) { r.push(x.name); } try { sput({}, 9, 1); } catch (x) { r.push(x.name); }\n\
              r.push(7 in a, a.hasOwnProperty(7), h.hasOwnProperty(7), o.hasOwnProperty(7), a[9], o[9], h[9]);\n\
              delete Array.prototype[7]; delete Object.prototype[9]; put(a, 7, 'x'); put(a, 12, 'y');\n\
              print(r.join(), log.join(), a.join(), h.join(), Object.keys(o).join());",
        spec: None,
    },
    Case {
        path: "noelem-read",
        name: "reads of holes after a Proxy became a prototype",
        src: "({ __proto__: new Proxy({}, {}) });\n\
              var h = [0, , 2, , 4], o = { 0: 1 }, s = Object('ab'), r = [];\n\
              class A extends Array {} var x = new A(3); x[1] = 5;\n\
              for (var i = 0; i < 8; i++) r.push(h[i], i in h, o[i], i in o, s[i], i in s, x[i], i in x);\n\
              print(r.join());\n\
              print([1, , 3].map(function (v) { return v * 2; }).join(), [, 1].indexOf(undefined), [, 1].includes(undefined), [3, , 1].sort().join(), Object.keys(h).join());",
        spec: None,
    },
    Case {
        path: "noelem-read",
        name: "reads of holes with a value and a getter at index keys of the prototypes",
        src: "({ __proto__: new Proxy({}, {}) });\n\
              var h = [0, , 2, , 4], o = { 0: 1 }, r = [], n = 0;\n\
              function go() { for (var i = 0; i < 8; i++) r.push(h[i], i in h, o[i], i in o); r.push('|'); }\n\
              go(); Array.prototype[1] = 'a1'; go();\n\
              Object.defineProperty(Object.prototype, 3, { get: function () { n++; return this === h ? 'h' : 'o'; }, configurable: true }); go();\n\
              delete Array.prototype[1]; delete Object.prototype[3]; go();\n\
              Object.setPrototypeOf(Array.prototype, { 6: 'six' }); go();\n\
              Object.setPrototypeOf(Array.prototype, null); go();\n\
              print(r.join.call === undefined, Array.prototype.join.call(r, ','), n);",
        spec: None,
    },
    // ---- for-in-keys ----
    Case {
        path: "for-in-keys",
        name: "loops over one shape: the keys, nested loops, and changes in the loop",
        src: "var out = [];\n\
              function P(a, b, c) { this.a = a; this.b = b; this.c = c; }\n\
              function ks(o, f) { var r = []; for (var k in o) { r.push(k); if (f) f(o, k); } out.push(r.join()); }\n\
              function go(f) { for (var i = 0; i < 3; i++) ks(new P(i, 2, 3), f); }\n\
              go(); go(function (o, k) { if (k === 'a') delete o.b; }); go(function (o, k) { if (k === 'a') { delete o.b; o.b = 9; } });\n\
              go(function (o, k) { if (k === 'a') o.d = 1; }); go(function (o, k) { if (k === 'a') o[0] = 1; }); go(function (o, k) { delete o[k]; });\n\
              go(function (o, k) { if (k === 'b') Object.defineProperty(o, 'c', { enumerable: false }); }); go(function (o, k) { if (k === 'a') Object.freeze(o); });\n\
              go(function (o, k) { if (k === 'a') Object.setPrototypeOf(o, { c: 1, z: 2 }); if (k === 'b') delete o.c; }); go(function (o) { ks(o); });\n\
              go(function (o, k) { if (k === 'a') { for (var q in o) delete o[q]; } }); go();\n\
              for (var i = 0; i < 3; i++) { ks({}); ks({ x: 1 }); ks(Object.defineProperty({ h: 1, v: 2 }, 'h', { enumerable: false })); ks({ get g() { return 1; }, [Symbol.iterator]: 1, m() {} }); }\n\
              for (var i = 0; i < 3; i++) { var e = new P(1, 2, 3); if (i) e[i] = 1; e['-1'] = 2; ks(e); delete e[1]; delete e[2]; ks(e); ks(Object.create(e)); }\n\
              var lit = []; for (var i = 0; i < 4; i++) { var t = { p: 1, q: 'x' }; for (var k in t) lit.push(k + t[k]); } out.push(lit.join());\n\
              function* g(o) { for (var k in o) yield k; } var g1 = g(new P(1, 2, 3)), g2 = g(new P(1, 2, 3)); out.push(g1.next().value, g2.next().value, g1.next().value, [...g2].join(), [...g1].join());\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "for-in-keys",
        name: "a prototype that changes after the first loop",
        src: "var out = [], O = Object.prototype;\n\
              function ks(o) { var r = []; for (var k in o) r.push(k); out.push(r.join()); }\n\
              function mk() { function C() { this.a = 1; this.b = 2; } var B = {}; C.prototype = Object.create(B); return { C: C, B: B }; }\n\
              function run(change) { var m = mk(); ks(new m.C()); ks(new m.C()); change(m.C.prototype, m.B, new m.C()); ks(new m.C()); ks(new m.C()); }\n\
              run(function (p) { p.x = 1; }); run(function (p, b) { b.y = 1; b.a = 2; }); run(function (p) { p[3] = 1; }); run(function (p, b) { b[1] = 1; });\n\
              run(function (p) { Object.setPrototypeOf(p, { s: 1 }); }); run(function (p, b) { Object.setPrototypeOf(b, null); });\n\
              run(function (p) { Object.defineProperty(p, 'h', { value: 1, configurable: true }); }); run(function (p, b) { Object.defineProperty(b, 'h', { value: 1, configurable: true }); Object.defineProperty(b, 'h', { enumerable: true }); });\n\
              run(function (p) { Object.setPrototypeOf(p, new Proxy({ px: 1 }, {})); }); run(function (p) { Object.setPrototypeOf(p, ['e']); }); run(function (p, b, o) { ks(p); p.own = 1; ks(p); ks(o); });\n\
              run(function () { O.top = 1; }); delete O.top; run(function () { O[7] = 1; }); delete O[7]; run(function () { Object.defineProperty(O, 'top', { value: 1, configurable: true }); }); delete O.top;\n\
              run(function (p) { p.x = 1; ks(Object.create(p)); delete p.x; }); run(function (p) { p.constructor = 1; });\n\
              class A { constructor() { this.m = 1; } f() {} } class D extends A { constructor() { super(); this.n = 2; } g() {} } for (var i = 0; i < 3; i++) ks(new D()); D.prototype.g = 1; ks(new D()); A.prototype.z = 1; ks(new D());\n\
              for (var i = 0; i < 3; i++) { ks(Object.assign(Object.create(null), { n: 1 })); ks('ab'); ks([1, , 2]); ks(new String('xy')); ks(function () {}); ks(5); ks(null); }\n\
              var many = []; for (var i = 0; i < 200; i++) { var w = {}; w['k' + i] = 1; w.z = 2; many.push(w); } for (var j = 0; j < 2; j++) { var n = 0; for (var i = 0; i < 200; i++) for (var k in many[i]) n += k.length; out.push(n); }\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "for-in-keys",
        name: "prototypes with enumerable keys: each change, between two loops and at each key",
        src: "var out = [], O = Object.prototype, D = Object.defineProperty, S = Object.setPrototypeOf, hidden = { value: 1, configurable: true, writable: true };\n\
              function ks(o, f) { var r = []; for (var k in o) { r.push(k); if (f) f(o, k); } out.push(r.join()); }\n\
              function mk() { var B = { z: 1, y: 2, a: 3 }, M = Object.create(B); M.b = 0; M.m = 1; D(M, 'h', hidden); function C() { this.a = 1; this.b = 2; } C.prototype = M; return { C: C, M: M, B: B }; }\n\
              var edits = [\n\
                function () {}, function (o) { delete o.a; }, function (o) { delete o.b; }, function (o) { delete o.b; o.b = 1; }, function (o) { o.n = 1; }, function (o) { o[0] = 1; }, function (o) { D(o, 'b', { enumerable: false }); },\n\
                function (o) { D(o, 'z', hidden); }, function (o) { D(o, 'm', hidden); }, function (o) { S(o, { m: 1, w: 2 }); }, function (o) { S(o, null); }, function (o) { Object.freeze(o); }, function (o) { S(o, new Proxy({ z: 1, px: 2 }, {})); },\n\
                function (o, M) { delete M.m; }, function (o, M) { delete M.b; }, function (o, M) { delete M.m; M.m = 2; }, function (o, M) { M.n = 1; }, function (o, M) { D(M, 'n', hidden); }, function (o, M) { D(M, 'm', { enumerable: false }); }, function (o, M) { D(M, 'h', { enumerable: true }); },\n\
                function (o, M) { D(M, 'z', hidden); }, function (o, M) { M[1] = 1; }, function (o, M) { S(M, { q: 1, m: 2 }); }, function (o, M) { S(M, null); }, function (o, M) { S(M, ['e']); }, function (o, M) { S(M, new Uint8Array(2)); }, function (o, M) { S(M, new Proxy({ z: 1, px: 2 }, {})); }, function (o, M) { M.m = 7; }, function (o, M) { D(M, 'm', { get: function () { return 1; } }); },\n\
                function (o, M, B) { delete B.z; }, function (o, M, B) { delete B.z; delete B.y; }, function (o, M, B) { delete B.a; }, function (o, M, B) { B.n = 1; }, function (o, M, B) { B.h = 1; }, function (o, M, B) { D(B, 'z', { enumerable: false }); }, function (o, M, B) { B[2] = 1; }, function (o, M, B) { S(B, { w: 1, z: 2 }); }, function (o, M, B) { S(B, null); }, function (o, M, B) { S(B, new Proxy({ px: 1 }, {})); }, function (o, M, B) { Object.freeze(B); }, function (o, M, B) { B[Symbol.iterator] = 1; },\n\
                function (o, M, B) { for (var i = 0; i < 40; i++) B['d' + i] = i; for (i = 0; i < 40; i++) delete B['d' + i]; delete B.y; }, function () { O.top = 1; }, function () { O[5] = 1; }, function () { D(O, 'z', hidden); }, function (o, M, B) { ks(o); ks(M); ks(B); delete B.z; ks(o); }];\n\
              edits.forEach(function (e, i) { ['between', 'a', 'b', 'm', 'z', 'y'].forEach(function (at) {\n\
                var c = mk(), C = c.C; out.push(i + ' ' + at + ':'); ks(new C()); ks(new C()); if (at === 'between') { var o = new C(); e(o, c.M, c.B); ks(o); ks(o); }\n\
                ks(new C(), function (o, k) { if (k === at) e(o, c.M, c.B); }); ks(new C()); ks(new C()); delete O.top; delete O[5]; delete O.z; ks(new C()); }); });\n\
              O.top = 1; for (var i = 0; i < 3; i++) { ks({ a: 1, b: 2 }); ks({}); ks({ top: 5, c: 1 }); ks(D({ c: 1 }, 'top', hidden)); ks([7]); ks(function () {}); ks('x'); ks(new Date(0)); } delete O.top; ks({ a: 1, b: 2 });\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "for-in-keys",
        name: "a proxy trap that changes the chain during the key walk",
        src: "var out = [], O = Object.prototype, S = Object.setPrototypeOf;\n\
              function ks(o) { var r = []; for (var k in o) r.push(k); return r.join(); }\n\
              var edits = [\n\
                function (M) { S(M, O); M.x = 1; M.y = 2; }, function (M) { S(M, null); }, function (M) { S(M, null); delete M.m; }, function (M) { S(M, { q: 1 }); },\n\
                function (M, B) { S(B, O); }, function (M, B) { S(B, null); B.x = 1; }, function (M, B) { S(M, O); S(M, B); S(B, O); }, function (M, B, o) { S(o, { w: 1 }); }, function (M, B, o) { o.n = 1; S(B, O); }, function (M) { M.n = 1; }];\n\
              edits.forEach(function (e, i) { ['ownKeys', 'getOwnPropertyDescriptor', 'getPrototypeOf'].forEach(function (trap) { [false, true].forEach(function (key) {\n\
                var o, left = 1, M = key ? { m: 1 } : {}, B = key ? { b: 1 } : {};\n\
                function hit(t) { if (t === trap && left-- > 0) e(M, B, o); }\n\
                var P = new Proxy({}, { ownKeys: function () { hit('ownKeys'); return ['x']; }, getPrototypeOf: function () { hit('getPrototypeOf'); return null; },\n\
                  getOwnPropertyDescriptor: function () { hit('getOwnPropertyDescriptor'); return { value: 1, enumerable: true, configurable: true }; } });\n\
                S(M, B); S(B, P); function C() { this.a = 1; } C.prototype = M; var r = [];\n\
                for (var j = 0; j < 4; j++) { o = new C(); r.push(ks(o)); } out.push(i + ' ' + trap + ' ' + key + ': ' + r.join(' | ') + ' x' + ('x' in new C())); }); }); });\n\
              print(out.join('\\n'));",
        spec: None,
    },
    // ---- string-pieces ----
    Case {
        path: "string-pieces",
        name: "split by a string, by the empty string, with limits, and more than 64 pieces",
        src: r##"var out = [], w = '\u0100', B = 'ab,'.repeat(50) + 'z', W = B + w;
              function show(a) { out.push(a.length, JSON.stringify(a.slice(0, 5)), JSON.stringify(a.slice(-3)), Object.keys(a).length); return a; }
              var S = ['', 'a', 'ab', 'a,b,,c,', ',', 'x' + w + ',y' + w, B, W, 'pre,' + 'q'.repeat(30) + ',post'];
              var P = [',', '', 'ab', w, ',,', 'nope', undefined, null, 'x'.repeat(40)];
              var at = 0, STEP = 1; for (var s of S) for (var p of P) for (var l of [undefined, 0, 1, 3, 64, 65, -1, 4294967297, '2']) if (at++ % STEP === 0) show(s.split(p, l));
              var a = show(B.split(',')); a.push(1.5, {}); a[1] = 7; a.length = 60; show(a); show(a.map(String)); show(a.concat(B.split('')));
              var rope = ''; for (var i = 0; i < 70; i++) rope += i + ';'; show(rope.split(';')); show((rope + w).split(''));
              Object.defineProperty(Array.prototype, 3, { set: function () { out.push('setter'); }, configurable: true }); show('a,b,c,d,e'.split(',')); delete Array.prototype[3];
              var o = { toString: function () { out.push('sep'); return ','; } }; show('a,b'.split(o, { valueOf: function () { out.push('lim'); return 1; } }));
              out.push(JSON.stringify([{ a: [1] }, { a: 2 }, { a: 3 }])); print(out.join('\n'));"##,
        spec: None,
    },
    Case {
        path: "string-pieces",
        name: "replace and replaceAll with a string pattern",
        src: r##"var out = [], w = '\u0100', S = ['', 'aXbXc', 'X', 'XXX', w + 'X' + w, 'aX'.repeat(70), 'abc'.repeat(8) + 'X' + 'def'.repeat(8), 'a' + w];
              var R = ['', 'X', '-', w, '[$&]', '$$', "$`|$'", '$1$0$<x>$', undefined, null, 5, function (m, i, s) { return m + i + s.length; }, function () { return w; }, function () { return { toString: function () { return 'T'; } }; }];
              var at = 0, STEP = 1; for (var s of S) for (var p of ['X', '', 'XX', 'aX', w, 'bc']) for (var r of R) if (at++ % STEP === 0) out.push(JSON.stringify(s.replace(p, r)), JSON.stringify(s.replaceAll(p, r)));
              var log = []; function t(n, v) { return { toString: function () { log.push(n); return v; } }; }
              out.push(String.prototype.replace.call(t('s', 'aXb'), t('p', 'X'), t('r', '$&$&')), String.prototype.replaceAll.call(t('s', 'aXbX'), t('p', 'X'), t('r', 'q')), log.join());
              var rope = ''; for (var i = 0; i < 90; i++) rope += 'X' + i; out.push(rope.replaceAll('X', '..'), rope.replaceAll('X', function (m, i) { if (i === 70) rope = ''; return i + w; }), 'ab'.concat(1, null, 'cd'.repeat(9), w), ''.concat());
              try { 'aXb'.replaceAll('X', function () { throw new Error('cb'); }); } catch (e) { out.push(e.message); }
              print(out.join('\n'));"##,
        spec: None,
    },
    // ---- regexp-direct ----
    Case {
        path: "regexp-direct",
        name: "each operation on patterns, flags and subjects: the result, lastIndex, the static values",
        src: r##"var out = [], w = '\u0100', P = ['a', '(a)(b)?', '', '(?:)', '$', '^', 'b*', '(?=b)', '(?<=a)', 'x|()', '(?<n>a)|(?<m>b)', '.', '\\b', '[^,]+', '(\\w)(\\d)?,', '\\ud83d'], F = ['', 'g', 'y', 'gy', 'u', 'gu', 'd', 'gdi', 'yu', 'gv'];
              var S = ['', 'a', 'ab', 'xaab,b1,', 'bbb', 'A,' + w + 'a', '\ud83d\ude00a\ud83d\ude00', 'zz' + 'ab'.repeat(20)];
              function st() { return [RegExp.input, RegExp.lastMatch, RegExp.lastParen, RegExp.leftContext, RegExp.rightContext, RegExp.$1, RegExp.$2].map(function (x) { return x.length > 9 ? x.length : x; }).join('~'); }
              function v(x) { return x === undefined ? 'U' : Array.isArray(x) ? JSON.stringify(x) + (x.index === undefined ? '' : '@' + x.index + (x.input === undefined) + JSON.stringify(x.groups) + (x.indices ? JSON.stringify(x.indices) + JSON.stringify(x.indices.groups) : '')) + Object.keys(x).length : JSON.stringify(x); }
              function cb() { return '<' + Array.prototype.map.call(arguments, function (x) { return x === undefined ? 'U' : typeof x === 'object' ? JSON.stringify(x) : String(x).length > 9 ? String(x).length : x; }).join('|') + '>'; }
              var O = [function (r, s) { return r.exec(s); }, function (r, s) { return r.test(s); }, function (r, s) { return s.match(r); }, function (r, s) { return s.search(r); }, function (r, s) { return s.split(r); }, function (r, s) { return s.split(r, 2); },
                function (r, s) { return s.replace(r, '#'); }, function (r, s) { return s.replace(r, "[$1$&$2$`$'$$$<n>]"); }, function (r, s) { return s.replace(r, cb); }, function (r, s) { return s.replaceAll(r, w); }, function (r, s) { var q = []; for (var m of s.matchAll(r)) q.push(v(m)); return q; },
                function (r, s) { return r[Symbol.replace](s, '$2-'); }, function (r, s) { return r[Symbol.match](s); }, function (r, s) { return r[Symbol.split](s, 1); }, function (r, s) { return r[Symbol.search](s); }];
              var at = 0, STEP = 17; for (var f of F) for (var p of P) { var r; try { r = new RegExp(p, f); } catch (e) { continue; } for (var s of S) { if (at++ % STEP) continue; var line = []; for (var li of [0, 1, 40]) for (var o of O) { r.lastIndex = li; /q(q)/.exec('qq'); var x; try { x = v(o(r, s)); } catch (e) { x = e.name + e.message; } line.push(x + '^' + r.lastIndex + st()); } out.push(line.join(' ')); } }
              out.push(JSON.stringify([{ a: [1] }, { a: 2 }, { a: 3 }])); var h = 0, all = out.join('\n'); for (var i = 0; i < all.length; i++) h = (h * 31 + all.charCodeAt(i)) | 0; print(all.length, h, all.slice(0, 20000));"##,
        spec: None,
    },
    Case {
        path: "regexp-direct",
        name: "user code that changes the RegExp or its prototype between the steps",
        src: r##"var out = [], RP = RegExp.prototype, log = [];
              function v(x) { return Array.isArray(x) ? JSON.stringify(x) + x.index : String(x); }
              var at = 0, STEP = 1; function run(n, f) { if (at++ % STEP) return; log = []; var x; try { x = v(f()); } catch (e) { x = e.name + ': ' + e.message; } out.push(n + ' ' + x + ' ' + log.join()); }
              function swap(o, k, d, f) { var old = Object.getOwnPropertyDescriptor(o, k); Object.defineProperty(o, k, d); try { f(); } finally { if (old) Object.defineProperty(o, k, old); else delete o[k]; } }
              function ops(t, mk) { ['g', ''].forEach(function (fl) { var n = t + '/' + fl; run(n + ' exec', function () { return mk(fl).exec('xabab'); }); run(n + ' test', function () { return mk(fl).test('xabab'); }); run(n + ' match', function () { return 'xabab'.match(mk(fl)); }); run(n + ' search', function () { return 'xabab'.search(mk(fl)); });
                run(n + ' split', function () { return 'xabab'.split(mk(fl)); }); run(n + ' replace', function () { return 'xabab'.replace(mk(fl), '<$1>'); }); run(n + ' fn', function () { return 'xabab'.replace(mk(fl), function (m, a, i) { return i; }); }); run(n + ' all', function () { return 'xabab'.replaceAll(mk(fl), 'q'); }); run(n + ' matchAll', function () { return Array.from('xabab'.matchAll(mk(fl)), v); }); }); }
              function mk(f) { return new RegExp('(a)b', f); }
              ops('plain', mk);
              ops('own exec', function (f) { var r = mk(f); r.exec = function (s) { log.push('exec' + this.lastIndex); return RP.exec.call(this, s); }; return r; });
              ops('own flags', function (f) { var r = mk(f); Object.defineProperty(r, 'flags', { get: function () { log.push('flags'); return f; } }); return r; });
              ops('own prop', function (f) { var r = mk(f); r.foo = 1; return r; });
              ops('own replace', function (f) { var r = mk(f); r[Symbol.replace] = function (s, x) { log.push('rep'); return s + x; }; r[Symbol.match] = undefined; return r; });
              ops('frozen', function (f) { return Object.freeze(mk(f)); });
              ops('read-only', function (f) { var r = mk(f); Object.defineProperty(r, 'lastIndex', { value: 1, writable: false }); return r; });
              ops('object lastIndex', function (f) { var r = mk(f); r.lastIndex = { valueOf: function () { log.push('li'); return 2; } }; return r; });
              ops('float lastIndex', function (f) { var r = mk(f); r.lastIndex = 1.5; return r; });
              ops('negative lastIndex', function (f) { var r = mk(f); r.lastIndex = -3; return r; });
              ops('null proto', function (f) { var r = mk(f); Object.setPrototypeOf(r, null); return r; });
              class R extends RegExp { constructor(p, f) { super(p, f); log.push('new' + f); } exec(s) { log.push('sub'); return super.exec(s); } get flags() { log.push('fl'); return super.flags; } }
              ops('subclass', function (f) { return new R('(a)b', f); });
              ops('constructor', function (f) { var r = mk(f); r.constructor = { [Symbol.species]: R }; return r; });
              swap(RP, 'constructor', { value: { [Symbol.species]: R } }, function () { ops('proto constructor', mk); });
              swap(RegExp, Symbol.species, { get: function () { log.push('species'); return R; } }, function () { ops('species', mk); });
              swap(RP, 'exec', { value: function (s) { log.push('pexec'); return log.length > 3 ? null : { 0: 'ab', index: 1, length: 2, 1: 'z' }; } }, function () { ops('proto exec', mk); });
              swap(RP, 'exec', { value: 5 }, function () { ops('exec 5', mk); });
              ['match', 'matchAll', 'replace', 'search', 'split'].forEach(function (k) { swap(RP, Symbol[k], { value: function (s, x) { log.push('S' + k); return 'r' + s; } }, function () { ops('proto ' + k, mk); }); swap(RP, Symbol[k], { get: function () { log.push('G' + k); return undefined; } }, function () { ops('get ' + k, mk); }); swap(RP, Symbol[k], { value: null }, function () { ops('null ' + k, mk); }); });
              ['flags', 'global', 'unicode', 'sticky', 'ignoreCase', 'hasIndices'].forEach(function (k) { swap(RP, k, { get: function () { log.push(k); return k === 'flags' ? 'i' : false; } }, function () { ops('proto ' + k, mk); }); });
              ops('after', mk);
              function tv(r, f) { return { toString: function () { f(r); return '[$&$1]'; } }; }
              function each(n, f) { ['g', '', 'y', 'gy'].forEach(function (fl) { run(n + '/' + fl, function () { var r = mk(fl); r.lastIndex = 1; var x = 'xabab'.replace(r, tv(r, f)); return x + r.lastIndex; }); run(n + ' cb/' + fl, function () { var r = mk(fl), k = 0; r.lastIndex = 1; var x = 'xabab'.replace(r, function (m, a, i) { log.push(RegExp.$1 + RegExp.leftContext); if (!k++) f(r); return m + i; }); return x + r.lastIndex; }); run(n + ' this/' + fl, function () { var r = mk(fl); r.lastIndex = 1; return String.prototype.replace.call({ toString: function () { f(r); return 'xabab'; } }, r, '-') + r.lastIndex; });
                run(n + ' lim/' + fl, function () { var r = mk(fl); return 'xabab'.split(r, { valueOf: function () { f(r); return 3; } }); }); run(n + ' arg/' + fl, function () { var r = mk(fl); return v(r.exec(tv(r, f))) + r.test(tv(r, f)) + r.lastIndex; }); }); }
              each('lastIndex', function (r) { r.lastIndex = 3; }); each('exec', function (r) { r.exec = function () { log.push('x'); return null; }; }); each('flags', function (r) { Object.defineProperty(r, 'flags', { value: '' }); });
              each('compile', function (r) { r.compile('b', 'g'); }); each('replace', function (r) { r[Symbol.replace] = function () { return 'Z'; }; }); each('match it', function (r) { 'qab'.replace(/(q)(a)b/g, function () { return ''; }); r.test('ab'); }); each('proto', function (r) { Object.setPrototypeOf(r, {}); }); each('throw', function (r) { throw new RangeError('user'); });
              run('uncompiled', function () { return 'ab'.split(/(b)/, 0); }); run('not a string', function () { return String.prototype.match.call(12321, /2/g); }); run('bad this', function () { return RP.exec.call({}, 'a'); }); run('no this', function () { return String.prototype.replace.call(null, /a/, ''); });
              run('iterator', function () { var it = 'aab'.matchAll(/a/g), P = Object.getPrototypeOf(it), a = it.next().value.index; RP.exec = (function (o) { return function (s) { log.push('late' + this.lastIndex); return o.call(this, s); }; })(RP.exec); return a + JSON.stringify(it.next()) + JSON.stringify(it.next()) + JSON.stringify(it.next()); });
              out.push(JSON.stringify([{ a: [1] }, { a: 2 }, { a: 3 }])); print(out.join('\n'));"##,
        spec: None,
    },
    // ---- regexp-batch ----
    Case {
        path: "regexp-batch",
        name: "63 to 129 matches: empty ones, code points, captures, templates, functions, names",
        src: r##"var out = [], w = '\u0100', e = '\ud83d\ude00';
              function h(x) { var s = typeof x === 'string' ? x : JSON.stringify(x), n = 0; for (var i = 0; i < s.length; i++) n = (n * 31 + s.charCodeAt(i)) | 0; return s.length + ':' + n + s.slice(-20); }
              var at = 0, STEP = 3; for (var n of [63, 64, 65, 129]) for (var u of ['a1', 'ab,', e, w + 'a', 'a' + e]) { var s = u.repeat(n);
                for (var r of [/a/g, /(a)(.)?/g, /(?:)/g, /(?:)/gu, /./g, /./gu, /b*/g, /[^,]+/g, /(?<k>a)(?<z>q)?/g, /a/gy, /(?=a)/g, /$/g, /\d/gu]) { if (at++ % STEP) continue; r.lastIndex = 7; var line = [r, n];
                  line.push(h(s.match(r)), r.lastIndex, h(s.replace(r, '')), h(s.replace(r, 'xy')), h(s.replace(r, w)), h(s.replace(r, '<$1$&$2>')), h(s.replace(r, '$<k>$$')), r.lastIndex, RegExp.lastMatch, RegExp.rightContext.length);
                  var k = 0; line.push(h(s.replace(r, function (m, a) { k++; return k + (a || '') + arguments.length; })), k, r.lastIndex, h(s.replaceAll(r, function () { return w; })), h(Array.from(s.matchAll(r), function (m) { return m.index + m[0]; })), h(s.split(r)), h(s.split(r, 65)), RegExp.lastMatch, RegExp.leftContext.length); out.push(line.join(' ')); } }
              var t = 'ab'.repeat(25); out.push(h(t.replace(/a/g, function (m, i) { return i === 0 ? t.replace(/b/g, function () { return 'q'; }).length : t.match(/ab/g).length; }))); 
              out.push(h(t.replace(/(a)(b)?(c)?(d)?(e)?(f)?(g)?(h)?(i)?(j)?(k)?/g, function () { return arguments.length + typeof arguments[11] + arguments[12]; })));
              try { t.replace(/a/g, function (m, i) { if (i > 20) throw new Error('at ' + i); return ''; }); } catch (x) { out.push(x.message); }
              out.push(JSON.stringify([{ a: [1] }, { a: 2 }, { a: 3 }])); print(out.join('\n'));"##,
        spec: None,
    },
    // ---- array-dense-copy ----
    Case {
        path: "array-dense-copy",
        name: "slice, concat, splice, reverse and spread on each kind, with later stores",
        src: "var out = [], o = {}, L = {\n\
                i: [1, 2, 3], d: [1.5, -0, NaN, 7], e: ['a', o, null, undefined, 4n], z: [], b: [true, 1, 2.5] };\n\
              function t(v) { return Object.is(v, -0) ? '-0' : typeof v === 'bigint' ? v + 'n' : typeof v === 'object' ? (v === o ? 'o' : String(v)) : typeof v === 'string' ? '\"' + v + '\"' : String(v); }\n\
              function s(a) { var r = []; for (var i = 0; i < a.length; i++) r.push(i in a ? t(a[i]) : '_'); return a.length + '[' + r.join(' ') + ']'; }\n\
              for (var k in L) {\n\
                var a = L[k]; out.push(k, s(a.slice()), s(a.slice(1)), s(a.slice(-2, -1)), s(a.slice(5)), s([...a]), s(Array.of(...a)));\n\
                for (var m in L) { var c = a.concat(L[m]); out.push(s(c)); c.push(0.5); c[c.length] = 'p'; c[c.length + 1] = 1; out.push(s(c)); }\n\
                out.push(s(a.concat(9, L.d, 'x', L.i)), s(a.slice().reverse()), s([].concat(a, a, a, a)));\n\
                var p = a.slice(), q = p.splice(1, 2); q.push(1.25); out.push(s(p), s(q));\n\
              }\n\
              var x = [1, 2, 3].slice(); x[0] = 1.5; x.push('s'); out.push(s(x));\n\
              var y = [1.5, 2.5].slice(0); y[1] = o; out.push(s(y)); var w = [2, 4].concat([1.5]); w[0] = 7; out.push(s(w), s(w.slice(0, 1).concat([3])));\n\
              var big = []; for (var i = 0; i < 5000; i++) big.push(i % 7 ? i : i + 0.5);\n\
              var g = big.concat(big, ['e'], big); out.push(g.length, g[4999], g[5000], g[10000], g[15000], big.slice().reverse()[1], [...big].length, Math.max(...big));\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "array-dense-copy",
        name: "holes, index keys on the prototypes, DICTIONARY, levels, proxies, array-likes",
        src: "var out = [], h = [1, , 3, , , 'x', , 8], hd = [1.5, 2.5, 3.5, 4.5]; delete hd[1];\n\
              function s(a) { var r = []; for (var i = 0; i < a.length; i++) r.push(Object.hasOwn(a, i) ? String(a[i]) : '_'); return a.length + '[' + r.join(' ') + ']'; }\n\
              function all(a) { out.push(s(a.slice()), s(a.slice(1, 6)), s(a.concat(a, [2])), s([0].concat(a)), s([...a]), s(a.slice().reverse()), s(a.slice().splice(1, 4))); }\n\
              all(h); all(hd); Array.prototype[1] = 'P'; Object.prototype[4] = 'Q'; all(h); all(hd); delete Array.prototype[1]; delete Object.prototype[4];\n\
              var dic = [1, 2, 3]; dic[100000] = 4; out.push(dic.slice(0, 5).length, dic.slice(99999).length, dic.concat(1).length, [1].concat(dic)[100001], [].concat([7], dic).length);\n\
              all(Object.freeze([1, 2])); all(Object.seal(['a', 'b'])); all(Object.preventExtensions([1.5, 2]));\n\
              for (var f of [Object.freeze, Object.seal, Object.preventExtensions]) { var l = f([1, 2, 3]); try { l.reverse(); out.push(s(l)); } catch (e) { out.push(e.name, s(l)); } }\n\
              var ro = [1, 2, 3]; Object.defineProperty(ro, 'length', { writable: false }); out.push(s(ro.slice(1)), s(ro.concat(4))); ro.reverse(); out.push(s(ro));\n\
              var ac = [1, 2, 3]; Object.defineProperty(ac, 1, { get: function () { out.push('get'); ac.length = 1; return 'g'; }, configurable: true });\n\
              out.push(s(ac.slice())); out.push(ac.length);\n\
              var log = [], px = new Proxy([1, , 3], { has: function (t, k) { log.push('h' + String(k)); return k in t; }, get: function (t, k) { log.push('g' + String(k)); return t[k]; } });\n\
              out.push(s([0].concat(px)), s(Array.prototype.slice.call(px, 1)), log.join());\n\
              var al = { length: 3, 0: 'a', 2: 'c' }; out.push(s(Array.prototype.slice.call(al)), s([].concat(al)).length, s(Array.prototype.concat.call('ab', [1])).length);\n\
              al[Symbol.isConcatSpreadable] = true; out.push(s([1].concat(al, [2])));\n\
              var ns = [1, 2]; ns[Symbol.isConcatSpreadable] = false; out.push([0].concat(ns, [3]).length, [0].concat(ns)[1] === ns);\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "array-dense-copy",
        name: "species, a constructor of its own, and user code that changes the source",
        src: "var out = [], log = [];\n\
              class S extends Array { constructor(...a) { super(...a); log.push('new ' + a.join()); } }\n\
              var s = S.of(1, 2, 3), r = s.slice(1); out.push(r instanceof S, r.join(), s.concat([4]).join(), s.splice(0, 2).length, log.join('|')); log = [];\n\
              var a = [1, 2, 3]; a.constructor = { [Symbol.species]: function (n) { log.push('species ' + n); return this_; } };\n\
              var this_ = [9, 9, 9, 9, 9]; out.push(a.slice(1).join(), this_.length, log.join()); this_ = { length: 0 }; var t = a.concat([4, 5]); out.push(t === this_, t.length, t[4]);\n\
              this_ = Object.freeze([]); try { a.slice(0); } catch (e) { out.push(e.name); }\n\
              this_ = a; a.constructor[Symbol.species] = function () { return a; }; out.push(a.slice(1).join(), a.join());\n\
              var ad = Object.defineProperty([1, 2], 'constructor', { get: function () { log.push('ctor'); return undefined; } }); log = []; out.push(ad.slice().join(), log.join());\n\
              var old = Array.prototype.constructor; Array.prototype.constructor = { [Symbol.species]: null }; out.push([1, 2].slice(1).join()); Array.prototype.constructor = old;\n\
              var d = Object.getOwnPropertyDescriptor(Array, Symbol.species); Object.defineProperty(Array, Symbol.species, { get: function () { log.push('sp'); return S; }, configurable: true });\n\
              out.push([1, 2].slice(1) instanceof S, [1].concat(2) instanceof S); Object.defineProperty(Array, Symbol.species, d); out.push(log.join());\n\
              var c = [1, 2, 3, 4]; out.push(c.slice({ valueOf: function () { c.length = 2; return 0; } }).length, c.length);\n\
              var e = [1, 2, 3]; Object.defineProperty(e, Symbol.isConcatSpreadable, { get: function () { e.push(4); return true; } }); out.push([0].concat(e, e).join());\n\
              var f = [1, 2]; f.push(f); out.push(f.concat(f).length, f.slice(2)[0] === f); var self = [1, 2, 3]; out.push(self.concat(self, self).join());\n\
              var P = [1, 2, 3], kid = Object.create(P); P.reverse(); out.push(kid[0], P.slice().join(), kid.length);\n\
              var it = [1, 2, 3]; it[Symbol.iterator] = function* () { yield 7; }; out.push([...it].join(), Math.max(...it));\n\
              var sub = Object.setPrototypeOf([1, , 2], Object.create(Array.prototype, { 1: { value: 'I' } })); out.push([...sub].join(), sub.slice().join(), sub.concat([]).join());\n\
              try { Array.prototype.concat.call({ length: 2 ** 53 - 1, [Symbol.isConcatSpreadable]: true, get 0() { throw new RangeError('stop'); } }); } catch (x) { out.push(x.name); }\n\
              print(out.join('\\n'));",
        spec: None,
    },
    // ---- call-spread ----
    Case {
        path: "call-spread",
        name: "receivers, callee kinds, argument counts and element kinds",
        src: "var out = [], o = { n: 'o' }; function t(v) { return Object.is(v, -0) ? '-0' : v === globalThis ? 'G' : v === o ? 'o' : typeof v + ':' + String(v); }\n\
              function sl() { return t(this) + arguments.length + '[' + Array.prototype.map.call(arguments, t).join(' ') + ']'; }\n\
              var st = (function () { 'use strict'; return function (a, b = 'D', ...r) { return t(this) + t(a) + t(b) + r.length + '[' + r.map(t).join(' ') + ']'; }; })();\n\
              var L = [[], [1], [1.5, -0, NaN], ['a', o, null, undefined, '4'], [, 1, , 2], [true, 1, 2.5, , ]], big = []; for (var i = 0; i < 700; i++) big.push(i);\n\
              o.sl = sl; o.st = st; var bound = sl.bind(o, 'B'), px = new Proxy(st, {}), arrow = (...a) => a.length + ':' + a.map(t).join();\n\
              class K { constructor() {} static s(...a) { return this === K && a.length; } #p(...a) { return a.length + t(a[0]); } go(x) { return this.#p(...x) + this.#p(0, ...x); } }\n\
              class S extends K { go(x) { return super.go(...[x]) + 's'; } }\n\
              for (var x of L) {\n\
                out.push(sl(...x), st(...x), sl(7, ...x), st(7, 8, 9, ...x), sl(...x, 9), sl(...x, ...x), o.sl(...x), o.st(1, ...x), bound(...x), px(...x), arrow(...x), arrow(0, ...x));\n\
                out.push(sl.call(...x), sl.apply(o, [...x]), 'p'.concat(...x), Math.max(...x), String.fromCharCode(65, ...x).length, [].concat(...x).length, K.s(...x), new K().go(x), new S().go(x), new Array(...x).length);\n\
                String.prototype.q = sl; Number.prototype.q = st; out.push('p'.q(...x).slice(0, 9), (5).q(...x)); (function () { out.push(arguments.length + sl(...arguments)); })(...x);\n\
              }\n\
              out.push(sl(...big).length, Math.max(...big), arrow(...big, ...big).length, o.st(...big).length);\n\
              function* g(...a) { yield* a; } out.push([...g(...L[3])].map(t).join(), (async (...a) => a)(...L[1]) instanceof Promise);\n\
              for (var f of [K, 5, undefined, {}]) try { f(...L[1]); out.push('no'); } catch (e) { out.push(e.name + e.message); }\n\
              function deep(n, ...r) { return n ? deep(n - 1, ...r, n) : r.length; } out.push(deep(12, 1, 2));\n\
              var a = [1, 2]; function eat(x, y) { a.length = 0; return x + y + arguments.length; } out.push(eat(...a), a.length); a = [1, 2, 3]; out.push(Array.prototype.push.call(a, ...a), a.join());\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "call-spread",
        name: "a patched @@iterator or next, own properties, other prototypes and array-likes",
        src: "var out = [], A = Array.prototype, V = A[Symbol.iterator], I = Object.getPrototypeOf([][Symbol.iterator]()), N = I.next, D = Object.getOwnPropertyDescriptor(A, Symbol.iterator);\n\
              function f() { return arguments.length + '[' + A.join.call(arguments) + ']'; } function r(n, x) { try { out.push(n + f(...x) + f(0, ...x) + '|' + [...x].join() + '|' + Math.min(...x)); } catch (e) { out.push(n + e.name + ': ' + e.message); } }\n\
              var a = [1, 2, 3]; r('plain', a);\n\
              A[Symbol.iterator] = function () { out.push('it'); return V.call(this); }; r('wrap', a); A[Symbol.iterator] = V; r('back', a);\n\
              Object.defineProperty(A, Symbol.iterator, { get: function () { out.push('get ' + (this === a)); return V; }, configurable: true }); r('getter', a); Object.defineProperty(A, Symbol.iterator, D);\n\
              I.next = function () { var s = N.call(this); if (!s.done) s.value *= 2; return s; }; r('next', a); I.next = N;\n\
              Object.defineProperty(I, 'next', { get: function () { out.push('gn'); return N; }, configurable: true }); r('getnext', a); Object.defineProperty(I, 'next', { value: N, writable: true, configurable: true }); r('again', a);\n\
              delete I.next; r('nonext', a); I.next = N; delete A[Symbol.iterator]; r('noit', a); Object.defineProperty(A, Symbol.iterator, D);\n\
              var own = [1, 2]; own[Symbol.iterator] = function* () { yield 7; yield 8; }; r('own', own); var x = [1, 2]; x.p = 1; r('named', x); x[Symbol.iterator] = undefined; r('undef', x);\n\
              class S extends Array { *[Symbol.iterator]() { yield 's'; } } r('sub', S.of(1, 2)); class T extends Array {} r('sub2', T.of(1, 2)); r('null', Object.setPrototypeOf([1], null)); r('frozen', Object.freeze([4, 5]));\n\
              r('str', 'a\\u{1F600}b'); r('set', new Set([3, 4])); r('args', (function () { return arguments; })(5, 6)); r('obj', { length: 1, 0: 1 }); r('num', 5); r('undefined', undefined); r('nullv', null);\n\
              A[1] = 'P'; r('hole', [0, , 2]); delete A[1]; var g = [1, , 3]; Object.defineProperty(g, 1, { get: function () { g.push(9); return 'G'; }, configurable: true }); r('grow', g);\n\
              var dic = [1, 2]; dic[3000] = 1; dic.length = 2; r('dict', dic); r('px', new Proxy([1, 2], {}));\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "call-spread",
        name: "new and super with a spread: constructor kinds, new.target, results and errors",
        src: "var out = [], o = { n: 'o' }; function t(v) { return Object.is(v, -0) ? '-0' : v === o ? 'o' : typeof v + ':' + String(v); }\n\
              function F(a, b) { this.a = a; this.n = arguments.length; this.l = [].slice.call(arguments).map(t).join(); } F.prototype.get = function () { return 'F' + t(this.a) + this.n + '[' + this.l + ']'; };\n\
              class A { constructor(...r) { this.r = r; this.t = new.target.name; } get() { return this.t + this.r.length + this.r.map(t).join(); } }\n\
              class B extends A {} class C extends B { constructor(...a) { super(...a, 'c'); this.c = a.length; } } class D extends A { constructor(x, ...a) { super(x, ...a); } }\n\
              class G extends A { constructor(...a) { var k = () => super(...a); k(); } } class H extends A { constructor(...a) { return { get() { return 'ret' + a.length; } }; } } class I extends F { constructor(...a) { super(0, ...a); } }\n\
              class E extends Array { constructor(...a) { super(...a); } get() { return this.length + this.map(t).join(); } } var bound = F.bind(null, 'B'), px = new Proxy(F, {});\n\
              var L = [[], [1], [1.5, -0], ['a', o, null, undefined], [, 1, , 2], [2.5, , true]];\n\
              for (var x of L) for (var K of [F, A, B, C, D, G, H, I, E, bound, px]) { try { var v = new K(...x); out.push(v.get() + (v instanceof K) + new K(7, ...x).get() + (K === E ? '' : new K(...x, 8).get())); } catch (e) { out.push(e.name + e.message); } }\n\
              function plain() {} for (var K of [F, A, B, D, I]) for (var N of [K, B, plain, plain.bind(), Date]) { var v = Reflect.construct(K, [1, 2], N); out.push(Object.getPrototypeOf(v) === N.prototype, Object.getPrototypeOf(v) === Object.prototype); }\n\
              var late = [1, 2, 3], nt = plain.bind(); Object.defineProperty(nt, 'prototype', { get: function () { late.length = 0; late.push('late'); return A.prototype; } });\n\
              class J extends A { constructor() { super(...late); } } var v = Reflect.construct(J, [], nt); out.push(v.r.join(), late.join()); late = [4, 5]; class M { constructor() { late.length = 1; } } class Q extends M { constructor() { super(...late); this.s = late.join(); } } out.push(new Q().s);\n\
              for (var f of [() => 1, { m() {} }.m, 5, undefined, {}, async function () {}, function* () {}]) try { new f(...L[1]); out.push('no'); } catch (e) { out.push(e.name + e.message); }\n\
              class R extends A { constructor(...a) { super(...a); super(...a); } } class S extends A { constructor(...a) { a.push(1); } } class T extends A { constructor(...a) { super(...a); return 5; } } class U extends null { constructor(...a) { super(...a); } }\n\
              for (var f of [R, S, T, U]) try { new f(...L[3]); out.push('no'); } catch (e) { out.push(e.name + e.message); } class V extends A { constructor(...a) { super(...a, ...nope); } } try { new V(...L[1]); } catch (e) { out.push(e.message); }\n\
              F.prototype = { get: function () { return 'P2' + this.n; } }; out.push(new F(...L[3]).get()); F.prototype = 5; out.push(Object.getPrototypeOf(new F(...L[3])) === Object.prototype); for (var i = 0; i < 40; i++) { new C(...L[2]); new B(...L[2]); new F(1, 2); } out.push(new C(...L[2]).get());\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "call-spread",
        name: "a spread operand that other code reads, changes or keeps",
        src: "var out = [], A = Array.prototype; function f() { return arguments.length + '[' + A.join.call(arguments) + ']'; } function r(...x) { x.push('x'); return x; }\n\
              var a = [1, 2, 3]; out.push(f(...a, a.push(4)), f(a.pop(), ...a), f(...a, ...a), f(...[...a]), f(...a, a.length = 2), a.join(), f(...(a = [5, 6])), f(...a, a = [7]), a.join());\n\
              var k = r(...a); out.push(k !== a, k.join(), a.join()); function own(x, y) { a.push(9); a[0] = 'n'; return x + y + arguments.length + a.join(); } a = [1, 2]; out.push(own(...a)); a = [1, 2]; out.push(own.call(null, ...a), Math.max(...a.splice(0, 2), 0));\n\
              function cur(...x) { return x.length > 3 ? x.join() : function (...y) { return cur(...x, ...y); }; } out.push(cur(1)(...[2, 3])(4)); var fs = { m(...x) { return this === fs ? x : 0; } }; out.push(fs[f(...[]).slice(0, 0) + 'm'](...a).join());\n\
              a = [1, , 3]; out.push(f(...a)); A[1] = 'P'; out.push(f(...a), f(...[, , ]), new r(...a).join()); delete A[1]; Object.prototype[1] = 'Q'; out.push(f(...a), Math.min(...a)); delete Object.prototype[1]; out.push(f(...a));\n\
              Object.defineProperty(A, 1, { get: function () { a.push('g'); return 'G'; }, configurable: true }); out.push(f(...a), a.join()); delete A[1]; var d = [1.5, , 2.5]; out.push(f(...d), f(...[0.5, 1]), f(...new Array(4)), f(...(d.length = 1, d)));\n\
              var z = [1]; z.length = 6; out.push(f(...z)); z[5000] = 1; z.length = 3; out.push(f(...z)); out.push(f(...Object.freeze([1, 2])), f(...Object.seal([1.5, 2])), f(...Object.preventExtensions([o => 1].slice(0, 0))));\n\
              function* g(q) { var c = f(...q, yield 1); yield c; yield* q; } var it = g(a = [1, 2]); it.next(); a.push(3); out.push(it.next('s').value, [...it].join()); try { f(...a, nope); } catch (e) { out.push(e.message); }\n\
              function tdz() { return f(...a, w); let w = 1; } try { tdz(); } catch (e) { out.push(e.name); } var n = 0, arg = { get p() { n++; a.pop(); return a; } }; out.push(f(...arg.p), f(...arg.p, ...arg.p), n); with ({ a: [8, 9] }) out.push(f(...a));\n\
              for (var i = 0; i < 40; i++) { a = [i, i + 1]; if (own(...a) !== i + (i + 1) + 2 + 'n,' + (i + 1) + ',9' && i) out.push('bad' + i); } out.push(own(...[1, 2]));\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "call-spread",
        name: "the stack overflow of spread calls and constructs",
        src: "var out = [], a = [1, 2]; function f(x, y) { return f(...a) + 1; } function g(...r) { return g(...r); } class K { constructor(x) { this.k = new K(...a); } } class B { constructor(...r) { new C(...r); } } class C extends B { constructor(...r) { super(...r); } }\n\
              function n(x) { return new n(x); } for (var c of [f, g]) try { c(...a); } catch (e) { out.push(e.name); } for (var c of [K, C, n]) try { new c(...a); } catch (e) { out.push(e.name); } out.push(((...r) => r.length)(...a));\n\
              print(out.join('\\n'));",
        spec: None,
    },
    // ---- iter-direct ----
    iter_direct!(
        "iter-direct",
        "each kind of elements, holes, sparse arrays, other iterators, other objects, used and \
         finished iterators",
        "var out = [], A = Array.prototype, V = A[Symbol.iterator], I = Object.getPrototypeOf([][Symbol.iterator]()), N = I.next;\n\
         if (WRAP) I.next = function () { return N.call(this); };\n\
         function t(v) { return Object.is(v, -0) ? '-0' : Array.isArray(v) ? '[' + A.map.call(v, t).join(' ') + ']' + v.length : typeof v + ':' + String(v); }\n\
         function used(a, n) { var it = a.values(); while (n--) N.call(it); return it; }\n\
         class S extends Array {} var sparse = [1, 2]; sparse[9000] = 3; sparse.length = 4; A[1] = 'P';\n\
         var L = { ints: [1, 2, 3], doubles: [1.5, -0, NaN], texts: ['a', null, undefined, true], none: [], hole: [0, , 2], end: [1, , ], size: new Array(3), sparse: sparse, frozen: Object.freeze([4, 5]), sub: S.of(6, 7),\n\
                   used: used([1, 2, 3], 1), done: used([1], 2), keys: [7, 8].keys(), entries: [7, 8].entries(), like: V.call({ length: 2, 0: 'x', 1: 'y' }), typed: new Uint8Array([1, 2]), tvalues: new Float64Array([1.5]).values(),\n\
                   text: 'h\\u{1F600}', set: new Set([1, 2]), args: (function () { return arguments; })(1, 2) };\n\
         for (var k in L) { var x = L[k]; out.push(k + ' ' + (k === 'used' || k === 'done' || k === 'keys' || k === 'entries' || k === 'like' || k === 'tvalues' ? t(Array.from(x)) : t(Array.from(x)) + t(Array.from(new Set(x))))); }\n\
         out.push(t(Array.from(new Map([[1, 'a'], [2, 'b'], [1, 'c']]))), t(Array.from(new Map([5, 6].entries()))));\n\
         try { new Map([1]); } catch (e) { out.push(e.name); } try { new Set({}); } catch (e) { out.push(e.name + e.message); } try { new Set(5); } catch (e) { out.push(e.name + e.message); }\n\
         var it = [1, 2].values(); new Set(it); out.push(JSON.stringify(N.call(it))); it = [1, 2, 3].values(); N.call(it); new Set(it); out.push(JSON.stringify(N.call(it)));\n\
         print(out.join('\\n'));"
    ),
    iter_direct!(
        "iter-direct",
        "user code between the steps and in a step: the array grows and shrinks, the iterator \
         moves, getters of elements, an adder that throws, return",
        "var out = [], A = Array.prototype, I = Object.getPrototypeOf([][Symbol.iterator]()), N = I.next, add = Set.prototype.add, set = Map.prototype.set;\n\
         if (WRAP) I.next = function () { return N.call(this); };\n\
         function run(n, x, f) { Set.prototype.add = function (v) { out.push(n + ' ' + String(v)); f(v, x); return add.call(this, v); }; try { out.push(Array.from(new Set(x)).length); } catch (e) { out.push('threw ' + e); } finally { Set.prototype.add = add; } }\n\
         run('grow', [1, 2], function (v, a) { if (a.length < 5) a.push(a.length * 10); });\n\
         run('shrink', [1, 2, 3, 4], function (v, a) { if (v === 2) a.length = 2; }); run('empty', [1, 2, 3], function (v, a) { a.length = 0; });\n\
         run('hole', [1, 2, 3], function (v, a) { delete a[1]; }); run('sparse', [1, 2, 3], function (v, a) { if (v === 1) { a[7000] = 1; a.length = 3; } });\n\
         run('kind', [1, 2, 3], function (v, a) { a[1] = 1.5; a[2] = 'x'; }); run('moved', [1, 2, 3, 4, 5].values(), function (v, it) { N.call(it); });\n\
         run('getter', Object.defineProperty([1, 2, 3], 1, { get: function () { out.push('get'); this.push('new'); return 'G'; }, configurable: true }), function () {});\n\
         run('getter throws', Object.defineProperty([1, 2, 3], 1, { get: function () { throw 'T'; } }), function () {});\n\
         Object.defineProperty(A, 1, { get: function () { out.push('proto get ' + this.length); return 'H'; }, configurable: true }); run('proto', [1, , 3], function () {}); delete A[1];\n\
         I['return'] = function () { out.push('return ' + JSON.stringify(N.call(this))); return {}; };\n\
         run('throws', [1, 2, 3], function (v) { if (v === 2) throw 'E'; }); try { new Map([[1, 2], 3, [4, 5]]); } catch (e) { out.push(e.name); } run('ends', [1], function () {});\n\
         I['return'] = function () { return 1; }; run('bad return', [1, 2], function () { throw 'F'; }); delete I['return'];\n\
         print(out.join('\\n'));"
    ),
    iter_direct!(
        "iter-direct",
        "a changed @@iterator, next or values is seen, on the prototypes and on the array",
        "var out = [], A = Array.prototype, V = A[Symbol.iterator], I = Object.getPrototypeOf([][Symbol.iterator]()), N = I.next, W = function () { return N.call(this); };\n\
         if (WRAP) I.next = W; var own = I.next, a = [1, 2, 3];\n\
         function r(n, x) { try { out.push(n + ' ' + Array.from(new Set(x)).join() + ' ' + Array.from(x).join()); } catch (e) { out.push(n + ' ' + e.name + ': ' + e.message); } }\n\
         r('plain', a); A[Symbol.iterator] = function () { out.push('it'); return V.call(this); }; r('wrapped', a); A[Symbol.iterator] = V;\n\
         I.next = function () { var s = N.call(this); if (!s.done) s.value *= 2; return s; }; r('next', a); I.next = own; r('back', a);\n\
         Object.defineProperty(I, 'next', { get: function () { out.push('get next'); return own; }, configurable: true }); r('getter', a); Object.defineProperty(I, 'next', { value: own, writable: true, configurable: true });\n\
         delete I.next; r('no next', a); I.next = own; a[Symbol.iterator] = function () { return [9].values(); }; r('own', a); delete a[Symbol.iterator];\n\
         var b = [4, 5]; b.values = 1; r('values', b); b[Symbol.iterator] = undefined; r('undefined', b); b[Symbol.iterator] = V; r('same', b);\n\
         var it = [1, 2].values(); it.next = function () { return { done: this.n, value: this.n = 7 }; }; r('own next', { [Symbol.iterator]: function () { it.n = 0; return it; } });\n\
         r('other', { [Symbol.iterator]: V, length: 2, 0: 'x', 1: 'y' }); r('text next', { [Symbol.iterator]: function () { return { next: own }; } });\n\
         print(out.join('\\n'));"
    ),
    iter_direct!(
        "iter-direct",
        "Promise.all, allSettled, any and race: the list has a place for each value, no more and \
         no less, when the array changes",
        "var out = [], P = Promise, I = Object.getPrototypeOf([][Symbol.iterator]()), N = I.next;\n\
         if (WRAP) I.next = function () { return N.call(this); };\n\
         function s(v) { return v instanceof AggregateError ? 'AE' + s(v.errors) : Array.isArray(v) ? '[' + Object.keys(v).join('') + '|' + v.length + '|' + v.map(s).join(' ') + ']' : v && typeof v === 'object' ? v.status[0] + s('value' in v ? v.value : v.reason) : String(v); }\n\
         function go(n, make) { ['all', 'allSettled', 'any', 'race'].forEach(function (k) { P[k](make()).then(function (v) { out.push(n + ' ' + k + ' ' + s(v)); }, function (e) { out.push(n + ' ' + k + '! ' + s(e)); }); }); }\n\
         function thenable(f) { return { then: function (r, j) { f(r, j); } }; }\n\
         go('plain', function () { return [P.resolve(1), P.resolve(2), P.resolve(3)]; }); go('values', function () { return [1, 'b', undefined, null]; }); go('none', function () { return []; });\n\
         go('rejects', function () { return [P.reject(1), P.resolve(2), P.reject(3)]; }); go('all reject', function () { return [P.reject(1), P.reject(2)]; });\n\
         go('holes', function () { return [P.resolve(1), , 3, , ]; }); go('size', function () { return new Array(3); });\n\
         go('at once', function () { return [thenable(function (r) { r('x'); }), P.resolve(2), thenable(function (r, j) { j('y'); })]; });\n\
         var res = P.resolve;\n\
         function changes(n, f) { ['all', 'allSettled', 'any'].forEach(function (k) { var a = [P.resolve(1), thenable(function (r) { r('t'); }), P.resolve(3), 4], c = 0;\n\
           class C extends P { static resolve(v) { if (c++ === 1) f(a); return res.call(P, v); } }\n\
           P[k].call(C, a).then(function (v) { out.push(n + ' ' + k + ' ' + s(v)); }, function (e) { out.push(n + ' ' + k + '! ' + s(e)); }); }); }\n\
         changes('grows', function (a) { a.push(5, P.resolve(6)); }); changes('shrinks', function (a) { a.length = 2; }); changes('hole', function (a) { delete a[2]; }); changes('same', function () {});\n\
         var it = [P.resolve(1), P.resolve(2), P.resolve(3)].values(); N.call(it); go('used', function () { return it; });\n\
         var end = P.resolve(); for (var i = 0; i < 40; i++) end = end.then(function () {}); end.then(function () { print(out.join('\\n')); });"
    ),
    // ---- array-dense-set (R39 A-3 HH-10 B-1) ----
    Case {
        path: "array-dense-set",
        name: "each dense form takes the numbers (the URL holder form)",
        src: "var out = [], show = function (a) { return a.join() + ' ' + a.length; };\n\
              var a = [0, 0, 0, 0, 0, 0, 0, 0, 0];\n\
              __setNumbers(a, 0, 5, 7, 7, 8, 8080, 13, 15, 17, 0); out.push(show(a));\n\
              __setNumbers(a, 0, 6, 8, 8, 19, 4294967295, 19, 4294967295, 4294967295, 2); out.push(show(a));\n\
              __setNumbers(a, 0, 6, 8, 8, 19, 4294967295, 19, 4294967295, 4294967295, 2); out.push(show(a));\n\
              var d = [0.5, 1.5, 2.5]; __setNumbers(d, 1, -0, NaN); out.push(1 / d[1], d[2], d.length);\n\
              var e = ['x', {}, null, 3]; __setNumbers(e, 0, 1, 2, 3); out.push(e.join(), e.length);\n\
              var h = new Array(4); h[0] = 1; h[1] = 2; h[2] = 3; h[3] = 4; __setNumbers(h, 1, 7, 8); out.push(h.join());\n\
              var big = []; for (var i = 0; i < 100; i++) big.push(i);\n\
              for (var r = 0; r < 50; r++) __setNumbers(big, r, r * 2, r * 3); out.push(big.slice(0, 12).join(), big.length);\n\
              var z = [1, 2]; __setNumbers(z, 0); out.push(z.join());\n\
              class A extends Array {} var sub = A.of(1, 2, 3); __setNumbers(sub, 0, 9, 8); out.push(sub.join(), sub instanceof A);\n\
              print(out.join('|'));",
        spec: None,
    },
    Case {
        path: "array-dense-set",
        name: "each failed guard runs the set_index loop",
        src: "var out = [];\n\
              function text(o) { return Array.isArray(o) ? (o.length > 16 ? o.slice(0, 3).join() + ',..' : o.join()) + '/' + o.length : JSON.stringify(o); }\n\
              function t(name, o, from, vs) {\n\
                try { __setNumbers.apply(null, [o, from].concat(vs)); out.push(name + ': ' + text(o)); }\n\
                catch (e) { out.push(name + ': ' + e.name + ': ' + e.message + ' ' + text(o)); }\n\
              }\n\
              function holed() { var a = [1, 2, 3]; delete a[1]; return a; }\n\
              t('hole', holed(), 0, [7, 8, 9]);\n\
              t('hole, proto setter', (function () { var p = Object.create(Array.prototype);\n\
                 Object.defineProperty(p, '1', { set: function (v) { out.push('set1=' + v + ' ' + Array.isArray(this)); }, get: function () { return -1; }, configurable: true });\n\
                 var a = holed(); Object.setPrototypeOf(a, p); return a; })(), 0, [7, 8, 9]);\n\
              t('past length', [1, 2], 1, [7, 8, 9]);\n\
              t('from past length', [1, 2], 5, [7]);\n\
              t('frozen', Object.freeze([1, 2, 3]), 0, [7, 8]);\n\
              t('sealed', Object.seal([1, 2, 3]), 0, [7, 8]);\n\
              t('not extensible', Object.preventExtensions([1, 2, 3]), 0, [7, 8]);\n\
              t('read-only index', (function () { var a = [1, 2, 3]; Object.defineProperty(a, '1', { writable: false }); return a; })(), 0, [7, 8, 9]);\n\
              t('own setter', (function () { var a = [1, 2, 3]; Object.defineProperty(a, '2', { set: function (v) { out.push('set2=' + v); }, configurable: true }); return a; })(), 0, [7, 8, 9]);\n\
              t('read-only length', (function () { var a = [1, 2, 3]; Object.defineProperty(a, 'length', { writable: false }); return a; })(), 0, [7, 8]);\n\
              t('a prototype', (function () { var a = [1, 2, 3]; Object.create(a); return a; })(), 0, [7, 8]);\n\
              t('int32 kind, a double', [1, 2, 3], 0, [1.5]);\n\
              t('dictionary', (function () { var a = []; a[100000] = 1; a[0] = 1; a[1] = 2; return a; })(), 0, [7, 8]);\n\
              t('plain object', { 0: 1, 1: 2, length: 2 }, 0, [7, 8]);\n\
              t('proxy', new Proxy([1, 2, 3], { set: function (t, k, v) { out.push('trap ' + k + '=' + v); t[k] = v; return true; } }), 0, [7, 8]);\n\
              t('string object', new String('abc'), 0, [7]);\n\
              print(out.join('|'));",
        spec: None,
    },
    // ---- promise-all-element ----
    Case {
        path: "promise-all-element",
        name: "fulfilled, pending and rejected elements, values, thenables and nested calls; the \
               last element's job gives the list",
        src: "var out = []; var t = Promise.resolve(); for (let i = 0; i < 16; i++) t = t.then(function () { out.push('t' + i); });\n\
              function show(n, p) { p.then(function (v) { out.push(n + '=' + v); }, function (e) { out.push(n + '!' + e); }); }\n\
              var later, no; var pend = new Promise(function (r) { later = r; }), bad = new Promise(function (r, j) { no = j; });\n\
              show('a', Promise.all([Promise.resolve(1), pend, 2, { then: function (r) { out.push('then'); r(3); } }]));\n\
              show('b', Promise.all([bad, Promise.resolve(4), Promise.reject('R')])); show('c', Promise.all([bad, pend]));\n\
              show('d', Promise.all([Promise.all([pend, pend]), Promise.all([])]));\n\
              var l = [Promise.resolve(5)], p5 = l[0]; l.push(p5, p5.then(function (v) { return v + 1; })); show('e', Promise.all(l));\n\
              t.then(function () { later('L'); no('N'); });\n\
              pend.then().then().then().then().then().then().then().then(function () { print(out.join()); });",
        spec: None,
    },
    Case {
        path: "promise-all-element",
        name: "the spec steps: a subclass element, an own then, a patched then, resolve and \
               constructor before the call and between two elements, another constructor",
        src: "var out = []; var then0 = Promise.prototype.then, resolve0 = Promise.resolve, P = Promise.prototype; var t = Promise.resolve(); for (let i = 0; i < 12; i++) t = then0.call(t, function () { out.push('t' + i); });\n\
              function show(n, p) { then0.call(p, function (v) { out.push(n + '=' + v); }, function (e) { out.push(n + '!' + (e.name || e)); }); }\n\
              function patch() { P.then = function (x, y) { out.push('P' + x.length + x.name + y.length); x(8); x(9); return then0.call(this, x, y); }; }\n\
              function back() { P.then = then0; Promise.resolve = resolve0; Object.defineProperty(P, 'constructor', { value: Promise, writable: true, configurable: true }); }\n\
              var one = Promise.resolve(1), two = Promise.resolve(2); class Sub extends Promise {}\n\
              show('a', Promise.all([one, Sub.resolve('s'), two])); show('b', Sub.all([one, two]));\n\
              var own = Promise.resolve(3); own.then = function (x, y) { out.push('own'); x('o'); return then0.call(this, x, y); }; show('c', Promise.all([own, one]));\n\
              show('d', Promise.all((function* () { yield one; patch(); yield two; back(); yield one; })()));\n\
              Promise.resolve = function (v) { out.push('res'); return resolve0.call(this, v); }; show('e', Promise.all([one, two])); back();\n\
              Object.defineProperty(P, 'constructor', { get: function () { out.push('ctor'); return Promise; }, configurable: true }); show('f', Promise.all([one, two])); back();\n\
              then0.call(t, function () { print(out.join()); });",
        spec: None,
    },
    // ---- locale-compare-ascii ----
    Case {
        path: "locale-compare-ascii",
        name: "all pairs of a word list: case, digits, punctuation, lengths, ropes, slices, \
               control units, Latin-1, two-byte units",
        src: "var w = ['', ' ', 'a', 'A', 'b', 'B', 'ab', 'aB', 'Ab', 'AB', 'a b', 'a-b', 'a_b', 'co-op', 'coop', 'CO-OP', '0', '9', '10', '1a', 'a1', 'a10', 'a2', '!', '~', '$1', '+1', '-1', '#', '\\'', '\"', 'z', 'Z', 'zz', '\\t', 'a\\tb', 'a\\nb', '\\u0000', 'a\\u0000', '\\u007f', '\\u00e9', 'e', 'E', 'ez', '\\u00c9', 'ss', '\\u00df', '\\u0105', '\\ud800', '\\u4e2d', 'resume', 'r\\u00e9sum\\u00e9', 'Resume'];\n\
              var x = 'the quick brown fox'; w.push(x + ' jumps', x + ' Jumps', (x + x).substring(4, 30), x.substring(4), 'quick brown fox', x);\n\
              var out = []; for (var a of w) for (var b of w) out.push(a.localeCompare(b));\n\
              print(out.join()); print(w.slice().sort(function (a, b) { return a.localeCompare(b); }).map(escape).join('|'));",
        spec: Some(
            "var w = ['', ' ', 'a', 'A', 'b', 'B', 'ab', 'aB', 'Ab', 'AB', 'a b', 'a-b', 'a_b', 'co-op', 'coop', 'CO-OP', '0', '9', '10', '1a', 'a1', 'a10', 'a2', '!', '~', '$1', '+1', '-1', '#', '\\'', '\"', 'z', 'Z', 'zz', '\\t', 'a\\tb', 'a\\nb', '\\u0000', 'a\\u0000', '\\u007f', '\\u00e9', 'e', 'E', 'ez', '\\u00c9', 'ss', '\\u00df', '\\u0105', '\\ud800', '\\u4e2d', 'resume', 'r\\u00e9sum\\u00e9', 'Resume'];\n\
             var x = 'the quick brown fox'; w.push(x + ' jumps', x + ' Jumps', (x + x).substring(4, 30), x.substring(4), 'quick brown fox', x);\n\
             var out = []; for (var a of w) for (var b of w) out.push(a.localeCompare(b, undefined, {}));\n\
             print(out.join()); print(w.slice().sort(function (a, b) { return a.localeCompare(b, undefined, {}); }).map(escape).join('|'));",
        ),
    },
    Case {
        path: "locale-compare-ascii",
        name: "the order of the conversions and their errors",
        src: "var log = []; function o(n, v) { return { toString: function () { log.push(n); if (v === null) throw new RangeError(n); return v; } }; }\n\
              var f = String.prototype.localeCompare;\n\
              print(f.call(o('this', 'b'), o('that', 'a')), f.call(12, 9), f.call(true, 'TRUE'), 'undefined'.localeCompare());\n\
              for (var c of [[null, 'a'], [undefined, 'a'], [o('t', null), o('u', null)], ['a', o('u', null)], [Symbol(), 'a'], ['a', Symbol()]])\n\
                try { print(f.call(c[0], c[1])); } catch (e) { print(e.name, e.message); }\n\
              print(log.join());",
        spec: Some(
            "var log = []; function o(n, v) { return { toString: function () { log.push(n); if (v === null) throw new RangeError(n); return v; } }; }\n\
             var f = String.prototype.localeCompare;\n\
             print(f.call(o('this', 'b'), o('that', 'a'), undefined, {}), f.call(12, 9, undefined, {}), f.call(true, 'TRUE', undefined, {}), 'undefined'.localeCompare(undefined, undefined, {}));\n\
             for (var c of [[null, 'a'], [undefined, 'a'], [o('t', null), o('u', null)], ['a', o('u', null)], [Symbol(), 'a'], ['a', Symbol()]])\n\
               try { print(f.call(c[0], c[1], undefined, {})); } catch (e) { print(e.name, e.message); }\n\
             print(log.join());",
        ),
    },
    // ---- parse-int-number ----
    Case {
        path: "parse-int-number",
        name: "each edge of the Number range, both signs, with each radix form",
        src: "var v = [0, -0, 1, 2147483647, 2147483648, 0.5, 0.999999999999999, 0.9999999999999999, 1.5, 1.9999999999999998, 1e-5, 1e-6, 0.0000010000000000000002, 9.999999999999999e-7, 1e-7, 5e-324, 123456.789, 4503599627370495.5, 4503599627370496.5, 9007199254740991, 9007199254740992, 9007199254740994, 1152921504606847000, 123456789012345680000, 999999999999999900000, 1e21, 1.5e21, 1e300, 1.7976931348623157e308, Infinity, NaN], out = [];\n\
              function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
              for (var x of v) for (var y of [x, -x]) { out.push(sh(parseInt(y)), sh(parseInt(y, 10)), sh(parseInt(y, 0)), sh(parseInt(y, undefined)), sh(parseInt(y, 16)), sh(parseInt(y, 2)), sh(parseInt(y, 37)), sh(parseInt(y, '10')), sh(parseInt(y, 4294967306))); }\n\
              print(out.join());",
        spec: Some(
            "var v = [0, -0, 1, 2147483647, 2147483648, 0.5, 0.999999999999999, 0.9999999999999999, 1.5, 1.9999999999999998, 1e-5, 1e-6, 0.0000010000000000000002, 9.999999999999999e-7, 1e-7, 5e-324, 123456.789, 4503599627370495.5, 4503599627370496.5, 9007199254740991, 9007199254740992, 9007199254740994, 1152921504606847000, 123456789012345680000, 999999999999999900000, 1e21, 1.5e21, 1e300, 1.7976931348623157e308, Infinity, NaN], out = [];\n\
             function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
             for (var x of v) for (var y of [x, -x]) { y = String(y); out.push(sh(parseInt(y)), sh(parseInt(y, 10)), sh(parseInt(y, 0)), sh(parseInt(y, undefined)), sh(parseInt(y, 16)), sh(parseInt(y, 2)), sh(parseInt(y, 37)), sh(parseInt(y, '10')), sh(parseInt(y, 4294967306))); }\n\
             print(out.join());",
        ),
    },
    Case {
        path: "parse-int-number",
        name: "generated doubles of every size, and radix values that run user code",
        src: "var seed = 12345, out = [], h = 0; function rnd() { seed = (seed * 1103515245 + 12345) % 2147483648; return seed / 2147483648; }\n\
              for (var i = 0; i < 4000; i++) { var x = (rnd() - 0.5) * Math.pow(10, Math.floor(rnd() * 34) - 8); var r = parseInt(x); h = (h * 31 + r % 1000003 + (Object.is(r, -0) ? 7 : 0)) % 1000000007; if (i % 200 === 0) out.push(x, r); }\n\
              print(h, out.join()); var log = [];\n\
              print(parseInt(12.5, { valueOf: function () { log.push('r'); return 10; } }), log.join());\n\
              try { parseInt(1, Symbol()); } catch (e) { print(e.name); } try { parseInt(1, 1n); } catch (e) { print(e.name); }",
        spec: Some(
            "var seed = 12345, out = [], h = 0; function rnd() { seed = (seed * 1103515245 + 12345) % 2147483648; return seed / 2147483648; }\n\
             for (var i = 0; i < 4000; i++) { var x = (rnd() - 0.5) * Math.pow(10, Math.floor(rnd() * 34) - 8); var r = parseInt('' + x); h = (h * 31 + r % 1000003 + (Object.is(r, -0) ? 7 : 0)) % 1000000007; if (i % 200 === 0) out.push(x, r); }\n\
             print(h, out.join()); var log = [];\n\
             print(parseInt('12.5', { valueOf: function () { log.push('r'); return 10; } }), log.join());\n\
             try { parseInt('1', Symbol()); } catch (e) { print(e.name); } try { parseInt('1', 1n); } catch (e) { print(e.name); }",
        ),
    },
    // ---- ascii-case ----
    Case {
        path: "ascii-case",
        name: "every ASCII unit, every length to 40, ropes, slices, Latin-1 and two-byte text",
        src: "var all = ''; for (var c = 0; c < 128; c++) all += String.fromCharCode(c); var w = ['', 'a', 'A', '[', '@', '`', '{', '\\u00c0', '\\u00e9', '\\u00b5', '\\u00df', '\\u0130', 'A\\u03a3', 'I\\u0307', all, all + all, all.substring(60, 100), 'x' + all];\n\
              for (var n = 1; n <= 40; n++) w.push('aZ@[`{09zA'.repeat(4).substring(0, n), 'q'.repeat(n), 'Q'.repeat(n - 1) + 'q');\n\
              print(w.map(function (s) { return escape(s.toLowerCase() + '/' + s.toUpperCase()); }).join());",
        spec: Some(
            "var all = ''; for (var c = 0; c < 128; c++) all += String.fromCharCode(c); var w = ['', 'a', 'A', '[', '@', '`', '{', '\\u00c0', '\\u00e9', '\\u00b5', '\\u00df', '\\u0130', 'A\\u03a3', 'I\\u0307', all, all + all, all.substring(60, 100), 'x' + all];\n\
             for (var n = 1; n <= 40; n++) w.push('aZ@[`{09zA'.repeat(4).substring(0, n), 'q'.repeat(n), 'Q'.repeat(n - 1) + 'q');\n\
             print(w.map(function (s) { return escape((s + '\\u4e2d').toLowerCase().slice(0, -1) + '/' + (s + '\\u4e2d').toUpperCase().slice(0, -1)); }).join());",
        ),
    },
    Case {
        path: "ascii-case",
        name: "receivers: the conversion runs once, and its errors",
        src: "var log = [], L = String.prototype.toLowerCase, U = String.prototype.toUpperCase; var o = { toString: function () { log.push('s'); return 'Ab'; } };\n\
              print(L.call(o), U.call(o), L.call(true), U.call(null === null), L.call(1e21), U.call([1, 'x']), log.join());\n\
              for (var t of [null, undefined, Symbol(), { toString: function () { throw new EvalError('t'); } }]) try { print(L.call(t)); } catch (e) { print(e.name, e.message); }",
        spec: Some(
            "var log = [], g = function (n) { return function () { var t = this; return String.prototype[n].call({ toString: function () { return String(t) + '\\u4e2d'; } }).slice(0, -1); }; }, L = g('toLowerCase'), U = g('toUpperCase'); var o = { toString: function () { log.push('s'); return 'Ab'; } };\n\
             print(L.call(o), U.call(o), L.call(true), U.call(null === null), L.call(1e21), U.call([1, 'x']), log.join());\n\
             for (var t of [null, undefined, Symbol(), { toString: function () { throw new EvalError('t'); } }]) try { print(String.prototype.toLowerCase.call(t)); } catch (e) { print(e.name, e.message); }",
        ),
    },
    // ---- from-char-code-one ----
    Case {
        path: "from-char-code-one",
        name: "each unit kind, the ToUint16 edges and the conversions",
        src: "var out = [], log = []; var v = [0, 65, 127, 128, 255, 256, 0xd800, 0xffff, 65536, 65601, -1, -65471, 65.9, -0.5, NaN, Infinity, 4294967361, 1e21, '66', null, undefined, true, { valueOf: function () { log.push('v'); return 67; } }];\n\
              for (var x of v) { var s = String.fromCharCode(x); out.push(s.length + ':' + s.charCodeAt(0)); } print(out.join(), log.join());\n\
              for (var t of [Symbol(), 1n, { valueOf: function () { throw new EvalError('t'); } }]) try { String.fromCharCode(t); } catch (e) { print(e.name, e.message); }\n\
              print(String.fromCharCode().length, String.fromCharCode(65) === 'A', ({ A: 1 })[String.fromCharCode(65)]);",
        spec: Some(
            "var out = [], log = []; var v = [0, 65, 127, 128, 255, 256, 0xd800, 0xffff, 65536, 65601, -1, -65471, 65.9, -0.5, NaN, Infinity, 4294967361, 1e21, '66', null, undefined, true, { valueOf: function () { log.push('v'); return 67; } }];\n\
             for (var x of v) { var s = String.fromCharCode(x, 90).slice(0, 1); out.push(s.length + ':' + s.charCodeAt(0)); } print(out.join(), log.join());\n\
             for (var t of [Symbol(), 1n, { valueOf: function () { throw new EvalError('t'); } }]) try { String.fromCharCode(t, 90); } catch (e) { print(e.name, e.message); }\n\
             print(String.fromCharCode().length, String.fromCharCode(65, 90).slice(0, 1) === 'A', ({ A: 1 })[String.fromCharCode(65, 90).slice(0, 1)]);",
        ),
    },
    // ---- the constructs with short paths ----
    // (The scripts of `default_constructors.rs`, which has the lines that each must print.)
    Case {
        path: "construct-defaults",
        name: "chains of 1 to 4 levels",
        src: include_str!("default_constructors/chain.js"),
        spec: None,
    },
    Case {
        path: "construct-defaults",
        name: "a changed [[Prototype]] between 2 constructs",
        src: include_str!("default_constructors/changed.js"),
        spec: None,
    },
    Case {
        path: "construct-defaults",
        name: "a changed [[Prototype]] during a construct",
        src: include_str!("default_constructors/during.js"),
        spec: None,
    },
    Case {
        path: "construct-defaults",
        name: "builtins as the parent",
        src: include_str!("default_constructors/hosts.js"),
        spec: None,
    },
    Case {
        path: "construct-defaults",
        name: "the stack text",
        src: include_str!("default_constructors/stack.js"),
        spec: None,
    },
    Case {
        path: "construct-default-fields",
        name: "the order of the initializers, a throw, an object from the parent",
        src: include_str!("default_constructors/fields.js"),
        spec: None,
    },
    Case {
        path: "construct-default-fields",
        name: "the stack text",
        src: include_str!("default_constructors/stack.js"),
        spec: None,
    },
    Case {
        path: "construct-bound",
        name: "bound classes and functions, bound twice, as a new.target, with a Proxy",
        src: include_str!("default_constructors/bound.js"),
        spec: None,
    },
    Case {
        path: "reflect-construct",
        name: "each kind of list, the errors, the order of the reads",
        src: include_str!("default_constructors/reflect.js"),
        spec: None,
    },
    // ---- call-bound ----
    Case {
        path: "call-bound",
        name: "0 to 5 bound arguments, each call form, each kind of this",
        src: "function f() { 'use strict'; return [typeof this, this === o, new.target, arguments.length, Array.prototype.join.call(arguments)].join('|'); }\n\
              function g(a, b, c) { return [this === globalThis ? 'g' : typeof this, a, b, c, arguments.length].join('|'); }\n\
              var o = { p: 1 }, out = [], q = { };\n\
              for (var h of [f, g]) for (var t of [undefined, null, o, 5, 'x', true, Symbol.iterator]) for (var n = 0; n < 6; n++) {\n\
                var b = Function.prototype.bind.apply(h, [t].concat([1, 2, 3, 4, 5].slice(0, n))); q.b = b;\n\
                for (var i = 0; i < 3; i++) out.push(b(), b(i), b(i, 'y'), b(i, 'y', 'z', 9), q.b(), q.b(i), q.b(i, 1), q.b(i, 1, 2, 3), b.call(q, i), b.apply(q, [i, 2]), b(...[i, 1]), typeof new b(i)); }\n\
              print(out.join(' '));",
        spec: None,
    },
    Case {
        path: "call-bound",
        name: "targets: a host function, apply and call, a class, a proxy, a chain, generators",
        src: "var o = { p: 1 }, T = [], show = function () { return [typeof this, arguments.length, Array.prototype.join.call(arguments)].join('|'); };\n\
              class C { constructor(x) { this.x = x; } }\n\
              var fs = [Math.max.bind(null, 3), Math.max.bind(null), [].push.bind([1], 7), 'a-b'.split.bind('a-b', '-'), show.call.bind(show), show.call.bind(show, o, 1), show.apply.bind(show, o), show.apply.bind(show, o, [4, 5]),\n\
                Function.prototype.call.bind(Object.prototype.hasOwnProperty), C.bind(null, 1), show.bind(o, 1).bind(q, 2).bind(null, 3), new Proxy(show, {}).bind(o, 8), new Proxy(show, { apply: function (t, h, a) { return 'trap' + a.length + (h === o); } }).bind(o, 9),\n\
                (function* (a) { yield this === o; yield a; }).bind(o, 6), (async function (a) { return a; }).bind(o, 6), (() => 'arrow' + (this === globalThis)).bind(o), parseInt.bind(null, '12'), String.bind(null, 7), Array.from.bind(Array, 'ab')], q;\n\
              for (var i = 0; i < 40; i++) for (var j = 0; j < fs.length; j++) { var f = fs[j], r; try { r = i % 3 == 0 ? f() : i % 3 == 1 ? f(o, i % 5) : f([i % 7, 2], 'p', 1); if (r && r.next) r = [r.next().value, r.next().value]; r = r instanceof Promise ? 'promise' : String(r); } catch (e) { r = e.name + ': ' + e.message; } T.push(r); }\n\
              print(T.join(' ')); print(new (fs[9])().x, new (C.bind(null))(5).x, new (show.bind(o))() instanceof show, fs[0].name, fs[0].length, fs[2](1));",
        spec: None,
    },
    Case {
        path: "call-bound",
        name: "a throw in the target, its stack, a full stack, a bound function that changes while it runs",
        src: "'use strict'; function thrower(a) { throw new Error('in ' + a); } function host(x) { return null.x; }\n\
              var b = thrower.bind(null, 1), T = []; for (var i = 0; i < 30; i++) try { b(i); } catch (e) { T.push(e.message, e.stack); } print(T[0], T[1], T[59]);\n\
              try { [].reduce.bind([])(function () {}); } catch (e) { print(e.name, e.message, e.stack); }\n\
              var n = 0; function rec(a, b) { n++; return r2(a, b); } var r2 = rec.bind({}, 5); try { r2(6); } catch (e) { print(e.name, e.message, n > 100); }\n\
              var m = Math.max.bind(null, 1), k = 0; function deep() { k++; return deep2() + m(2); } var deep2 = deep.bind(null); try { deep2(); } catch (e) { print(e.name, k > 100); }\n\
              var log = []; function self(a) { log.push(a); if (a < 3) { bs = self.bind(null, a + 1); return bs() + a; } return a; } var bs = self.bind(null, 0); print(bs(), log.join());",
        spec: None,
    },
    Case {
        path: "call-bound",
        name: "a full stack: 64 places of the limit above the last frame",
        // `p2` has 1 register more than `p1`, so each `n` moves the last frame by 1 slot. No call but the
        // tried ones runs at the end of the stack.
        // (A frame of bytecode ends with more room than the getter `size` needs, the one of `Reflect.get` does not.)
        src: "var m = new Map([[1, 2]]), out = [], first, last, it = [1, 2].values(), b = function (a, c) { return arguments.length; }.bind(null, 1), h = Math.max.bind(null, 1), t = 'abc';\n\
              function deep(k) { try { return deep(k); } catch (e) { if (!first) return 0; first = false; var r = '';\n\
                try { r += m.size; } catch (x) { r += 'R'; } try { r += Reflect.get(m, 'size'); } catch (x) { r += 'R'; } try { r += typeof new Map(); } catch (x) { r += 'R'; } try { r += typeof new WeakSet(); } catch (x) { r += 'R'; }\n\
                try { r += it.next().done; } catch (x) { r += 'R'; } try { r += Math.floor(1.5); } catch (x) { r += 'R'; } try { r += Math.max(1, 2); } catch (x) { r += 'R'; } try { r += t.charCodeAt(1); } catch (x) { r += 'R'; }\n\
                try { r += b(); } catch (x) { r += 'R'; } try { r += b(1); } catch (x) { r += 'R'; } try { r += b(1, 2); } catch (x) { r += 'R'; } try { r += b(1, 2, 3); } catch (x) { r += 'R'; } try { r += h(); } catch (x) { r += 'R'; } try { r += h(7); } catch (x) { r += 'R'; }\n\
                last = r; return 1; } }\n\
              function p1(k, n) { return n > 0 ? p2(k - 1, n - 1) : k > 0 ? p1(k - 1, 0) : deep(1); }\n\
              function p2(k, n) { var q = k - 1; return n > 0 ? p2(q, n - 1) : k > 0 ? p1(q, 0) : deep(1); }\n\
              for (var n = 0; n < 64; n++) { first = true; last = 'none'; p1(64, n); out.push(last); }\n\
              print(out.some((s) => s.includes('R')), out.some((s) => !s.includes('R')), out.includes('none')); print(out.join(' '));",
        spec: None,
    },
    // ---- promise-then-get ----
    Case {
        path: "promise-then-get",
        name: "a promise from a handler, a resolve function and an async function: settled, \
               pending, rejected",
        src: "var log = [], res, pend = new Promise(function (r) { res = r; });\n\
              function show(n, p) { p.then(function (v) { log.push(n + '=' + v); }, function (e) { log.push(n + '!' + e); }); }\n\
              function gives(x) { return Promise.resolve().then(function () { return x; }); }\n\
              show('a', gives(Promise.resolve(1))); show('b', gives(pend)); show('c', gives(Promise.reject(3)));\n\
              show('d', new Promise(function (r) { r(Promise.resolve(4)); })); show('e', new Promise(function (r) { r(pend); }));\n\
              show('f', (async function () { return Promise.resolve(6); })()); show('g', (async function () { return pend; })());\n\
              var t = Promise.resolve(); for (let i = 0; i < 9; i++) t = t.then(function () { log.push('t' + i); if (i === 5) res('late'); });\n\
              t.then(function () { print(log.join()); });",
        spec: None,
    },
    Case {
        path: "promise-then-get",
        name: "each changed then is read: an own value, getter, throw and non-function, another \
               prototype, and Promise.prototype.then patched, a getter, deleted and put back",
        src: "var out = [], P = Promise.prototype, then0 = P.then, one = Promise.resolve(1);\n\
              function to(n, x) { then0.call(new Promise(function (r) { r(x); }), function (v) { out.push(n + '=' + v); }, function (e) { out.push(n + '!' + e); }); }\n\
              function says(n) { return function (f, r) { out.push(n + ' runs'); return then0.call(this, f, r); }; }\n\
              function own(v, d) { return Object.defineProperty(Promise.resolve(v), 'then', d); }\n\
              to('plain', one); to('plain', Promise.resolve(2));\n\
              to('value', own(3, { value: says('value') })); to('getter', own(4, { get: function () { out.push('getter read'); return then0; } }));\n\
              to('throw', own(5, { get: function () { throw 'T'; } })); to('number', own(6, { value: 6 }));\n\
              to('proto', Object.setPrototypeOf(Promise.resolve(7), { then: says('proto') }));\n\
              function back() { Object.defineProperty(P, 'then', { value: then0, writable: true, enumerable: false, configurable: true }); to('back', one); to('back', one); }\n\
              P.then = says('patched'); to('patched', one); back();\n\
              Object.defineProperty(P, 'then', { get: function () { out.push('P getter read'); return then0; } }); to('P getter', one); back();\n\
              delete P.then; to('gone', one); back();\n\
              var t = Promise.resolve(); for (var i = 0; i < 9; i++) t = t.then(); t.then(function () { print(out.join()); });",
        spec: None,
    },
    // ---- join-holes ----
    Case {
        path: "join-holes",
        name: "element kinds, sparse stores, objects, undefined and null, separators, lengths",
        src: "var J = Array.prototype.join, L = Array.prototype.toLocaleString, out = [];\n\
              function s(t) { return t.length + ':' + t.replace(/(.)\\1{3,}/g, function (m, c) { return c + '<' + m.length + '>'; }); }\n\
              function t(o) { out.push(s(J.call(o)), s(J.call(o, '')), s(J.call(o, '-+')), s(L.call(o))); }\n\
              function at(o, l) { for (var i = 0; i < l.length; i += 2) o[l[i]] = l[i + 1]; return o; }\n\
              t(at([], [3, 'a', 200, 'b', 201, null, 700, 'c'])); t(at([], [0, 1, 129, 2])); t(at([], [500, 1.5])); t(new Array(300)); t(new Array(64)); t(new Array(65));\n\
              t(new Array(300).fill(undefined)); t(at(new Array(400).fill(null), [399, 'z'])); t(at({ length: 900 }, [3, 'a', 200, 'b', 700, 'c'])); t({ length: 200, x: 1, '01': 2 });\n\
              t(at({ length: 200 }, [70, undefined, 140, 0])); t({ length: 300, 5: 'x', get 150() { return 'g'; } });\n\
              var far = []; far[200000] = 'end'; far.length = 200002; delete far[200000]; far.length = 900; far[800] = 'e'; t(far);\n\
              var acc = at([], [2, 'a', 300, 'b']); Object.defineProperty(acc, 150, { get: function () { acc[160] = 'late'; acc.length = 250; return 'G'; }, configurable: true }); t(acc);\n\
              var me = at([], [100, { toString: function () { me[180] = 'new'; return 'm'; } }, 400, 'end']); t(me);\n\
              var cut = at([], [100, { toString: function () { cut.length = 10; return 'cut'; } }, 400, 'end']); t(cut); t(function () {}); t(Object.assign(function () {}, { 90: 'f' }));\n\
              print(out.join('\\n'));",
        spec: None,
    },
    Case {
        path: "join-holes",
        name: "the prototype chain: index keys, getters, classes, proxies, strings, views, arguments",
        src: "var J = Array.prototype.join, L = Array.prototype.toLocaleString, out = [], log = [];\n\
              function s(t) { return t.length + ':' + t.replace(/(.)\\1{3,}/g, function (m, c) { return c + '<' + m.length + '>'; }); }\n\
              function t(o) { out.push(s(J.call(o)), s(J.call(o, '')), s(L.call(o))); }\n\
              function sp() { var a = []; a[3] = 'a'; a[200] = 'b'; a[330] = 'c'; return a; }\n\
              t(sp()); Array.prototype[180] = 'P'; t(sp()); Object.prototype[260] = 'O'; t(sp()); t({ length: 300 }); delete Array.prototype[180]; t(sp());\n\
              Object.defineProperty(Object.prototype, 260, { get: function () { return this.length; }, configurable: true }); t(sp()); delete Object.prototype[260]; t(sp());\n\
              for (var n of [1, 6, 9, 12]) { var C = Array; for (var i = 0; i < n; i++) C = class extends C {}; var c = new C(); c.length = 250; c[1] = n; t(c); C.prototype[170] = 'k'; t(c); }\n\
              var px = new Proxy([], { get: function (o, k) { log.push(k); return k === '140' ? 'T' : undefined; } });\n\
              function on(p) { return Object.setPrototypeOf(sp(), p); }\n\
              t(on(px)); out.push(log.length); t(on(new String('abc'))); t(on(__ta(1, __ab(8), 0, 8))); t(on((function () { return arguments; })(1, 2))); t(on(null)); t(on(new Array(320).fill(undefined)));\n\
              t(new Proxy(sp(), {})); t(Object.assign(new String('abc'), { 150: 'q' })); t(on(Object.defineProperty({}, 210, { value: 'v', writable: false })));\n\
              print(out.join('\\n'));",
        spec: None,
    },
];

/// The keyed-view case "each element type" (fast form): every Table 71 type, stores then
/// loads at one site each, three turns (a warm site); BigInts through the BigInt types.
const VIEW_TYPES_FAST: &str = "function ld(a, i) { return a[i]; } function st(a, i, v) { a[i] = v; }\n\
    function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
    var T = [0, 1, 2, 3, 4, 5, 6, 9, 10, 11], V = [1, -1, 300, 70000, -129, 2.5, -2.5, -0, NaN, 1e10, 0.1, 65520, 2147483648, 1 / 3], out = [];\n\
    for (var j = 0; j < T.length; j++) {\n\
      var a = __ta(T[j], __ab(80), 8, 8);\n\
      for (var r = 0; r < 3; r++) for (var i = 0; i < V.length; i++) { st(a, i % 8, V[i]); out.push(sh(ld(a, i % 8))); }\n\
      print(T[j], out.join()); out = [];\n\
    }\n\
    var b = __ta(7, __ab(16), 0, 2), c = __ta(8, __ab(16), 0, 2);\n\
    for (var r = 0; r < 3; r++) { st(b, 0, -1n); st(c, 0, -1n); st(b, 1, 2n ** 63n); st(c, 1, 2n ** 64n + 5n); }\n\
    print(ld(b, 0), ld(c, 0), ld(b, 1), ld(c, 1), ld(b, 2));";

/// The spec form of [`VIEW_TYPES_FAST`].
const VIEW_TYPES_SPEC: &str = "function ld(a, i) { return a[String(i)]; } function st(a, i, v) { a[String(i)] = v; }\n\
    function sh(x) { return Object.is(x, -0) ? '-0' : String(x); }\n\
    var T = [0, 1, 2, 3, 4, 5, 6, 9, 10, 11], V = [1, -1, 300, 70000, -129, 2.5, -2.5, -0, NaN, 1e10, 0.1, 65520, 2147483648, 1 / 3], out = [];\n\
    for (var j = 0; j < T.length; j++) {\n\
      var a = __ta(T[j], __ab(80), 8, 8);\n\
      for (var r = 0; r < 3; r++) for (var i = 0; i < V.length; i++) { st(a, i % 8, V[i]); out.push(sh(ld(a, i % 8))); }\n\
      print(T[j], out.join()); out = [];\n\
    }\n\
    var b = __ta(7, __ab(16), 0, 2), c = __ta(8, __ab(16), 0, 2);\n\
    for (var r = 0; r < 3; r++) { st(b, 0, -1n); st(c, 0, -1n); st(b, 1, 2n ** 63n); st(c, 1, 2n ** 64n + 5n); }\n\
    print(ld(b, 0), ld(c, 0), ld(b, 1), ld(c, 1), ld(b, 2));";

thread_local! {
    static OUT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn print<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut parts = Vec::new();
    for v in args.iter() {
        parts.push(cx.to_rust_string(v)?);
    }
    OUT.with(|o| o.borrow_mut().push(parts.join(" ")));
    Ok(Local::undefined())
}

// ---- the view makers of the keyed-view cases (TA-2 TA-KEYED; no JS constructor yet) ----

/// The number argument `i` as a byte count, offset or length; `None` when it is undefined.
fn arg_u64(args: &Args<'_>, i: usize) -> Option<u64> {
    let v = args.get(i);
    if v.is_undefined() {
        return None;
    }
    v.as_number().map(|n| n as u64)
}

/// `__ab(bytes, max)`: a new ArrayBuffer (null prototype), resizable to `max` if it is given.
fn host_ab<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let len = arg_u64(&args, 0).unwrap_or(0);
    Ok(cx
        .allocate_array_buffer(Local::null(), len, arg_u64(&args, 1))?
        .value())
}

/// `__sab(bytes, max)`: a new SharedArrayBuffer (null prototype), growable to `max` if given.
fn host_sab<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let len = arg_u64(&args, 0).unwrap_or(0);
    Ok(cx
        .allocate_shared_array_buffer(Local::null(), len, arg_u64(&args, 1))?
        .value())
}

/// `__ta(type, buffer, offset, length)`: a new TypedArray (null prototype) of the Table 71
/// row `type` on `buffer`; no `length`: a length-tracking view (a fixed one on a fixed-length
/// buffer).
fn host_ta<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let t = arg_u64(&args, 0).unwrap_or(0) as u8;
    let off = arg_u64(&args, 2).unwrap_or(0);
    Ok(cx
        .new_typed_array(Local::null(), t, args.get(1), off, arg_u64(&args, 3))?
        .value())
}

/// `__detach(buffer)`: DetachArrayBuffer with the undefined key.
fn host_detach<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.detach_array_buffer(args.get(0), Local::undefined())?;
    Ok(Local::undefined())
}

/// `__resize(buffer, n)`: `ArrayBuffer.prototype.resize`.
fn host_resize<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.array_buffer_resize(args.get(0), arg_u64(&args, 1).unwrap_or(0))?;
    Ok(Local::undefined())
}

/// `__grow(sab, n)`: `SharedArrayBuffer.prototype.grow`.
fn host_grow<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    cx.shared_array_buffer_grow(args.get(0), arg_u64(&args, 1).unwrap_or(0))?;
    Ok(Local::undefined())
}

/// `__setNumbers(o, from, ...values)`: `Cx::set_index_numbers(o, from, values)` (R39 A-3
/// HH-10 B-1); a TypeError for an `o` that is not an object or a value that is not a number.
fn host_set_numbers<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(o) = args.get(0).as_object() else {
        return Err(cx.throw_type_error("__setNumbers: not an object"));
    };
    let from = arg_u64(&args, 1).unwrap_or(0);
    let mut vs = Vec::new();
    for i in 2..args.len() {
        match args.get(i).as_number() {
            Some(d) => vs.push(d),
            None => return Err(cx.throw_type_error("__setNumbers: not a number")),
        }
    }
    cx.set_index_numbers(o, from, &vs)?;
    Ok(Local::undefined())
}

/// What a run gives: the printed lines and the uncaught exception.
type RunOut = (Vec<String>, Option<String>);

/// The Switch fast path hits of one run, by row name (P0-FASTHITS).
type Hits = Vec<(&'static str, u64)>;

/// Runs the sloppy script `SHOW + src` on a fresh isolate with the human fast paths `on` or
/// off; `stress`: a collection at each allocation, then the heap verifier. On a big stack
/// (debug builds and the overflow cases).
fn run(src: &'static str, on: bool, stress: bool) -> RunOut {
    run_hits(src, on, stress).0
}

/// [`run`], and the Switch fast path hits of the run (the counters are per thread, and the run
/// has its own thread).
fn run_hits(src: &'static str, on: bool, stress: bool) -> (RunOut, Hits) {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let text = format!("{SHOW}{src}");
            let unit = ep9_frontend::compile(
                &text,
                SourceOpts::script(Strictness::Sloppy),
                CompileOptions::default(),
            )
            .expect("the case compiles");
            let mut iso = Isolate::new(IsolateConfig {
                heap: HeapConfig {
                    gc_stress: u32::from(stress),
                    verify_after_gc: stress,
                    ..HeapConfig::default()
                },
                builtins: Some(&ep9_builtins::TABLE),
                ..IsolateConfig::default()
            })
            .expect("an isolate");
            iso.register_host_function("print", 1, print);
            for (name, n, f) in [
                ("__ab", 2, host_ab as ep9_vm::HostFn),
                ("__sab", 2, host_sab),
                ("__ta", 4, host_ta),
                ("__detach", 1, host_detach),
                ("__resize", 2, host_resize),
                ("__grow", 2, host_grow),
                ("__setNumbers", 2, host_set_numbers),
            ] {
                iso.register_host_function(name, n, f);
            }
            OUT.with(|o| o.borrow_mut().clear());
            let _ = ep9_vm::internals::take_fastdiff_hits();
            let r = iso.with_cx_checkpoint(|cx| {
                cx.set_human_fast_paths(on);
                cx.run_script(unit, "case.js").map(|_| ())
            });
            let out = OUT.with(|o| core::mem::take(&mut *o.borrow_mut()));
            let hits = ep9_vm::internals::take_fastdiff_hits();
            iso.collect_garbage();
            iso.verify_heap().expect("a valid heap");
            // The switch is process-wide and keyed by the isolate id: turn it on again, so
            // a dropped isolate leaves no id behind (else every later host call takes the
            // lock; M7-P0 JIT reviewer F5).
            let _ = iso.with_cx(|cx| {
                cx.set_human_fast_paths(true);
                Ok(())
            });
            ((out, r.err().map(|e| e.message)), hits)
        })
        .expect("a thread")
        .join()
        .expect("no panic")
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// The ep9 commit of this tree (a JSON string) and whether the tree has uncommitted changes to
/// tracked files (a JSON bool), from git; each is `null` when git cannot say (no git, no repo).
fn git_state() -> (String, String) {
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .arg("-C")
            .arg(env!("CARGO_MANIFEST_DIR"))
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let commit = git(&["rev-parse", "HEAD"]).map_or("null".to_string(), |c| json_str(&c));
    let dirty = git(&["status", "--porcelain", "--untracked-files=no"])
        .map_or("null".to_string(), |s| (!s.is_empty()).to_string());
    (commit, dirty)
}

fn report_path() -> PathBuf {
    match std::env::var_os("EP9_FASTDIFF_JSON") {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fastdiff.json"),
    }
}

#[test]
fn every_fast_path_has_a_case_and_every_case_a_fast_path() {
    for p in INVENTORY {
        let n = CASES.iter().filter(|c| c.path == p.id).count();
        assert!(n >= 1, "fast path {} has no case", p.id);
    }
    for c in CASES {
        let p = INVENTORY.iter().find(|p| p.id == c.path);
        let p = p.unwrap_or_else(|| panic!("case {:?} names no fast path {}", c.name, c.path));
        assert_eq!(
            c.spec.is_some(),
            p.off == Off::Guard,
            "case {:?}: a Guard row needs its spec form, a Switch row none",
            c.name
        );
    }
    let mut ids: Vec<&str> = INVENTORY.iter().map(|p| p.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), INVENTORY.len(), "an id twice");
    for (name, _) in STRESS_FORMS {
        let mut named = CASES.iter().filter(|c| c.name == *name);
        let (Some(c), None) = (named.next(), named.next()) else {
            panic!("stress form {name:?}: not exactly 1 case with this name");
        };
        let p = INVENTORY.iter().find(|p| p.id == c.path).expect("a row");
        assert!(has_stress_run(p, c), "stress form {name:?}: no stress run");
        assert!(stress_form(c).is_some());
    }
}

/// The hits of the row `id` in `h` (0 if it is not a counted row).
fn hits_of(h: &Hits, id: &str) -> u64 {
    h.iter().find(|(n, _)| *n == id).map_or(0, |(_, n)| *n)
}

/// The GC stress forms (TEST-SPLIT): for a case whose stress run is long, its name and the
/// changes to its text that make its stress form. Each `from` must occur exactly once in the
/// text. [`check_case`] runs the stress form under GC stress and compares it with the run of
/// the stress form without stress, and that run with the run of the stress form with the fast
/// paths off (the spec steps). The case runs on and off do not change.
///
/// "the T0 forward: packed Arrays in a loop": a collection at each allocation takes time in
/// proportion to the live heap, and `r` grows in each loop. So the stress run of its 300
/// loops took about 99% of the time of this test (595 of 602 s, macOS debug). The stress
/// form has 60 loops, and the 2 list changes are at 30 and 40 (300, 150 and 200 divided by
/// 5). The 3 parts of the loop have 31, 10 and 19 loops. Each part has more loops than the
/// feedback threshold (8 calls; `st` has 1 call in each loop). So in each part, each call of
/// the loop takes the same path as in the case: the T0 forward before and after the callee
/// has a vector, the cold forward (the call that makes the vector, and `big` after its
/// change: a double list), the host apply and its spec steps (a primitive `this`, and a hole
/// that reads `Array.prototype` after the second change), and the forward of 40 arguments.
const STRESS_FORMS: &[(&str, &[(&str, &str)])] = &[
    (
        "the T0 forward: packed Arrays in a loop",
        &[
            ("i < 300", "i < 60"),
            ("i == 150", "i == 30"),
            ("i == 200", "i == 40"),
        ],
    ),
    (
        "split by a string, by the empty string, with limits, and more than 64 pieces",
        &[("STEP = 1", "STEP = 41")],
    ),
    (
        "replace and replaceAll with a string pattern",
        &[("STEP = 1", "STEP = 41")],
    ),
    (
        "each operation on patterns, flags and subjects: the result, lastIndex, the static values",
        &[("STEP = 17", "STEP = 431")],
    ),
    (
        "63 to 129 matches: empty ones, code points, captures, templates, functions, names",
        &[("STEP = 3", "STEP = 67")],
    ),
    (
        "user code that changes the RegExp or its prototype between the steps",
        &[("STEP = 1", "STEP = 7")],
    ),
    (
        "a function receiver: static methods, apply and call, bound functions, a throw",
        &[("i < 30", "i < 3")],
    ),
    (
        "new and super with a spread: constructor kinds, new.target, results and errors",
        &[("(var x of L)", "(var x of [L[4]])"), ("i < 40", "i < 3")],
    ),
    (
        "a spread operand that other code reads, changes or keeps",
        &[("i < 40", "i < 3")],
    ),
    (
        "receivers, callee kinds, argument counts and element kinds",
        &[
            ("i < 700", "i < 80"),
            ("(var x of L)", "(var x of [L[0], L[2], L[4]])"),
        ],
    ),
];

/// Whether case `c` of row `p` has a GC stress run: a Switch row's case, except a stack
/// overflow case (it fills the VM stack, and each collection would scan it).
fn has_stress_run(p: &FastPath, c: &Case) -> bool {
    p.off == Off::Switch && !c.name.contains("stack overflow")
}

/// The GC stress form of case `c` ([`STRESS_FORMS`]), or `None` if it has none. Panics if a
/// change does not occur exactly once in the text.
fn stress_form(c: &Case) -> Option<&'static str> {
    let (_, changes) = STRESS_FORMS.iter().find(|(name, _)| *name == c.name)?;
    let mut s = c.src.to_string();
    for (from, to) in *changes {
        let n = s.matches(from).count();
        assert_eq!(n, 1, "case {:?}: {from:?} {n} times, not once", c.name);
        s = s.replacen(from, to, 1);
    }
    // `run` moves the text into its thread, so the text must be `'static`: a small leak.
    Some(Box::leak(s.into_boxed_str()))
}

/// The names of the fast paths with at least 1 hit in `h`.
fn took(h: &Hits) -> Vec<&'static str> {
    h.iter().filter(|h| h.1 > 0).map(|h| h.0).collect()
}

/// Runs case `c` on and off (and its spec form, and for a Switch row under GC stress with the
/// fast paths on, as the case or as its stress form; a stress form also runs without stress,
/// on and off): the mismatches, the number of runs and the hits of its row (on, off).
fn check_case(c: &Case) -> (Vec<String>, usize, (u64, u64)) {
    let started = std::time::Instant::now();
    let p = INVENTORY.iter().find(|p| p.id == c.path).expect("a row");
    let label = format!("{} / {}", c.path, c.name);
    let mut mismatches = Vec::new();
    let (on, hits_on) = run_hits(c.src, true, false);
    let (off, hits_off) = run_hits(c.src, false, false);
    let hits = (hits_of(&hits_on, p.id), hits_of(&hits_off, p.id));
    let mut runs = 2;
    if on.1.is_some() {
        mismatches.push(format!("{label}: uncaught {:?}", on.1));
    }
    if on != off {
        mismatches.push(format!("{label}: on {on:?}\n  off {off:?}"));
    }
    if let Some(spec) = c.spec {
        let s = run(spec, true, false);
        let s_off = run(spec, false, false);
        runs += 2;
        if s != on {
            mismatches.push(format!("{label}: fast {on:?}\n  spec {s:?}"));
        }
        if s != s_off {
            mismatches.push(format!("{label}: spec on {s:?}\n  spec off {s_off:?}"));
        }
    }
    // A Switch row's fast path under GC stress (a collection at each allocation). The stack
    // overflow cases fill the VM stack, and each collection would scan it: no stress there.
    // A case with a stress form runs that form, and its run without stress is the reference.
    // The reference must be the run of the form with the fast paths off (the spec steps), as
    // `on == off` is for the case. The stress run of the form must also take the fast paths
    // that the case run takes.
    if has_stress_run(p, c) {
        if let Some(form) = stress_form(c) {
            let (want, _) = run_hits(form, true, false);
            let want_off = run(form, false, false);
            let (st, st_hits) = run_hits(form, true, true);
            runs += 3;
            if want.1.is_some() {
                mismatches.push(format!("{label}: GC stress form: uncaught {:?}", want.1));
            }
            if want != want_off {
                mismatches.push(format!(
                    "{label}: GC stress form: on {want:?}\n  off {want_off:?}"
                ));
            }
            if st != want {
                mismatches.push(format!("{label}: GC stress: {st:?}\n  want {want:?}"));
            }
            if took(&st_hits) != took(&hits_on) {
                mismatches.push(format!(
                    "{label}: GC stress form: fast paths {:?}\n  want {:?}",
                    took(&st_hits),
                    took(&hits_on)
                ));
            }
        } else {
            let st = run(c.src, true, true);
            runs += 1;
            if st != on {
                mismatches.push(format!("{label}: GC stress: {st:?}\n  want {on:?}"));
            }
        }
    }
    eprintln!("{label}: {:.1} s", started.elapsed().as_secs_f64());
    (mismatches, runs, hits)
}

#[test]
fn every_fast_path_matches_its_spec_steps() {
    if let Some(dir) = std::env::var_os("EP9_FASTDIFF_DUMP") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (i, c) in CASES.iter().enumerate() {
            let print = "var print = typeof print === 'function' ? print : console.log;\n";
            std::fs::write(
                dir.join(format!("{i:02}-fast.js")),
                format!("{print}{SHOW}{}", c.src),
            )
            .unwrap();
            if let Some(spec) = c.spec {
                std::fs::write(
                    dir.join(format!("{i:02}-spec.js")),
                    format!("{print}{SHOW}{spec}"),
                )
                .unwrap();
            }
        }
    }
    let only = std::env::var("EP9_FASTDIFF_ONLY").ok();
    let todo: Vec<&Case> = CASES
        .iter()
        .filter(|c| {
            only.as_deref()
                .is_none_or(|o| c.path.contains(o) || c.name.contains(o))
        })
        .collect();
    assert!(
        !todo.is_empty(),
        "EP9_FASTDIFF_ONLY={only:?} matches no case"
    );
    // The cases run in parallel (each run on its own isolate and thread).
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get().min(8));
    std::thread::scope(|sc| {
        for _ in 0..workers {
            sc.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(c) = todo.get(i) else { break };
                    let r = check_case(c);
                    results.lock().unwrap().push((i, r));
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, _)| *i);
    let mut mismatches = Vec::new();
    let mut per_path = std::collections::BTreeMap::<&str, usize>::new();
    let mut hits = std::collections::BTreeMap::<&str, (u64, u64)>::new();
    let mut runs = 0;
    for (i, (m, n, (h_on, h_off))) in results {
        *per_path.entry(todo[i].path).or_default() += m.len();
        let h = hits.entry(todo[i].path).or_default();
        (h.0, h.1) = (h.0 + h_on, h.1 + h_off);
        mismatches.extend(m);
        runs += n;
    }
    // P0-FASTHITS: each Switch row whose cases ran took its fast path, and never with the fast
    // paths off.
    for p in INVENTORY.iter().filter(|p| p.off == Off::Switch) {
        let Some(&(h_on, h_off)) = hits.get(p.id) else {
            continue;
        };
        if h_on == 0 {
            mismatches.push(format!("{}: no case took the fast path (0 hits on)", p.id));
            *per_path.entry(p.id).or_default() += 1;
        }
        if h_off != 0 {
            mismatches.push(format!("{}: {h_off} hits with the fast paths off", p.id));
            *per_path.entry(p.id).or_default() += 1;
        }
    }
    let (commit, dirty) = git_state();
    let mut j = format!(
        "{{\"schema\":\"ep9-fastdiff/v1\",\"commit\":{commit},\"dirty\":{dirty},\"fast_paths\":["
    );
    for (i, p) in INVENTORY.iter().enumerate() {
        // With EP9_FASTDIFF_ONLY, a path whose cases did not run has 0 cases in this report.
        let n = todo.iter().filter(|c| c.path == p.id).count();
        let off = if p.off == Off::Switch {
            "switch"
        } else {
            "guard"
        };
        let h = if p.off == Off::Switch {
            let (h_on, h_off) = hits.get(p.id).copied().unwrap_or((0, 0));
            format!("\"hits_on\":{h_on},\"hits_off\":{h_off},")
        } else {
            String::new()
        };
        let _ = write!(
            j,
            "{}{{\"name\":{},\"site\":{},\"off\":\"{off}\",\"cases\":{n},\"mismatches\":{},{h}\"what\":{}}}",
            if i > 0 { "," } else { "" },
            json_str(p.id),
            json_str(p.site),
            per_path.get(p.id).copied().unwrap_or(0),
            json_str(p.what)
        );
    }
    let _ = write!(
        j,
        "],\"paths\":{},\"cases\":{},\"runs\":{runs},\"mismatches\":{},\"details\":[",
        INVENTORY.len(),
        todo.len(),
        mismatches.len()
    );
    for (i, m) in mismatches.iter().enumerate() {
        let _ = write!(j, "{}{}", if i > 0 { "," } else { "" }, json_str(m));
    }
    j.push_str("]}\n");
    let path = report_path();
    std::fs::write(&path, &j).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    println!("FASTDIFF report: {}\n{j}", path.display());
    assert!(
        mismatches.is_empty(),
        "{} FASTDIFF mismatches:\n{}",
        mismatches.len(),
        mismatches.join("\n")
    );
}
