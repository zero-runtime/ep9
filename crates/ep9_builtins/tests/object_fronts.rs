//! JS-level tests of the fronts of the slow object paths: a named load or store on an object in
//! dictionary mode (`ep9_vm` `interp/slow/property.rs`, DICT-FRONT), the traps of a proxy handler
//! and the invariant checks after a trap (`proxy.rs`, TRAP-CACHE), and the kept hashes of small
//! int32 keys (`ordered_table.rs`, INT-HASH). A front may only be faster: every script gives the
//! lines that node gives.
//!
//! The scripts and their expected lines are in `object_fronts/`. A `.txt` file is the output of
//! node (`print` = the arguments as strings, joined by a space), so an engine without the fronts
//! passes too. Each script warms its sites `N` times, and no line depends on `N`: it runs with a
//! big `N`, and with a small one and a collection before every allocation (a collection empties
//! the trap cache and the shape lookup cache). Every run has a time guard.

mod common;

use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

/// Runs `src` on a thread with a big stack (debug builds have no tail calls). Panics if it does
/// not answer in `seconds`.
fn run(what: &str, src: String, stress: bool, seconds: u64) -> Result<Vec<String>, String> {
    let (tx, rx) = channel();
    let t = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            let _ = tx.send(common::run(&src, stress));
        })
        .expect("a thread");
    match rx.recv_timeout(Duration::from_secs(seconds)) {
        Ok(r) => {
            t.join().expect("no panic");
            r
        }
        Err(RecvTimeoutError::Timeout) => panic!("{what}: no answer in {seconds} s"),
        Err(RecvTimeoutError::Disconnected) => panic!("{what}: the script thread panicked"),
    }
}

/// `T(f)`: the text of `f()`, or of what it throws.
const PRELUDE: &str = "function T(f) {\n\
       try { return String(f()); } catch (e) { return e.constructor.name + ': ' + e.message; }\n\
     }\n";

/// Runs `src` with `N` = 60, then with `N` = 8 under GC stress; both must print `want`.
fn check(name: &str, src: &str, want: &str) {
    let want: Vec<String> = want.lines().map(str::to_string).collect();
    for (n, stress, seconds) in [(60, false, 120), (8, true, 300)] {
        let what = format!("{name} (N = {n}, GC stress {stress})");
        let got = run(
            &what,
            format!("{PRELUDE}var N = {n};\n{src}"),
            stress,
            seconds,
        );
        assert_eq!(got.as_ref(), Ok(&want), "{what}");
    }
}

macro_rules! file {
    ($name:literal) => {
        include_str!(concat!("object_fronts/", $name))
    };
}

/// A dictionary-mode receiver at a warm site: the value, the kind and the presence of the
/// property change; accessors, read-only and missing properties, frozen objects; functions,
/// arrays, wrappers and arguments objects; a proxy, an arguments object and elements on the
/// chain; a megamorphic site.
#[test]
fn a_dictionary_mode_receiver_at_a_warm_site() {
    check("dict", file!("dict.js"), file!("dict.txt"));
}

/// The traps of a handler after a warm "no trap" and a warm trap: a new value, a delete, an
/// accessor, a trap from the prototype chain and from `Object.prototype`; every kind of handler;
/// each of the 13 traps.
#[test]
fn a_trap_that_comes_and_goes() {
    check("traps", file!("traps.js"), file!("traps.txt"));
}

/// §10.5.7-10.5.9: the invariants of the has, get and set traps for each kind of target property,
/// and a trap that changes the target.
#[test]
fn the_invariants_after_a_trap() {
    check(
        "invariants",
        file!("invariants.js"),
        file!("invariants.txt"),
    );
}

/// Number keys around the bound of the kept hashes, -0, NaN, a BigInt and equal texts; objects
/// that are keys and then go to dictionary mode.
#[test]
fn number_and_object_keys_of_a_map() {
    check("map_keys", file!("map_keys.js"), file!("map_keys.txt"));
}

/// What a front hands on: a new key on a dictionary-mode receiver, for each kind of object on its
/// chain; `length` and the indices of an Array as string keys; a trap that a class instance
/// inherits, with a change at each place on the way to it.
#[test]
fn a_front_hands_on_what_it_does_not_answer() {
    check("misses", file!("misses.js"), file!("misses.txt"));
}

/// A random walk over all of it. The expected (lines, hash) are the ones of node.
#[test]
fn a_random_walk_gives_the_log_of_node() {
    let src = file!("random.js");
    for (seed, steps, stress, want) in [
        (1, 4000, false, "6345 -1573582395"),
        (2, 4000, false, "5708 -1409230174"),
        (3, 4000, false, "5063 910252207"),
        (4, 4000, false, "5099 1573258336"),
        (5, 300, true, "350 101069605"),
        (6, 300, true, "328 351604574"),
    ] {
        let what = format!("seed {seed}, {steps} steps, GC stress {stress}");
        let text = format!("var SEED = {seed}, STEPS = {steps};\n{src}");
        let got = run(&what, text, stress, 300);
        assert_eq!(got, Ok(vec![String::from(want)]), "{what}");
    }
}
