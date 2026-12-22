//! Throw-away diagnosis of a bench branch: which conservative root holds much memory.
#![allow(missing_docs, clippy::all)]

use crate::trace::Tracer;

pub(crate) fn level() -> u32 {
    static L: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *L.get_or_init(|| std::env::var("EP9_DIAG").ok().and_then(|v| v.parse().ok()).unwrap_or(0))
}

use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
/// The watched stack place and its word, if it held the word at the last look, the last look's
/// name, the lines printed, the clears since the last GC and the stack pointer of the last one.
static PLACE: AtomicUsize = AtomicUsize::new(0);
static WORD: AtomicUsize = AtomicUsize::new(0);
static HELD: AtomicU32 = AtomicU32::new(0);
static LAST: AtomicU32 = AtomicU32::new(0);
static LINES: AtomicU32 = AtomicU32::new(0);
static CLEARS: AtomicU32 = AtomicU32::new(0);
static CLEAR_SP: AtomicUsize = AtomicUsize::new(0);
static ASKS: AtomicU32 = AtomicU32::new(0);
const NAMES: [&str; 6] = ["gc", "alloc_slow in", "alloc_slow out", "poll", "clear due", "?"];

/// A look at the watched place; prints when its state changed.
#[inline(always)]
pub(crate) fn look(at: u32) {
    if at == 3 || at == 4 {
        ASKS.fetch_add(1, Relaxed);
    }
    if at == 4 {
        CLEARS.fetch_add(1, Relaxed);
        CLEAR_SP.store(ep9_platform::stack_pointer(), Relaxed);
    }
    let p = PLACE.load(Relaxed);
    if p != 0 {
        look_at(p, at);
    }
}

#[cold]
#[inline(never)]
fn look_at(p: usize, at: u32) {
    let w = unsafe { ep9_platform::load_word(p) };
    let held = u32::from(w == WORD.load(Relaxed));
    let (was, last) = (HELD.swap(held, Relaxed), LAST.swap(at, Relaxed));
    if was != held && LINES.fetch_add(1, Relaxed) < 40 {
        let sp = ep9_platform::stack_pointer();
        let f: Vec<String> = unsafe { stack() }.iter().take(14).map(|f| format!("{:#x}@{}", f.0, f.1 as isize - p as isize)).collect();
        eprintln!(
            "diag watch {} between '{}' and '{}' now={w:#x} place-sp={} frames(rva@rsp-place)={}",
            if held == 1 { "WRITTEN" } else { "gone" },
            NAMES[last as usize],
            NAMES[at as usize],
            p as isize - sp as isize,
            f.join(" "),
        );
    }
}

/// Marks from each stack word alone, after every other root, and prints each word that keeps more
/// than 200 KB.
///
/// # Safety
/// As `css::scan_range`.
pub(crate) unsafe fn scan(t: &mut Tracer<'_>, lo: usize, hi: usize, n: u64, minor: bool) {
    let mut frames = Vec::new();
    look(0);
    let mut p = lo;
    let base = t.marked_bytes;
    while p + 8 <= hi {
        let w = unsafe { ep9_platform::load_word(p) };
        if t.mem().in_use_range(w) || t.mem().in_use_range(w.wrapping_sub(1)) {
            let names: Vec<String> = [w, w.wrapping_sub(1)]
                .into_iter()
                .map(|a| t.cell_note(a))
                .collect();
            let before = t.marked_bytes;
            t.mark_conservative(w, None);
            t.drain();
            let kept = t.marked_bytes - before;
            if kept > 200_000 {
                let other = unsafe { ep9_platform::load_word(p ^ 8) };
                let place = if p - lo < 264 {
                    match p - lo {
                        o @ 0..32 => format!("shadow+{o}"),
                        o @ 32..192 => format!("xmm{}+{}", 6 + (o - 32) / 16, (o - 32) % 16),
                        o @ 192..200 => format!("pad+{o}"),
                        o => format!("gpr+{}", o - 200),
                    }
                } else {
                    if frames.is_empty() {
                        frames = unsafe { stack() };
                    }
                    let f = frames.iter().position(|f| f.1 > p).unwrap_or(0);
                    let at = |i: usize| frames.get(i).map_or(0, |f: &(usize, usize)| f.0);
                    format!(
                        "frame rva={:#x} caller={:#x} from_top={} size={}",
                        at(f),
                        at(f + 1),
                        frames.get(f).map_or(0, |x| x.1 - p),
                        frames.get(f).map_or(0, |x| x.1 - f.checked_sub(1).and_then(|i| frames.get(i)).map_or(lo, |y| y.1)),
                    )
                };
                let copies: Vec<usize> = (lo..hi).step_by(8).filter(|&q| unsafe { ep9_platform::load_word(q) } == w).map(|q| hi - q).collect();
                if PLACE.load(Relaxed) == 0 {
                    WORD.store(w, Relaxed);
                    HELD.store(1, Relaxed);
                    PLACE.store(p, Relaxed);
                    #[cfg(windows)]
                    hw::arm(p, w);
                }
                eprintln!(
                    "diag gc={n} {} at-word={} before-word={} off={} scan={} clears={} asks={} last-clear-off={} copies={copies:?} {place} word={w:#x} other={other:#x} kept={}KB of {}KB",
                    if minor { "minor" } else { "major" },
                    names[0],
                    names[1],
                    hi - p,
                    hi - lo,
                    CLEARS.load(Relaxed),
                    ASKS.load(Relaxed),
                    hi.wrapping_sub(CLEAR_SP.load(Relaxed)) as isize,
                    kept >> 10,
                    base >> 10,
                );
            }
        }
        p += 8;
    }
    CLEARS.store(0, Relaxed);
    ASKS.store(0, Relaxed);
}

