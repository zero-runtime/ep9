//! The roots of a host by id and the handle stack (H40 HH-1, HH-7, HH-21; `global.rs`,
//! `handle_stack.rs`): what keeps a cell alive and what does not, ids that were dropped, the dead list,
//! the limits. Then the buffers on bytes of the host (HH-17; `array_buffer.rs`). All plain and with a
//! collection before every allocation.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use super::{config, isolate, on_big_stack};
use crate::{
    Cx, Dispatch, GlobalId, HANDLE_STACK_SLOTS, Isolate, JsKey, JsObject, JsResult, Local,
    ObjectClass, WeakId,
};

/// Runs `f` in a fresh isolate, plain and with a collection before every allocation.
fn with_cx(f: fn(&mut Cx<'_>)) {
    for stress in [false, true] {
        on_big_stack(move || {
            let mut iso = isolate(config(Dispatch::DEFAULT, stress));
            {
                let iso: &mut Isolate = &mut iso;
                f(&mut Cx::new(&mut iso.cx));
            }
            iso.collect_garbage();
            iso.verify_heap().unwrap();
        });
    }
}

/// A new object with the property `n`.
#[inline(never)]
fn numbered<'s>(cx: &mut Cx<'s>, n: i32) -> Local<'s> {
    let o = cx.new_object();
    let k = cx.key("n");
    cx.set(o, k, Local::int32(n), true).unwrap();
    o.into()
}

fn number<'s>(cx: &mut Cx<'s>, o: Local<'s>) -> Option<i32> {
    let k = cx.key("n");
    cx.get(o.as_object().unwrap(), k).unwrap().as_int32()
}

const N: i32 = 200;

#[test]
fn strong_roots_hold_their_values() {
    with_cx(|cx| {
        let ids: Vec<GlobalId> = (0..N)
            .map(|n| {
                let o = numbered(cx, n);
                cx.new_global(o)
            })
            .collect();
        cx.collect_garbage();
        for (n, g) in (0..N).zip(&ids) {
            let v = cx.global_value(*g).unwrap();
            assert_eq!(number(cx, v), Some(n));
        }
        // A new value for a root; a dropped root is gone, and its place serves the next one.
        assert!(cx.set_global_value(ids[0], Local::int32(-1)));
        assert_eq!(cx.global_value(ids[0]).unwrap().as_int32(), Some(-1));
        assert!(cx.drop_global(ids[1]));
        assert!(!cx.drop_global(ids[1]));
        assert!(!cx.set_global_value(ids[1], Local::int32(1)));
        assert!(cx.global_value(ids[1]).is_none());
        assert_eq!(cx.new_global(Local::null()), ids[1]);
    });
}

#[test]
fn weak_roots_hold_nothing() {
    #[inline(never)]
    fn fill(cx: &mut Cx<'_>, ids: &mut Vec<WeakId>) {
        for n in 0..N {
            let o = numbered(cx, n);
            ids.push(cx.new_weak(o, n as u64 + 1));
        }
    }
    with_cx(|cx| {
        let kept = numbered(cx, -1);
        let (k, silent) = (cx.new_weak(kept, 1000), cx.new_weak(Local::int32(3), 1001));
        let mut ids = Vec::new();
        fill(cx, &mut ids);
        cx.collect_garbage();
        // The scan of the native stack can keep a few of them.
        let dead = cx.dead_weak_count();
        assert!(dead > N as usize / 2, "{dead} of {N}");
        let mut tokens = Vec::new();
        cx.take_dead_weaks(&mut tokens);
        assert_eq!((tokens.len(), cx.dead_weak_count()), (dead, 0));
        for (n, w) in (0..N).zip(&ids) {
            let is_dead = tokens.contains(&(n as u64 + 1));
            assert_eq!(cx.weak_value(*w).is_none(), is_dead);
        }
        // Each token comes once.
        cx.collect_garbage();
        let mut again = Vec::new();
        cx.take_dead_weaks(&mut again);
        assert!(again.iter().all(|t| !tokens.contains(t)));
        // The value of a live cell and of no cell stays.
        assert!(!tokens.contains(&1000) && !tokens.contains(&1001));
        assert_eq!(cx.weak_value(silent).unwrap().as_int32(), Some(3));
        let v = cx.weak_value(k).unwrap();
        assert!(v.is_same_bits(&kept));
        // The id of a dead one is a root until its drop.
        assert!(cx.drop_weak(ids[0]) && !cx.drop_weak(ids[0]));
        assert_eq!(cx.new_weak(kept, 0), ids[0]);
    });
}

