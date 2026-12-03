//! The arm switch `EP9_SET_ARM` of the car 3 read head (`ep9_platform::set_arm`; car 3 design
//! 1.3, the K-2 fix), through the built `ep9` binary: not set, `0` and each 2-hex-digit value
//! inside the built bits run the script; any other value ends the process at its first isolate,
//! before any JS runs, with one error line and exit code 2. The read head only: a merge head has
//! no switch and no such test.

use std::process::Command;

struct Out {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// `ep9 -e <src>` with `EP9_SET_ARM` set to `arm` (`None`: not set).
fn ep9_arm(arm: Option<&str>, src: &str) -> Out {
    let mut c = Command::new(env!("CARGO_BIN_EXE_ep9"));
    c.args(["-e", src])
        .env_remove("EP9_SET_ARM")
        .env_remove("EP9_CLI_FAULT")
        .env_remove("RUST_BACKTRACE");
    if let Some(a) = arm {
        c.env("EP9_SET_ARM", a);
    }
    let out = c.output().expect("run ep9");
    Out {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Megamorphic named loads, stores and defines (the 4 ring opcodes of the K side) and a sum.
const RING: &str = "var s = 0, a = [];\n\
    for (var i = 0; i < 3000; i++) {\n\
      var o = {}; o['p' + (i % 9)] = i; o.x = i; var q = { y: o.x, ['k' + (i % 5)]: 1 };\n\
      s += o.x + q.y; a.push(o);\n\
    }\n\
    for (var j = 0; j < a.length; j++) { s -= a[j].x; }\n\
    print(s)";

#[test]
fn not_set_0_and_each_built_2_digit_value_run_the_script() {
    let want = ep9_arm(None, RING);
    assert_eq!(want.code, Some(0), "{}", want.stderr);
    assert_eq!(want.stdout, "4498500\n");
    assert_eq!(want.stderr, "");
    for arm in [
        "0", "00", "01", "02", "03", "0F", "0D", "10", "1F", "1d", "0e",
    ] {
        let o = ep9_arm(Some(arm), RING);
        assert_eq!(o.code, Some(0), "EP9_SET_ARM={arm}: {}", o.stderr);
        assert_eq!(o.stdout, want.stdout, "EP9_SET_ARM={arm}");
        assert_eq!(o.stderr, "", "EP9_SET_ARM={arm}");
    }
}

#[test]
fn any_other_value_ends_the_process_before_any_js_runs() {
    for arm in [
        "K", "L", "H", "S", "1", "F", "000", "0F0", "0x0F", " 0F", "0F ", "20", "3F", "FF", "80",
        "0G", "-1",
    ] {
        let o = ep9_arm(Some(arm), "print('ran')");
        assert_eq!(o.code, Some(2), "EP9_SET_ARM={arm:?}: {}", o.stderr);
        assert_eq!(o.stdout, "", "EP9_SET_ARM={arm:?}: no JS ran");
        let first = o.stderr.lines().next().unwrap_or("");
        assert!(
            first.starts_with("ep9: EP9_SET_ARM=") && o.stderr.lines().count() == 1,
            "EP9_SET_ARM={arm:?}: {}",
            o.stderr
        );
    }
}
