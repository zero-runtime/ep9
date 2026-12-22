//! Tests of the clock and time-zone methods (`abi/time.rs`) (owner M3-P1 B-DATE): the `Cx`
//! methods give what ep9_platform gives, the clock moves forward, and a local time maps back
//! to its UTC time.

use super::{config, isolate};
use crate::{Cx, Dispatch, Isolate};

/// Runs `f` with a builtin-ABI context of a fresh isolate.
fn with_cx<R>(f: impl FnOnce(&mut Cx<'_>) -> R) -> R {
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let iso: &mut Isolate = &mut iso;
    let mut cx = Cx::new(&mut iso.cx);
    f(&mut cx)
}

#[test]
fn now_epoch_ns_is_the_platform_clock() {
    with_cx(|cx| {
        let before = ep9_platform::time::now_epoch_ns();
        let now = cx.now_epoch_ns();
        let after = ep9_platform::time::now_epoch_ns();
        assert!(before <= now && now <= after, "{before} {now} {after}");
        // After 2020-01-01T00:00:00Z.
        assert!(now > 1_577_836_800_000_000_000);
    });
}

#[test]
fn local_tz_offset_ms_is_the_platform_offset() {
    with_cx(|cx| {
        // 2021-01-15 and 2021-07-15 (UTC noon): a zone with DST has two offsets here.
        for t in [
            1_610_712_000_000.0,
            1_626_350_400_000.0,
            0.0,
            -8.64e15,
            8.64e15,
        ] {
            for is_utc in [true, false] {
                assert_eq!(
                    cx.local_tz_offset_ms(t, is_utc),
                    ep9_platform::time::local_offset_ms(t, is_utc)
                );
            }
            // LocalTime then UTC gives t back outside a repeated hour.
            let local = t + cx.local_tz_offset_ms(t, true);
            assert_eq!(local - cx.local_tz_offset_ms(local, false), t);
        }
        assert_eq!(cx.local_tz_offset_ms(f64::NAN, true), 0.0);
    });
}

/// The offset table of the thread changes no answer: each time gives the platform's offset when
/// its second is new, when it is in the table, and after other seconds took its entry.
#[test]
fn offset_table_gives_the_platform_offsets() {
    let mut times = Vec::new();
    // Every 45 minutes of 2021 (two changes in most zones with DST), one second before and one
    // millisecond after it.
    for i in 0..(365 * 32) {
        let t = 1_609_459_200_000.0 + f64::from(i) * 2_700_000.0;
        times.extend([t, t - 1000.0, t + 1.0]);
    }
    // Before 1970, the ends of the range (a local time is outside it), far outside, a fraction.
    times.extend([-1.0, -999.0, -1000.0, -1001.0, 999.0, 1000.0, 1e12 + 0.5]);
    times.extend([8.64e15, 8.64e15 + 86_400_000.0, 8.64e15 + 172_800_001.0]);
    times.extend([-8.64e15, -8.64e15 - 86_400_000.0, 1e18, -1e100, -0.0]);
    let mut x = 0x2545_F491_4F6C_DD1Du64;
    for _ in 0..4000 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        times.push((x % 17_280_000_000_000_000) as f64 - 8.64e15);
        // Seconds that fall on few entries: whole days apart.
        times.push((x % 40_000) as f64 * 86_400_000.0);
    }
    with_cx(|cx| {
        for (i, &t) in times.iter().enumerate() {
            for is_utc in [true, false] {
                let want = ep9_platform::time::local_offset_ms(t, is_utc);
                for _ in 0..2 {
                    assert_eq!(cx.local_tz_offset_ms(t, is_utc), want, "{t} {is_utc}");
                }
            }
            if i % 1000 == 0 {
                cx.now_epoch_ns();
            }
        }
    });
}

/// The zones of [`zone_ranges_give_the_platform_offsets_at_every_change`]: two changes per year on
/// both halves of the earth, offsets that are no whole hour (Asia/Kathmandu, Australia/Lord_Howe
/// with half an hour of summer time, Africa/Monrovia and Europe/Amsterdam with seconds), a day that
/// did not exist (Pacific/Apia), a month of another offset each year (Africa/Casablanca), offsets
/// for 4 days (Africa/Freetown 1939, where the system has the older data) and for one week
/// (America/Recife 2000, Asia/Gaza from 2040 on) and changes with two steps in 3 weeks
/// (Europe/Riga 1944); a rule and a file name that is no zone.
#[cfg(unix)]
const ZONES: &[&str] = &[
    "UTC",
    "America/New_York",
    "America/St_Johns",
    "America/Caracas",
    "America/Recife",
    "Europe/London",
    "Europe/Dublin",
    "Europe/Amsterdam",
    "Europe/Riga",
    "Africa/Casablanca",
    "Africa/Freetown",
    "Africa/Monrovia",
    "Africa/Tunis",
    "Asia/Shanghai",
    "Asia/Kolkata",
    "Asia/Kathmandu",
    "Asia/Tehran",
    "Asia/Gaza",
    "Australia/Lord_Howe",
    "Pacific/Apia",
    "Antarctica/Troll",
    "EST5EDT",
    "A0B,J100,J103",
    "/no/such/file",
];