#[test]
fn the_handle_stack_is_a_root_up_to_its_top() {
    with_cx(|cx| {
        let top = cx.handle_top();
        assert_eq!(top, 4);
        let fixed = [0, 1, 2, 3].map(|i| cx.handle_get(i).unwrap());
        assert!(fixed[0].is_undefined() && fixed[1].is_null());
        assert_eq!(
            (fixed[2].as_bool(), fixed[3].as_bool()),
            (Some(true), Some(false))
        );
        let base = cx.handle_base();
        for n in 0..N {
            let o = numbered(cx, n);
            assert_eq!(cx.handle_push(o), Some(top + n as u32));
        }
        cx.collect_garbage();
        for n in 0..N {
            let v = cx.handle_get(top + n as u32).unwrap();
            assert_eq!(number(cx, v), Some(n));
        }
        // A cut ends the slots above; nothing cuts the 4 fixed ones.
        cx.handle_cut(top + 1);
        assert!(cx.handle_get(top + 1).is_none() && cx.handle_get(top).is_some());
        assert!(!cx.handle_set(top + 1, Local::null()));
        assert!(cx.handle_set(top, Local::int32(9)) && !cx.handle_set(0, Local::int32(9)));
        assert_eq!(cx.handle_get(top).unwrap().as_int32(), Some(9));
        cx.handle_cut(3);
        cx.handle_cut(100);
        assert_eq!(cx.handle_top(), top + 1);
        assert_eq!(cx.handle_base(), base);
    });
}

#[test]
fn handle_block_direct_access_and_bulk_push_across_growth() {
    with_cx(|cx| {
        let block = cx.handle_block();
        assert!(!block.is_null());
        let base = cx.handle_base();
        // SAFETY: `block` was obtained from `cx.handle_block()` for this live isolate.
        unsafe {
            assert_eq!(cx.handle_top_at(block), 4);
            // Invalid addresses: NULL, misaligned, below base, at/past top.
            for bad in [
                0usize,
                1,
                base.wrapping_sub(8),
                base + 1,
                base + 7,
                base + 4 * 8,
                base + 100 * 8,
            ] {
                assert!(cx.handle_get_at(block, bad).is_none(), "bad={bad:#x}");
            }
            // Fixed handles 0..4 decode directly.
            assert!(cx.handle_get_at(block, base).unwrap().is_undefined());
            assert!(cx.handle_get_at(block, base + 8).unwrap().is_null());
            assert_eq!(
                cx.handle_get_at(block, base + 16).unwrap().as_bool(),
                Some(true)
            );
            assert_eq!(
                cx.handle_get_at(block, base + 24).unwrap().as_bool(),
                Some(false)
            );

            // Push > 9,000 handles to cross the 64 KiB (8,192-slot) commit boundary, then verify GC survival.
            let start_top = cx.handle_top_at(block);
            let count = 9_000usize;
            let mut addrs = Vec::with_capacity(count);
            let mut grew = 0usize;
            for i in 0..count {
                let v: Local<'_> = if i % 256 == 0 {
                    numbered(cx, i as i32)
                } else {
                    Local::int32(i as i32)
                };
                let addr = match cx.handle_push_at(block, v) {
                    Some(addr) => addr,
                    None => {
                        grew += 1;
                        assert_eq!(cx.handle_top_at(block), start_top + i as u32);
                        let slot = cx.handle_push(v).unwrap();
                        base + slot as usize * 8
                    }
                };
                assert_eq!(addr, base + (start_top as usize + i) * 8);
                addrs.push(addr);
            }
            assert!(grew >= 1, "expected at least one commit-boundary fallback");
            cx.collect_garbage();
            for (i, &addr) in addrs.iter().enumerate() {
                let v = cx.handle_get_at(block, addr).unwrap();
                if i % 256 == 0 {
                    assert_eq!(number(cx, v), Some(i as i32));
                } else {
                    assert_eq!(v.as_int32(), Some(i as i32));
                }
            }
            assert!(cx.handle_set_at(block, start_top, Local::int32(777)));
            assert!(!cx.handle_set_at(block, 0, Local::int32(777)));
            assert_eq!(
                cx.handle_get_at(block, addrs[0]).unwrap().as_int32(),
                Some(777)
            );
            cx.handle_cut_at(block, start_top);
            assert_eq!(cx.handle_top_at(block), start_top);
            assert!(cx.handle_get_at(block, addrs[0]).is_none());
            // Cutting below 4 or above top is a no-op.
            cx.handle_cut_at(block, 2);
            cx.handle_cut_at(block, 999);
            assert_eq!(cx.handle_top_at(block), start_top);
        }
    });
}

