//! A program that uses ep9 as a library loads no native code unless it says so: `RuntimeOptions::addons` is off
//! by default, also in a build with the feature `napi`. (`ep9 run` says so: `ep9_cli/tests/addons.rs`.)

use std::sync::{Arc, Mutex};

use ep9_rt::{Entry, RuntimeOptions, Stdio};

#[test]
fn a_library_host_loads_no_addon() {
    assert!(!RuntimeOptions::default().addons);
    let dir = std::env::temp_dir().join(format!("ep9-rt-addons-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a test directory");
    // It is no library: a loader that ran would say so (ERR_DLOPEN_FAILED).
    std::fs::write(dir.join("x.node"), b"no library").expect("a file");
    let main = dir.join("main.cjs");
    let code = "\
const file = require.resolve('./x.node');
const { createRequire } = require('node:module');
for (const load of [() => require(file), () => process.dlopen({ exports: {} }, file), () => createRequire(file)(file)]) {
  try { load(); console.log('loaded'); } catch (e) { console.log(e.code); }
}
import('./x.node').then(() => console.log('loaded'), (e) => console.log(e.code));
";
    std::fs::write(&main, code).expect("the program");
    let out = Arc::new(Mutex::new(Vec::new()));
    let _ = ep9_rt::run(RuntimeOptions {
        entry: Entry::File(main),
        stdio: Stdio::Capture(Arc::clone(&out)),
        ..RuntimeOptions::default()
    });
    let text = String::from_utf8(out.lock().expect("the output").clone()).expect("UTF-8");
    let _ = std::fs::remove_dir_all(&dir);
    let off = "ERR_DLOPEN_DISABLED\n".repeat(4);
    let shown: String = text
        .lines()
        .filter(|l| !l.starts_with('('))
        .fold(String::new(), |s, l| s + l + "\n");
    assert_eq!(shown, off, "{text}");
}