/// (rva of the return address or pc, rsp after the frame) of each frame of this thread.
#[cfg(not(windows))]
unsafe fn stack() -> Vec<(usize, usize)> {
    Vec::new()
}

#[cfg(windows)]
unsafe fn stack() -> Vec<(usize, usize)> {
    use core::ffi::c_void;
    #[repr(C, align(16))]
    struct Context([u8; 1232]);
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn RtlCaptureContext(c: *mut Context);
        fn RtlLookupFunctionEntry(pc: u64, base: *mut u64, h: *mut c_void) -> *mut c_void;
        fn RtlVirtualUnwind(
            ty: u32,
            base: u64,
            pc: u64,
            f: *mut c_void,
            c: *mut Context,
            data: *mut *mut c_void,
            est: *mut u64,
            nv: *mut c_void,
        ) -> *mut c_void;
    }
    let mut out = Vec::new();
    let mut c = Context([0; 1232]);
    unsafe {
        RtlCaptureContext(&mut c);
        let reg = |c: &Context, o: usize| u64::from_le_bytes(c.0[o..o + 8].try_into().unwrap());
        for _ in 0..400 {
            let pc = reg(&c, 0xF8);
            if pc == 0 {
                break;
            }
            let mut base = 0u64;
            let f = RtlLookupFunctionEntry(pc, &mut base, core::ptr::null_mut());
            if f.is_null() {
                let sp = reg(&c, 0x98);
                let ret = ep9_platform::load_word(sp as usize) as u64;
                c.0[0xF8..0x100].copy_from_slice(&ret.to_le_bytes());
                c.0[0x98..0xA0].copy_from_slice(&(sp + 8).to_le_bytes());
            } else {
                let (mut d, mut e) = (core::ptr::null_mut(), 0u64);
                RtlVirtualUnwind(0, base, pc, f, &mut c, &mut d, &mut e, core::ptr::null_mut());
            }
            out.push(((pc.wrapping_sub(base)) as usize, reg(&c, 0x98) as usize));
        }
    }
    out
}