#[test]
fn handle_push_call_bulk_pushes_many_args_across_commit_step() {
    fn host_bulk<'s>(
        cx: &mut Cx<'s>,
        this: Local<'s>,
        args: crate::Args<'s>,
        new_target: Local<'s>,
    ) -> JsResult<Local<'s>> {
        let block = cx.handle_block();
        let base = cx.handle_base();
        let construct = args.is_construct_call();
        // SAFETY: `block` belongs to `cx`'s live isolate.
        unsafe {
            let before = cx.handle_top_at(block);
            let first = cx
                .handle_push_call(block, this, args, construct.then_some(new_target))
                .expect("bulk push fits");
            assert_eq!(first, before + 1);
            let argc = args.len();
            assert_eq!(
                cx.handle_top_at(block),
                before + 1 + argc as u32 + u32::from(construct)
            );
            cx.collect_garbage();
            assert_eq!(
                number(
                    cx,
                    cx.handle_get_at(block, base + (first as usize - 1) * 8)
                        .unwrap()
                ),
                Some(42)
            );
            for i in 0..argc {
                let v = cx
                    .handle_get_at(block, base + (first as usize + i) * 8)
                    .unwrap();
                assert_eq!(v.as_int32(), Some(i as i32));
            }
            if construct {
                let nt = cx
                    .handle_get_at(block, base + (first as usize + argc) * 8)
                    .unwrap();
                assert!(nt.is_same_bits(&new_target));
            }
            cx.handle_cut_at(block, before);
            assert_eq!(cx.handle_top_at(block), before);
        }
        Ok(Local::int32(args.len() as i32))
    }

    with_cx(|cx| {
        let f = cx.new_host_function(host_bulk, Local::undefined());
        let recv = numbered(cx, 42);
        // Push close to the 64 KiB commit boundary (8,192 slots) so bulk push forces `grow_to`.
        let top = cx.handle_top();
        while cx.handle_top() < 8_180 {
            cx.handle_push(Local::int32(0)).unwrap();
        }
        let mut ab = cx.args_builder();
        for i in 0..64 {
            ab.push(cx, Local::int32(i)).unwrap();
        }
        let r = cx.call_built(f, recv, ab).unwrap();
        assert_eq!(r.as_int32(), Some(64));
        cx.handle_cut(top);
    });
}

#[test]
fn a_full_handle_stack_refuses() {
    let mut iso = isolate(config(Dispatch::DEFAULT, false));
    let iso: &mut Isolate = &mut iso;
    let cx = &mut Cx::new(&mut iso.cx);
    let top = cx.handle_top();
    for i in top..HANDLE_STACK_SLOTS {
        assert_eq!(cx.handle_push(Local::int32(1)), Some(i));
    }
    assert_eq!(cx.handle_push(Local::int32(1)), None);
    assert_eq!(cx.handle_top(), HANDLE_STACK_SLOTS);
    cx.handle_cut(top);
    assert_eq!(cx.handle_push(Local::int32(1)), Some(top));
}

#[test]
fn external_bytes_never_go_below_zero() {
    with_cx(|cx| {
        cx.remove_external_bytes(10);
        assert!(cx.add_external_bytes(1000));
        assert!(!cx.add_external_bytes(usize::MAX));
        cx.remove_external_bytes(400);
        cx.remove_external_bytes(100_000);
        cx.remove_external_bytes(1);
        assert!(cx.add_external_bytes(1));
        cx.remove_external_bytes(1);
    });
}

#[test]
fn private_define_reaches_each_kind_of_object() {
    fn check<'s>(cx: &mut Cx<'s>, name: Local<'s, JsKey>, o: Local<'s>, n: i32) {
        let read = |cx: &Cx<'s>| cx.private_get(o, name).and_then(|v| v.as_int32());
        assert_eq!(read(cx), None);
        assert!(cx.private_define(o, name, Local::int32(n)));
        assert!(!cx.private_define(o, name, Local::int32(-1)));
        cx.collect_garbage();
        assert_eq!(read(cx), Some(n));
        assert!(cx.private_set(o, name, Local::int32(-n)));
        assert_eq!(read(cx), Some(-n));
    }
    with_cx(|cx| {
        let name = cx.new_private_name("#wrap");
        for round in 1..4 {
            let (plain, fixed) = (cx.new_object(), cx.new_object());
            cx.prevent_extensions(fixed).unwrap();
            let array = cx.new_array();
            let (target, handler) = (cx.new_object(), cx.new_object());
            let proxy = cx.proxy_create(target, handler).unwrap();
            let external = cx.new_object_with_slots(Local::null(), ObjectClass::External, 1);
            for o in [
                plain.into(),
                fixed.into(),
                array.into(),
                proxy.into(),
                external.into(),
            ] {
                check(cx, name, o, round);
            }
            // The proxy has the field, not its target.
            assert!(cx.private_get(target, name).is_none());
        }
        assert!(!cx.private_define(Local::int32(1), name, Local::null()));
    });
}

