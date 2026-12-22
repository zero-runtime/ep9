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