/// Every change of the offset from 1900 to 2100 of the zone in `TZ` (found by the platform's
/// offsets, half a day apart), and around each one: `Cx::local_tz_offset_ms` gives the platform's
/// offset, forwards, backwards and with other times between, for a UTC and for a local time.
#[test]
#[cfg(unix)]
fn zone_ranges_child() {
    use ep9_platform::time::local_offset_ms;
    if std::env::var_os("EP9_ZONE_RANGES_CHILD").is_none() {
        return;
    }
    const YEAR: i64 = 31_556_952;
    let at = |s: i64| local_offset_ms((s * 1000) as f64, true);
    let (mut changes, mut s) = (Vec::new(), -70 * YEAR);
    let mut offset = at(s);
    while s < 130 * YEAR {
        let next = s + 43_200;
        if at(next) != offset {
            let (mut a, mut b) = (s, next);
            while b - a > 1 {
                let m = a + (b - a) / 2;
                if at(m) == offset {
                    a = m;
                } else {
                    b = m;
                }
            }
            changes.push(b);
            offset = at(next);
        }
        s = next;
    }
    with_cx(|cx| {
        let mut check = |s: i64| {
            for ms in [0, 999] {
                let t = (s * 1000 + ms) as f64;
                for is_utc in [true, false] {
                    let got = cx.local_tz_offset_ms(t, is_utc);
                    assert_eq!(got, local_offset_ms(t, is_utc), "{t} {is_utc}");
                }
            }
        };
        let near = [
            -7 * 86_400,
            -90_000,
            -3601,
            -1,
            0,
            1,
            1800,
            3600,
            90_000,
            6 * 86_400,
        ];
        for &c in changes.iter().chain(changes.iter().rev()) {
            // Days in order over the change, before any second next to it.
            (-20..20).for_each(|i| check(c + i * 84_267));
            near.iter().for_each(|d| check(c + d));
            near.iter().rev().for_each(|d| check(c + d));
            // The offsets of the two sides as a local time: the skipped and the repeated hour.
            for d in [at(c - 1), at(c)] {
                [-1, 0, 1]
                    .iter()
                    .for_each(|e| check(c + d as i64 / 1000 + e));
            }
        }
        // Dates in order, as a calendar or a log has them; the ends of the Date range.
        for i in 0..4000 {
            check(1_167_000_000 + i * 84_267);
            check(-2_000_000_000 - i * 3_601);
        }
        for s in [
            -8_640_000_000_000i64,
            8_640_000_000_000,
            1 << 40,
            -(1 << 40),
        ] {
            (0..40).for_each(|i| check(s - s.signum() * i * 700_000));
        }
    });
    println!("{} changes", changes.len());
}

/// The offsets from the ranges of one offset (`tz_offsets.rs`) are the platform's for [`ZONES`]. A
/// child process per zone: the C runtime reads `TZ` once on Linux.
#[test]
#[cfg(unix)]
fn zone_ranges_give_the_platform_offsets_at_every_change() {
    let run = |tz: &str| {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args(["tests::time::zone_ranges_child", "--exact", "--nocapture"])
            .env("EP9_ZONE_RANGES_CHILD", "1")
            .env("TZ", tz)
            .output()
            .unwrap()
    };
    for tz in ZONES {
        let out = run(tz);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "TZ={tz} failed:\n{text}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// A new zone is seen when the clock moves to another second, and without the clock after at most
/// `REFRESH` answers (`tz_offsets.rs`). macOS only: there the C runtime reads `TZ` at each
/// call. It runs in a child process, as it changes the environment.
#[test]
#[cfg(target_os = "macos")]
fn a_new_zone_is_seen() {
    if std::env::var_os("EP9_NEW_ZONE_CHILD").is_none() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["tests::time::a_new_zone_is_seen", "--exact", "--nocapture"])
            .env("EP9_NEW_ZONE_CHILD", "1")
            .env("TZ", "Asia/Tokyo")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{text}");
        return;
    }
    // SAFETY: this child process runs one test, and no other thread of it reads the environment.
    let set_zone = |tz: &str| unsafe { std::env::set_var("TZ", tz) };
    with_cx(|cx| {
        const HOUR: f64 = 3_600_000.0;
        // 2021-01-15 and days after it, UTC noon.
        let at = |day: i32| 1_610_712_000_000.0 + f64::from(day) * 86_400_000.0;
        let ns = cx.now_epoch_ns();
        for day in 0..40 {
            assert_eq!(cx.local_tz_offset_ms(at(day), true), 9.0 * HOUR);
        }
        set_zone("America/New_York");
        crate::tz_offsets::note_clock(ns + 2_000_000_000);
        for day in 0..40 {
            assert_eq!(cx.local_tz_offset_ms(at(day), true), -5.0 * HOUR);
        }
        set_zone("Asia/Kolkata");
        let last = (0..=crate::tz_offsets::REFRESH as i32)
            .map(|i| cx.local_tz_offset_ms(at(i % 40), true))
            .last();
        assert_eq!(last, Some(5.5 * HOUR));
    });
}