/// An object that is not extensible stays fast (`shape/refit.rs`), and the field of a host is an add to its
/// locked shape: the object gets the field and stays locked, the first one and the next ones, which the
/// cache of private adds serves. An object with the same properties that is not locked shares nothing with it.
#[test]
fn private_define_on_a_locked_object_with_properties() {
    fn pair<'s>(cx: &mut Cx<'s>, n: i32) -> Local<'s, JsObject> {
        let o = numbered(cx, n).as_object().unwrap();
        cx.set(o, "m", Local::int32(-n), true).unwrap();
        o
    }
    fn takes_a_property<'s>(cx: &mut Cx<'s>, o: Local<'s, JsObject>) -> bool {
        match cx.set(o, "late", Local::int32(1), true) {
            Ok(_) => true,
            Err(t) => {
                let _ = cx.catch_exception(t);
                false
            }
        }
    }
    with_cx(|cx| {
        let name = cx.new_private_name("#wrap");
        let wrap = |cx: &Cx<'_>, o| cx.private_get(o, name).and_then(|v| v.as_int32());
        for n in 1..6 {
            // Locked, then wrapped.
            let o = pair(cx, n);
            cx.prevent_extensions(o).unwrap();
            assert!(cx.private_define(o, name, Local::int32(100 + n)));
            assert!(!cx.private_define(o, name, Local::int32(0)));
            assert!(!cx.is_extensible(o).unwrap());
            assert!(!takes_a_property(cx, o));
            // The next ones, with no collection between them (one empties the cache).
            for k in 0..3 {
                let o = pair(cx, k);
                cx.prevent_extensions(o).unwrap();
                assert!(cx.private_define(o, name, Local::int32(k)));
                assert_eq!(wrap(cx, o), Some(k));
                assert!(!cx.is_extensible(o).unwrap());
            }
            // The same properties, wrapped, with one more, then locked.
            let p = pair(cx, n);
            assert!(cx.private_define(p, name, Local::int32(200 + n)));
            assert!(cx.is_extensible(p).unwrap());
            assert!(takes_a_property(cx, p));
            cx.prevent_extensions(p).unwrap();
            // A delete goes on in both, and the field stays.
            for (o, first) in [(o, 100), (p, 200)] {
                assert_eq!(number(cx, o.into()), Some(n));
                assert!(cx.delete(o, "n").unwrap());
                assert_eq!(number(cx, o.into()), None);
                cx.collect_garbage();
                assert_eq!(wrap(cx, o), Some(first + n));
                assert!(!cx.is_extensible(o).unwrap());
                let m = cx.get(o, "m").unwrap();
                assert_eq!(m.as_int32(), Some(-n));
            }
        }
    });
}

/// 24 bytes with an 8-byte alignment, all of them 7.
fn host_bytes() -> Box<[u64; 3]> {
    Box::new([0x0707_0707_0707_0707; 3])
}

/// `f` throws; the exception is taken.
fn fails<'s, T>(cx: &mut Cx<'s>, f: impl FnOnce(&mut Cx<'s>) -> JsResult<T>) {
    let Err(t) = f(cx) else {
        panic!("no exception")
    };
    cx.catch_exception(t).unwrap();
}

fn u8_view<'s>(cx: &mut Cx<'s>, b: Local<'s, JsObject>) -> Local<'s, JsObject> {
    let proto = cx.new_object();
    cx.new_typed_array(proto, 1, b, 0, None).unwrap()
}