/// A hardware breakpoint on the writes to the watched place.
#[cfg(windows)]
mod hw {
    use core::ffi::c_void;
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    #[repr(C, align(16))]
    struct Context([u8; 1232]);
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn AddVectoredExceptionHandler(first: u32, f: unsafe extern "system" fn(*mut [*mut u8; 2]) -> i32) -> *mut c_void;
        fn OpenThread(access: u32, inherit: i32, id: u32) -> *mut c_void;
        fn GetCurrentThreadId() -> u32;
        fn SuspendThread(t: *mut c_void) -> u32;
        fn ResumeThread(t: *mut c_void) -> u32;
        fn GetThreadContext(t: *mut c_void, c: *mut Context) -> i32;
        fn SetThreadContext(t: *mut c_void, c: *const Context) -> i32;
        fn RtlLookupFunctionEntry(pc: u64, base: *mut u64, h: *mut c_void) -> *mut c_void;
        fn RtlVirtualUnwind(ty: u32, base: u64, pc: u64, f: *mut c_void, c: *mut Context, data: *mut *mut c_void, est: *mut u64, nv: *mut c_void) -> *mut c_void;
    }
    const FLAGS: usize = 0x30;
    const DR0: usize = 0x48;
    const DR6: usize = 0x68;
    const DR7: usize = 0x70;
    const RSP: usize = 0x98;
    const RIP: usize = 0xF8;
    static PLACE: AtomicUsize = AtomicUsize::new(0);
    static WORD: AtomicUsize = AtomicUsize::new(0);
    static N: AtomicUsize = AtomicUsize::new(0);
    static HITS: AtomicUsize = AtomicUsize::new(0);
    static RING: [AtomicUsize; 32] = [const { AtomicUsize::new(0) }; 32];

    unsafe fn get(c: *mut u8, o: usize) -> u64 {
        unsafe { c.add(o).cast::<u64>().read_unaligned() }
    }
    unsafe fn put(c: *mut u8, o: usize, v: u64) {
        unsafe { c.add(o).cast::<u64>().write_unaligned(v) }
    }

    unsafe fn frames(c: *mut u8) -> String {
        let mut k = Context([0; 1232]);
        let mut s = String::new();
        unsafe {
            core::ptr::copy_nonoverlapping(c, k.0.as_mut_ptr(), 1232);
            for _ in 0..9 {
                let kp = k.0.as_mut_ptr();
                let pc = get(kp, RIP);
                let mut base = 0u64;
                let f = RtlLookupFunctionEntry(pc, &mut base, core::ptr::null_mut());
                s += &format!(" {:#x}@{}", pc.wrapping_sub(base), get(kp, RSP) as i64 - PLACE.load(Relaxed) as i64);
                if f.is_null() {
                    let sp = get(kp, RSP);
                    let ret = ep9_platform::load_word(sp as usize) as u64;
                    put(kp, RIP, ret);
                    put(kp, RSP, sp + 8);
                } else {
                    let (mut d, mut e) = (core::ptr::null_mut(), 0u64);
                    RtlVirtualUnwind(0, base, pc, f, &mut k, &mut d, &mut e, core::ptr::null_mut());
                }
            }
        }
        s
    }

    unsafe extern "system" fn on(p: *mut [*mut u8; 2]) -> i32 {
        unsafe {
            let [rec, ctx] = *p;
            if rec.cast::<u32>().read() != 0x8000_0004 || get(ctx, DR6) & 1 == 0 {
                return 0;
            }
            let n = N.fetch_add(1, Relaxed);
            let w = ep9_platform::load_word(PLACE.load(Relaxed));
            let at = (n % 16) * 2;
            RING[at].store(get(ctx, RIP) as usize, Relaxed);
            RING[at + 1].store(w, Relaxed);
            let mut off = n > 400_000;
            if w == WORD.load(Relaxed) {
                let h = HITS.fetch_add(1, Relaxed);
                if h < 24 {
                    let mut b = 0u64;
                    RtlLookupFunctionEntry(get(ctx, RIP), &mut b, core::ptr::null_mut());
                    let mut s = String::new();
                    for k in (0..6).rev() {
                        if n >= k {
                            let q = ((n - k) % 16) * 2;
                            s += &format!(" {:#x}:{:#x}", (RING[q].load(Relaxed) as u64).wrapping_sub(b), RING[q + 1].load(Relaxed));
                        }
                    }
                    eprintln!("diag hw write={n} hit={h} last6(rva-after:value)={s} | frames{}", frames(ctx));
                }
                off |= h >= 60;
            }
            put(ctx, DR6, 0);
            if off {
                put(ctx, DR7, 0);
                eprintln!("diag hw off after {n} writes, {} hits", HITS.load(Relaxed));
            }
            ctx.add(FLAGS).cast::<u32>().write(ctx.add(FLAGS).cast::<u32>().read() | 0x0010_0010);
            -1
        }
    }

    pub(super) fn arm(place: usize, word: usize) {
        PLACE.store(place, Relaxed);
        WORD.store(word, Relaxed);
        unsafe {
            AddVectoredExceptionHandler(1, on);
            let id = GetCurrentThreadId();
            let ok = std::thread::spawn(move || {
                let t = OpenThread(0x001F_FFFF, 0, id);
                SuspendThread(t);
                let mut c = Context([0; 1232]);
                let p = c.0.as_mut_ptr();
                p.add(FLAGS).cast::<u32>().write(0x0010_0010);
                let a = GetThreadContext(t, &mut c);
                put(p, DR0, place as u64);
                put(p, DR6, 0);
                put(p, DR7, 0x9_0001);
                let b = SetThreadContext(t, &c);
                ResumeThread(t);
                (a, b)
            })
            .join();
            eprintln!("diag hw armed place={place:#x} word={word:#x} {ok:?}");
        }
    }
}