#[test]
fn a_buffer_on_bytes_of_the_host() {
    with_cx(|cx| {
        let mut bytes = host_bytes();
        let at = bytes.as_mut_ptr().cast::<u8>();
        let proto = cx.new_object();
        // SAFETY: `bytes` lives longer than every use of the buffers of this test, on this thread alone.
        let b = unsafe { cx.new_array_buffer_on(proto, at, 24) }.unwrap();
        assert_eq!(cx.buffer_data(b), Some((at, 24)));
        assert!(
            cx.is_array_buffer(b) && !cx.is_shared_array_buffer(b) && !cx.is_detached_buffer(b)
        );
        assert_eq!(cx.array_buffer_max_byte_length(b).unwrap(), None);
        // JS writes the bytes in place.
        let view = u8_view(cx, b);
        cx.set_index(view, 23, Local::int32(9), true).unwrap();
        // SAFETY: as above; no reference to the bytes is alive.
        assert_eq!(unsafe { at.add(23).read() }, 9);
        // It has a fixed length.
        fails(cx, |cx| cx.array_buffer_resize(b, 8));
        // A transfer copies, also with an equal length; the bytes of the host stay as they are.
        let moved = cx.array_buffer_copy_and_detach(b, proto, 24, true).unwrap();
        assert!(cx.is_detached_buffer(b));
        assert_eq!(cx.typed_array_length(view).unwrap(), None);
        let (copy, len) = cx.buffer_data(moved).unwrap();
        assert!(copy != at && len == 24);
        let view = u8_view(cx, moved);
        assert_eq!(cx.get_index(view, 23).unwrap().as_int32(), Some(9));
        cx.set_index(view, 0, Local::int32(1), true).unwrap();
        cx.collect_garbage();
        assert_eq!(bytes[0], 0x0707_0707_0707_0707);
        // No byte: no address goes in.
        // SAFETY: nothing is read or written through a null address.
        let none = unsafe { cx.new_array_buffer_on(proto, std::ptr::null_mut(), 8) }.unwrap();
        assert_eq!(cx.buffer_data(none).unwrap().1, 0);
    });
}

#[test]
fn a_view_on_host_bytes_has_aligned_elements() {
    with_cx(|cx| {
        let mut bytes = host_bytes();
        let at = bytes.as_mut_ptr().cast::<u8>().wrapping_add(1);
        let proto = cx.new_object();
        // SAFETY: 23 bytes of `bytes`, which lives longer than the buffer.
        let b = unsafe { cx.new_array_buffer_on(proto, at, 23) }.unwrap();
        let proto = cx.new_object();
        // (Element type 5: Int32.) Offset 0 is a multiple of 4, the address is not.
        fails(cx, |cx| cx.new_typed_array(proto, 5, b, 0, Some(1)));
        let proto = cx.new_object();
        let view = cx.new_data_view(proto, b, 0, None).unwrap();
        cx.data_view_set_value(view, 0, 5, Local::int32(-2), true)
            .unwrap();
        let v = cx.data_view_get_value(view, 0, 5, true).unwrap();
        assert_eq!(v.as_int32(), Some(-2));
    });
}

#[test]
fn a_shared_buffer_on_host_bytes_ends_with_its_last_user() {
    for stress in [false, true] {
        on_big_stack(move || shared_bytes_end_once(stress));
    }
}

fn shared_bytes_end_once(stress: bool) {
    let ended = Arc::new(AtomicU32::new(0));
    let at = Box::leak(host_bytes()).as_mut_ptr();
    let (address, count) = (at.expose_provenance(), Arc::clone(&ended));
    let end = Box::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
        // SAFETY: the box of above, which nobody uses any more.
        drop(unsafe { Box::<[u64; 3]>::from_raw(std::ptr::with_exposed_provenance_mut(address)) });
    });
    let mut iso = isolate(config(Dispatch::DEFAULT, stress));
    let block = {
        let iso: &mut Isolate = &mut iso;
        let mut cx = Cx::new(&mut iso.cx);
        let proto = cx.new_object();
        let at = at.cast::<u8>();
        // SAFETY: the box lives until `end`.
        let b = unsafe { cx.new_shared_array_buffer_on(proto, at, 24, end) }.unwrap();
        assert_eq!(cx.buffer_data(b), Some((at, 24)));
        fails(&mut cx, |cx| cx.shared_array_buffer_grow(b, 48));
        cx.shared_array_buffer_block(b).unwrap()
    };
    // Another agent uses the same bytes, with the same rule for the alignment.
    let agent = std::thread::Builder::new().stack_size(64 << 20).spawn({
        let block = block.clone();
        move || {
            let mut iso = isolate(config(Dispatch::DEFAULT, stress));
            let mut cx = Cx::new(&mut iso.cx);
            let proto = cx.new_object();
            let twin = cx.new_shared_array_buffer_on_block(proto, &block).unwrap();
            drop(block);
            let view = u8_view(&mut cx, twin);
            cx.set_index(view, 2, Local::int32(5), true).unwrap();
            assert_eq!(cx.get_index(view, 3).unwrap().as_int32(), Some(7));
        }
    });
    agent.unwrap().join().unwrap();
    drop(iso);
    // The block is the last user.
    assert_eq!(ended.load(Ordering::SeqCst), 0);
    drop(block);
    assert_eq!(ended.load(Ordering::SeqCst), 1);
}
