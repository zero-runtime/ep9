//! `net.BlockList`: `lib/internal/blocklist.js` with the rules of `src/node_sockaddr.cc`.
//!
//! ```text
//!  list { #blockList: id } ─► Shared.block_lists[id] ─► Arc<Mutex<BlockListData>> (shared across clones & workers)
//!
//!  addresses, subnets   head | index (u32, twice the room) | entries (20 bytes, in the order of their adds)
//!     check(a)          a in addresses? else a without its last bits in subnets, once for each length of a
//!                       prefix that the list has
//!  ranges               head | entries (36 bytes)          one after the other
//! ```
//!
//! An IPv4 address is kept as the IPv6 address that stands for it (`::ffff:a.b.c.d`), so a rule of one family
//! also finds an address of the other, as in node.
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::cell::RefCell;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ep9_vm::{
    Args, Cx, HostTable, IntrinsicId, JsObject, JsResult, Local, PropertyDescriptor, WeakId,
};

use super::super::errors::{self, validate};
use super::super::event_target::INSPECT;
use super::super::shared;
use super::address::{self, Plain};
use super::{It, N, call_m, child_class, define, read, text};

// ---- the rules in bytes ----------------------------------------------------------------------------------------

/// The bytes of the head: the entries that were added, those that are there, the room, and a bit for each length
/// of a prefix.
const HEAD: usize = 32;
/// An entry: the address, its length, its family, 1 if it is there.
const ENTRY: usize = 20;
/// The length of an address that is no subnet.
const WHOLE: u8 = 255;

fn word(b: &[u8], at: usize) -> u32 {
    let bytes = b.get(at..at + 4).and_then(|b| b.try_into().ok());
    u32::from_le_bytes(bytes.unwrap_or([0; 4]))
}

fn set_word(b: &mut [u8], at: usize, v: u32) {
    if let Some(to) = b.get_mut(at..at + 4) {
        to.copy_from_slice(&v.to_le_bytes());
    }
}

/// An entry of a table.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Rule {
    address: Plain,
    prefix: u8,
}

impl Rule {
    /// What an address of the rule has in its first bits.
    fn key(&self) -> [u8; 16] {
        masked(self.address.bytes, self.prefix)
    }
}

/// `bytes` with zeros behind the first `prefix` bits.
fn masked(bytes: [u8; 16], prefix: u8) -> [u8; 16] {
    let bits = match prefix {
        0 => 0,
        1..=128 => u128::MAX << (128 - u32::from(prefix)),
        _ => u128::MAX,
    };
    (u128::from_be_bytes(bytes) & bits).to_be_bytes()
}

fn hash(key: [u8; 16], prefix: u8) -> u32 {
    let v = u128::from_be_bytes(key);
    let folded = (v >> 64) as u64 ^ (v as u64).rotate_left(u32::from(prefix) & 63);
    (folded.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as u32
}

/// A table of rules in the bytes of an ArrayBuffer.
struct Table<'a>(&'a mut [u8]);

impl Table<'_> {
    /// The bytes that a table with this room takes. `room` is a power of 2.
    fn size(room: usize) -> usize {
        HEAD + room * (8 + ENTRY)
    }

    fn added(&self) -> usize {
        word(self.0, 0) as usize
    }

    fn live(&self) -> usize {
        word(self.0, 4) as usize
    }

    fn room(&self) -> usize {
        word(self.0, 8) as usize
    }

    fn entry(&self, i: usize) -> Option<(Rule, bool)> {
        let at = HEAD + self.room() * 8 + i * ENTRY;
        let e = self.0.get(at..at + ENTRY)?;
        let bytes = e.get(..16)?.try_into().ok()?;
        let &[prefix, is_v6, there, _] = e.get(16..)? else {
            return None;
        };
        let address = Plain {
            bytes,
            is_v6: is_v6 != 0,
        };
        Some((Rule { address, prefix }, there != 0))
    }

    fn put_entry(&mut self, i: usize, rule: &Rule, there: bool) {
        let at = HEAD + self.room() * 8 + i * ENTRY;
        if let Some(e) = self.0.get_mut(at..at + ENTRY) {
            let (address, rest) = e.split_at_mut(16);
            address.copy_from_slice(&rule.address.bytes);
            rest.copy_from_slice(&[rule.prefix, rule.address.is_v6.into(), there.into(), 0]);
        }
    }

    /// The number of the entry with this key.
    fn find(&self, key: [u8; 16], prefix: u8) -> Option<usize> {
        let mask = (self.room() * 2).wrapping_sub(1);
        let mut at = hash(key, prefix) as usize & mask;
        if self.room() == 0 {
            return None;
        }
        loop {
            let i = (word(self.0, HEAD + at * 4) as usize).checked_sub(1)?;
            if let Some((rule, true)) = self.entry(i)
                && rule.prefix == prefix
                && masked(rule.address.bytes, prefix) == key
            {
                return Some(i);
            }
            at = (at + 1) & mask;
        }
    }

    /// Adds `rule` behind the others. The table has room.
    fn push(&mut self, rule: &Rule) {
        let i = self.added();
        self.put_entry(i, rule, true);
        self.index(i, rule);
        set_word(self.0, 0, i as u32 + 1);
        let live = self.live() as u32 + 1;
        set_word(self.0, 4, live);
        if rule.prefix <= 128
            && let Some(b) = self.0.get_mut(12 + usize::from(rule.prefix) / 8)
        {
            *b |= 1 << (rule.prefix % 8);
        }
    }

    /// [`Table::find`] gives `i` for the key of `rule`, unless it gives another one already: each key has one place,
    /// however often it is added.
    fn index(&mut self, i: usize, rule: &Rule) {
        let mask = (self.room() * 2).wrapping_sub(1);
        let key = rule.key();
        let mut at = hash(key, rule.prefix) as usize & mask;
        while let Some(old) = (word(self.0, HEAD + at * 4) as usize).checked_sub(1) {
            if let Some((r, there)) = self.entry(old)
                && r.prefix == rule.prefix
                && masked(r.address.bytes, rule.prefix) == key
            {
                if there {
                    return;
                }
                break;
            }
            at = (at + 1) & mask;
        }
        set_word(self.0, HEAD + at * 4, i as u32 + 1);
    }

    /// Removes the newest rule that is equal to `rule`.
    fn take(&mut self, rule: &Rule) {
        let Some((i, _)) = self.rules().rev().find(|(_, r)| r == rule) else {
            return;
        };
        self.remove(i);
        let key = rule.key();
        let other = |(_, r): &(usize, Rule)| r.prefix == rule.prefix && r.key() == key;
        let other = self.rules().find(other);
        if let Some((other, r)) = other {
            self.index(other, &r);
        }
    }

    fn remove(&mut self, i: usize) {
        if let Some((rule, true)) = self.entry(i) {
            self.put_entry(i, &rule, false);
            let live = self.live() as u32 - 1;
            set_word(self.0, 4, live);
        }
    }

    fn rules(&self) -> impl DoubleEndedIterator<Item = (usize, Rule)> {
        (0..self.added()).filter_map(|i| self.entry(i).filter(|e| e.1).map(|e| (i, e.0)))
    }

    fn has_address(&self, a: &Plain) -> bool {
        self.live() > 0 && self.find(a.bytes, WHOLE).is_some()
    }

    /// Is `a` in a subnet of the table?
    fn has_network(&self, a: &Plain) -> bool {
        if self.live() == 0 {
            return false;
        }
        for (i, bits) in (0u8..).zip(self.0.get(12..29).unwrap_or_default()) {
            let mut bits = *bits;
            while bits != 0 {
                let prefix = i * 8 + bits.trailing_zeros() as u8;
                bits &= bits - 1;
                if self.find(masked(a.bytes, prefix), prefix).is_some() {
                    return true;
                }
            }
        }
        false
    }
}

/// The bytes of a range: the 2 addresses, their families, 2 of no use.
const RANGE: usize = 36;
const RANGES_HEAD: usize = 8;

fn range_at(b: &[u8], i: usize) -> Option<(Plain, Plain)> {
    let e = b.get(RANGES_HEAD + i * RANGE..)?.get(..RANGE)?;
    let plain = |at: usize, family: usize| {
        Some(Plain {
            bytes: e.get(at..at + 16)?.try_into().ok()?,
            is_v6: *e.get(family)? != 0,
        })
    };
    Some((plain(0, 32)?, plain(16, 33)?))
}

/// Is `a` an IPv6 address that stands for no IPv4 address?
fn is_only_v6(a: &Plain) -> bool {
    std::net::Ipv6Addr::from(a.bytes).to_ipv4_mapped().is_none()
}

/// Is `a` in the range? An IPv4 address has no place among those that are only IPv6.
fn is_between(a: &Plain, (start, end): &(Plain, Plain)) -> bool {
    let fits = a.is_v6 || !is_only_v6(start) && !is_only_v6(end);
    fits && a.bytes >= start.bytes && a.bytes <= end.bytes
}

// ---- the shared list of an object --------------------------------------------------------------------------------

/// Rule tables shared by a `BlockList` and its `structuredClone` / `postMessage` clones.
#[derive(Default)]
pub(crate) struct BlockListData {
    addresses: Vec<u8>,
    subnets: Vec<u8>,
    ranges: Vec<u8>,
}

pub(crate) type SharedBlockList = Arc<Mutex<BlockListData>>;

fn lock(data: &SharedBlockList) -> MutexGuard<'_, BlockListData> {
    data.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Per-runtime weak slab of live `BlockList` objects (freed after GC).
#[derive(Default)]
pub(crate) struct BlockLists {
    live: RefCell<LiveLists>,
}

#[derive(Default)]
struct LiveLists {
    list: Vec<Option<Entry>>,
    free: Vec<usize>,
    count: usize,
    sweep_at: usize,
}

struct Entry {
    weak: WeakId,
    data: SharedBlockList,
}

const FIRST_SWEEP: usize = 64;

impl LiveLists {
    fn put(&mut self, entry: Entry) -> usize {
        self.count += 1;
        let at = self.free.pop().unwrap_or(self.list.len());
        match self.list.get_mut(at) {
            Some(place) => *place = Some(entry),
            None => self.list.push(Some(entry)),
        }
        at
    }

    fn take(&mut self, at: usize) -> Option<Entry> {
        let entry = self.list.get_mut(at)?.take()?;
        self.free.push(at);
        self.count -= 1;
        Some(entry)
    }
}

fn sweep(cx: &mut Cx<'_>, rt: &crate::state::Shared) {
    let lists = &rt.block_lists;
    let dead: Vec<usize> = {
        let live = lists.live.borrow();
        if live.count < live.sweep_at.max(FIRST_SWEEP) {
            return;
        }
        live.list
            .iter()
            .enumerate()
            .filter_map(|(at, entry)| {
                let entry = entry.as_ref()?;
                cx.weak_value(entry.weak).is_none().then_some(at)
            })
            .collect()
    };
    for at in dead {
        if let Some(entry) = lists.live.borrow_mut().take(at) {
            cx.drop_weak(entry.weak);
        }
    }
    let mut live = lists.live.borrow_mut();
    live.sweep_at = live.count * 2;
}

fn attach<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    obj: Local<'s, JsObject>,
    data: SharedBlockList,
) -> JsResult<()> {
    let rt = shared(cx)?;
    sweep(cx, &rt);
    let key = n.key(cx, It::PBlockList)?;
    let weak = cx.new_weak(obj, 0);
    let at = rt.block_lists.live.borrow_mut().put(Entry { weak, data });
    cx.private_define(obj, key, Local::number(at as f64));
    Ok(())
}

fn data_of<'s>(cx: &mut Cx<'s>, n: N<'s>, v: Local<'s>) -> JsResult<Option<SharedBlockList>> {
    if !v.is_object() {
        return Ok(None);
    }
    let key = n.key(cx, It::PBlockList)?;
    let Some(at) = cx.private_get(v, key).and_then(|v| v.as_number()) else {
        return Ok(None);
    };
    let rt = shared(cx)?;
    let live = rt.block_lists.live.borrow();
    Ok(live
        .list
        .get(at as usize)
        .and_then(Option::as_ref)
        .map(|entry| Arc::clone(&entry.data)))
}

fn list_of<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: &Args<'s>,
) -> JsResult<(N<'s>, SharedBlockList)> {
    let n = N::of(cx, args)?;
    match data_of(cx, n, this)? {
        Some(list) => Ok((n, list)),
        None => Err(cx.throw_type_error("Cannot read properties of undefined")),
    }
}

/// Adds the rules to the addresses or subnets table.
fn add_rules(data: &SharedBlockList, is_addresses: bool, rules: &[Rule]) {
    let mut guard = lock(data);
    let slot = if is_addresses {
        &mut guard.addresses
    } else {
        &mut guard.subnets
    };
    let mut t = Table(slot);
    let needs = t.added() + rules.len();
    if needs <= t.room() {
        add_all(&mut t, rules, is_addresses);
        return;
    }
    // (the rules that were removed stay behind)
    let room = (t.live() + rules.len()).max(4).next_power_of_two() * 2;
    let mut bytes = vec![0; Table::size(room)];
    set_word(&mut bytes, 8, room as u32);
    let mut to = Table(&mut bytes);
    for (_, rule) in t.rules() {
        to.push(&rule);
    }
    add_all(&mut to, rules, is_addresses);
    *slot = bytes;
}

/// `is_set`: a rule that is there already gets the family of the new one (node: the last one counts).
fn add_all(t: &mut Table<'_>, rules: &[Rule], is_set: bool) {
    for rule in rules {
        match t.find(rule.address.bytes, rule.prefix) {
            Some(i) if is_set => t.put_entry(i, rule, true),
            _ => t.push(rule),
        }
    }
}

/// Is the address blocked?
fn is_blocked(data: &SharedBlockList, a: &Plain) -> bool {
    let mut guard = lock(data);
    if Table(&mut guard.addresses).has_address(a) || Table(&mut guard.subnets).has_network(a) {
        return true;
    }
    let b = &guard.ranges;
    (0..word(b, 0) as usize).any(|i| range_at(b, i).is_some_and(|r| is_between(a, &r)))
}

/// `blockList.check(address, family)` for the address of a connection.
pub(in crate::node) fn check_text<'s>(
    cx: &mut Cx<'s>,
    block_list: Local<'s>,
    address: Local<'s>,
    version: i32,
) -> JsResult<bool> {
    let family = cx.key(if version == 6 { "ipv6" } else { "ipv4" }).value();
    let blocked = call_m(cx, block_list, "check", &[address, family])?;
    Ok(cx.to_boolean(blocked))
}

// ---- the class --------------------------------------------------------------------------------------------------------

/// `BlockList.PRIVATE_RANGES`.
const PRIVATE_RANGES: [&str; 8] = [
    "10.0.0.0/8",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "127.0.0.0/8",
    "::1/128",
    "169.254.0.0/16",
    "fe80::/10",
    "fc00::/7",
];

fn table(t: &mut HostTable) {
    t.file("node:internal/blocklist");
    t.class("BlockList", 0, construct);
    t.method(INSPECT, 2, inspect);
    t.method("addAddress", 1, add_address);
    t.method("addAddresses", 1, add_addresses);
    t.method("addRange", 2, add_range);
    t.method("addSubnet", 2, add_subnet);
    t.method("addCIDR", 1, add_cidr);
    t.method("addCIDRs", 1, add_cidrs);
    t.method("removeAddress", 1, remove_address);
    t.method("removeRange", 2, remove_range);
    t.method("removeSubnet", 2, remove_subnet);
    t.method("removeCIDR", 1, remove_cidr);
    t.method("check", 1, check);
    t.method("clear", 0, clear);
    t.method("toJSON", 0, to_json);
    t.method("fromJSON", 1, from_json);
    t.getter("rules", get_rules);
    t.getter("size", get_size);
    t.on_class();
    t.method("isBlockList", 1, is_block_list);
}

fn class<'s>(cx: &mut Cx<'s>, n: N<'s>) -> JsResult<Local<'s>> {
    let made = n.item(cx, It::BlockList);
    if !made.is_undefined() {
        return Ok(made);
    }
    let class = child_class(cx, n, table, None)?;
    let list = cx.new_array();
    for (i, range) in (0..).zip(PRIVATE_RANGES) {
        let range = cx.new_string(range)?;
        cx.set_index(list, i, range, true)?;
    }
    // (`Object.freeze`)
    let fixed = PropertyDescriptor::data(Local::int32(8), false, false, false);
    cx.define_property_or_throw(list, "length", fixed)?;
    cx.prevent_extensions(list)?;
    cx.set_elements_integrity(list, true);
    define(cx, class.into(), "PRIVATE_RANGES", list)?;
    n.put(cx, It::BlockList, class)?;
    Ok(class.into())
}

/// `net.BlockList`.
pub(super) fn get_class<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    class(cx, n)
}

/// `BlockList.isBlockList(v)`.
pub(super) fn is_list<'s>(cx: &mut Cx<'s>, n: N<'s>, v: Local<'s>) -> JsResult<bool> {
    Ok(data_of(cx, n, v)?.is_some())
}

/// Shares the backing rule tables of a `BlockList` for `structuredClone` / `postMessage`.
pub(super) fn to_clone<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    v: Local<'s>,
) -> JsResult<Option<SharedBlockList>> {
    data_of(cx, n, v)
}

/// Rebuilds a `BlockList` instance sharing `data` with its source.
pub(super) fn from_clone<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    data: &SharedBlockList,
) -> JsResult<Local<'s>> {
    let ctor = class(cx, n)?;
    let ctor_obj = cx.to_object(ctor)?;
    let proto = cx.get(ctor_obj, "prototype")?;
    let obj = cx.new_object_with_proto(proto);
    attach(cx, n, obj, Arc::clone(data))?;
    Ok(obj.into())
}

fn is_block_list<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let n = N::of(cx, &args)?;
    Ok(Local::boolean(is_list(cx, n, args.get(0))?))
}

fn construct<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let Some(target) = nt.as_object() else {
        return Err(
            cx.throw_type_error("Class constructor BlockList cannot be invoked without 'new'")
        );
    };
    let n = N::of(cx, &args)?;
    let this = cx.ordinary_create_from_constructor(target, IntrinsicId::ObjectPrototype)?;
    attach(cx, n, this, Arc::new(Mutex::new(BlockListData::default())))?;
    Ok(this.into())
}

fn inspect<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    address::show(cx, this, &args, "BlockList", |cx| {
        let o = cx.new_object();
        let rules = read(cx, this, "rules")?;
        define(cx, o, "rules", rules)?;
        Ok(o.into())
    })
}

/// The address of an argument: a `SocketAddress`, or a text of the family `family`.
fn arg<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    v: Local<'s>,
    name: &str,
    family: Local<'s>,
) -> JsResult<Plain> {
    if let Some(a) = address::plain_of(cx, n, v)? {
        return Ok(a);
    }
    validate::string(cx, v, name.into())?;
    let family = family_of(cx, family)?;
    address::plain_from(cx, v, family)
}

/// The argument `family = 'ipv4'`, a string.
fn family_of<'s>(cx: &mut Cx<'s>, family: Local<'s>) -> JsResult<Local<'s>> {
    if family.is_undefined() {
        return Ok(cx.key("ipv4").value());
    }
    validate::string(cx, family, "family".into())?;
    Ok(family)
}

fn whole(address: Plain) -> Rule {
    Rule {
        address,
        prefix: WHOLE,
    }
}

fn add_address<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, list) = list_of(cx, this, &args)?;
    let a = arg(cx, n, args.get(0), "address", args.get(1))?;
    add_rules(&list, true, &[whole(a)]);
    Ok(Local::undefined())
}

/// The items of the array `v`.
fn length<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<u64> {
    let n = read(cx, v, "length")?;
    cx.to_length(n)
}

fn item<'s>(cx: &mut Cx<'s>, v: Local<'s>, i: u64) -> JsResult<Local<'s>> {
    match v.as_object() {
        Some(o) => cx.get_index(o, i),
        None => Ok(Local::undefined()),
    }
}

fn add_addresses<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, list) = list_of(cx, this, &args)?;
    let all = args.get(0);
    validate::array(cx, all, "addresses".into())?;
    let family = family_of(cx, args.get(1))?;
    let mut rules = Vec::new();
    let mut i = 0;
    while i < length(cx, all)? {
        let v = item(cx, all, i)?;
        let a = match address::plain_of(cx, n, v)? {
            Some(a) => a,
            None => {
                if !v.is_string() {
                    validate::string(cx, v, format!("addresses[{i}]").as_str().into())?;
                }
                address::plain_from(cx, v, family)?
            }
        };
        rules.push(whole(a));
        i += 1;
    }
    add_rules(&list, true, &rules);
    Ok(Local::undefined())
}

fn remove_address<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, list) = list_of(cx, this, &args)?;
    let a = arg(cx, n, args.get(0), "address", args.get(1))?;
    let mut guard = lock(&list);
    let mut t = Table(&mut guard.addresses);
    if let Some(i) = t.find(a.bytes, WHOLE) {
        t.remove(i);
    }
    Ok(Local::undefined())
}

/// The two ends of a range.
fn ends<'s>(cx: &mut Cx<'s>, n: N<'s>, args: &Args<'s>) -> JsResult<(Plain, Plain)> {
    let start = arg(cx, n, args.get(0), "start", args.get(2))?;
    let end = arg(cx, n, args.get(1), "end", args.get(2))?;
    Ok((start, end))
}

fn add_range<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, list) = list_of(cx, this, &args)?;
    let (start, end) = ends(cx, n, &args)?;
    let has_order = start.is_v6 == end.is_v6 || !is_only_v6(&start) && !is_only_v6(&end);
    if has_order && start.bytes > end.bytes {
        let mut shown = args.get(0);
        if shown.is_string() {
            // (node shows the SocketAddress that it made)
            let class = address::class(cx, n)?;
            let options = cx.new_object();
            define(cx, options, "address", shown)?;
            let family = family_of(cx, args.get(2))?;
            define(cx, options, "family", family)?;
            shown = cx.construct(class, &[options.into()], class)?.into();
        }
        return Err(errors::invalid_arg_value(
            cx,
            &"start".into(),
            shown,
            &"must come before end".into(),
        ));
    }
    let mut guard = lock(&list);
    let b = &mut guard.ranges;
    let count = word(b, 0) as usize;
    let mut entry = [0; RANGE];
    let (addresses, rest) = entry.split_at_mut(32);
    addresses.copy_from_slice(&[start.bytes, end.bytes].concat());
    rest.copy_from_slice(&[start.is_v6.into(), end.is_v6.into(), 0, 0]);
    let at = RANGES_HEAD + count * RANGE;
    if b.len() < at + RANGE {
        b.resize(RANGES_HEAD + (count * 2).max(4) * RANGE, 0);
    }
    if let Some(to) = b.get_mut(at..at + RANGE) {
        to.copy_from_slice(&entry);
    }
    set_word(b, 0, count as u32 + 1);
    Ok(Local::undefined())
}

fn remove_range<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, list) = list_of(cx, this, &args)?;
    let range = ends(cx, n, &args)?;
    let mut guard = lock(&list);
    let b = &mut guard.ranges;
    let count = word(b, 0) as usize;
    // (the newest of two that are equal)
    if let Some(i) = (0..count).rev().find(|i| range_at(b, *i) == Some(range)) {
        let from = RANGES_HEAD + i * RANGE;
        b.copy_within(from + RANGE..RANGES_HEAD + count * RANGE, from);
        set_word(b, 0, count as u32 - 1);
    }
    Ok(Local::undefined())
}

/// The subnet of the arguments `(network, prefix, family)`.
fn subnet<'s>(
    cx: &mut Cx<'s>,
    n: N<'s>,
    [network, prefix, family]: [Local<'s>; 3],
) -> JsResult<Rule> {
    let a = arg(cx, n, network, "network", family)?;
    let most = if a.is_v6 { 128 } else { 32 };
    let bits = super::int32(cx, prefix, "prefix", 0, most)?;
    Ok(Rule {
        address: a,
        prefix: (bits + 128 - most) as u8,
    })
}

fn add_subnet<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, list) = list_of(cx, this, &args)?;
    let rule = subnet(cx, n, [args.get(0), args.get(1), args.get(2)])?;
    add_rules(&list, false, &[rule]);
    Ok(Local::undefined())
}

fn take_subnet(list: &SharedBlockList, rule: &Rule) {
    let mut guard = lock(list);
    Table(&mut guard.subnets).take(rule);
}

fn remove_subnet<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, list) = list_of(cx, this, &args)?;
    let rule = subnet(cx, n, [args.get(0), args.get(1), args.get(2)])?;
    take_subnet(&list, &rule);
    Ok(Local::undefined())
}

/// `parseCIDR(cidr)`: network, prefix, family.
fn cidr<'s>(cx: &mut Cx<'s>, v: Local<'s>) -> JsResult<[Local<'s>; 3]> {
    validate::string(cx, v, "cidr".into())?;
    let all = cx.to_rust_string(v)?;
    let fail =
        |cx: &mut Cx<'s>, why: &str| errors::invalid_arg_value(cx, &"cidr".into(), v, &why.into());
    let Some((address, prefix)) = all.rsplit_once('/') else {
        return Err(fail(
            cx,
            "must contain a prefix length (e.g. \"10.0.0.0/8\")",
        ));
    };
    // (`${parseInt(prefix, 10)}` is the text again)
    let digits = prefix.strip_prefix('-').unwrap_or(prefix);
    let is_plain = !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && (digits == "0" && prefix == "0" || !digits.starts_with('0'));
    let Some(bits) = prefix.parse::<f64>().ok().filter(|_| is_plain) else {
        return Err(fail(cx, "prefix length must be a valid integer"));
    };
    let family = if address.contains(':') {
        "ipv6"
    } else {
        "ipv4"
    };
    Ok([
        text(cx, address)?,
        Local::number(bits),
        cx.key(family).value(),
    ])
}

fn add_cidr<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = cidr(cx, args.get(0))?;
    call_m(cx, this, "addSubnet", &parts)?;
    Ok(Local::undefined())
}

fn add_cidrs<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let all = args.get(0);
    validate::array(cx, all, "cidrs".into())?;
    // (all of them are looked at before the first one is added)
    let parsed = cx.new_array();
    let mut i = 0;
    while i < length(cx, all)? {
        let v = item(cx, all, i)?;
        validate::string(cx, v, format!("cidrs[{i}]").as_str().into())?;
        let parts = cidr(cx, v)?;
        let parts = cx.new_record(&parts);
        cx.set_index(parsed, i, parts, true)?;
        i += 1;
    }
    for at in 0..i {
        let Some(parts) = cx.get_index(parsed, at)?.as_array() else {
            continue;
        };
        let mut three = [Local::undefined(); 3];
        for (j, to) in (0..).zip(three.iter_mut()) {
            *to = cx.dense_element(parts, j).unwrap_or(Local::undefined());
        }
        call_m(cx, this, "addSubnet", &three)?;
    }
    Ok(Local::undefined())
}

fn remove_cidr<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let parts = cidr(cx, args.get(0))?;
    call_m(cx, this, "removeSubnet", &parts)?;
    Ok(Local::undefined())
}

fn check<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (n, list) = list_of(cx, this, &args)?;
    let a = match address::plain_of(cx, n, args.get(0))? {
        Some(a) => a,
        None => {
            validate::string(cx, args.get(0), "address".into())?;
            let family = args.get(1);
            // (node: each other family is IPv6)
            let v6 = !family.is_undefined() && {
                validate::string(cx, family, "family".into())?;
                !cx.to_rust_string(family)?.eq_ignore_ascii_case("ipv4")
            };
            match address::parse_family(cx, args.get(0), v6)? {
                Some((ip, _)) => Plain::of(&ip),
                // (a text that is no address is not blocked)
                None => return Ok(Local::boolean(false)),
            }
        }
    };
    Ok(Local::boolean(is_blocked(&list, &a)))
}

fn clear<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, list) = list_of(cx, this, &args)?;
    let mut guard = lock(&list);
    guard.addresses.clear();
    guard.subnets.clear();
    guard.ranges.clear();
    Ok(Local::undefined())
}

fn get_size<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, list) = list_of(cx, this, &args)?;
    let mut guard = lock(&list);
    let addresses = Table(&mut guard.addresses).live();
    let subnets = Table(&mut guard.subnets).live();
    let ranges = word(&guard.ranges, 0) as usize;
    Ok(Local::number((addresses + subnets + ranges) as f64))
}

/// The texts of the rules: the addresses, then the subnets and the ranges from the newest on.
fn get_rules<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let (_, list) = list_of(cx, this, &args)?;
    let family = |a: &Plain| if a.is_v6 { "IPv6" } else { "IPv4" };
    let shown = |a: &Plain| address::text_of_ip(&a.ip());
    let lines = {
        let mut guard = lock(&list);
        let mut lines = Table(&mut guard.addresses)
            .rules()
            .map(|(_, r)| format!("Address: {} {}", family(&r.address), shown(&r.address)))
            .collect::<Vec<_>>();
        lines.extend(Table(&mut guard.subnets).rules().rev().map(|(_, r)| {
            let bits = r.prefix - if r.address.is_v6 { 0 } else { 96 };
            let a = &r.address;
            format!("Subnet: {} {}/{bits}", family(a), shown(a))
        }));
        let b = &guard.ranges;
        lines.extend((0..word(b, 0) as usize).rev().filter_map(|i| {
            let (s, e) = range_at(b, i)?;
            Some(format!("Range: {} {}-{}", family(&s), shown(&s), shown(&e)))
        }));
        lines
    };
    let out = cx.new_array();
    for (i, line) in (0..).zip(&lines) {
        let line = cx.new_string(line)?;
        cx.set_index(out, i, line, true)?;
    }
    Ok(out.into())
}

fn to_json<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    _args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    read(cx, this, "rules")
}

/// A rule that a line of `toJSON` names. (node finds it with 6 RegExps anywhere in the line.)
enum Line<'a> {
    Subnet(&'a str, f64),
    Address(&'a str),
    Range(&'a str, &'a str),
}

/// The longest start of `text` with at most `most` characters that `fits`.
fn run(text: &str, most: usize, fits: impl Fn(u8) -> bool) -> (&str, &str) {
    let n = text.bytes().take(most).take_while(|b| fits(*b)).count();
    text.split_at_checked(n).unwrap_or(("", text))
}

/// `\d{1,3}(?:\.\d{1,3}){3}` at the start of `text`.
fn v4_run(text: &str) -> Option<(&str, &str)> {
    let mut rest = text;
    for i in 0..4 {
        if i > 0 {
            rest = rest.strip_prefix('.')?;
        }
        let (digits, more) = run(rest, 3, |b| b.is_ascii_digit());
        if digits.is_empty() {
            return None;
        }
        rest = more;
    }
    text.split_at_checked(text.len() - rest.len())
}

/// `[0-9a-fA-F:.]{1,45}` at the start of `text`.
fn v6_run(text: &str) -> Option<(&str, &str)> {
    let (a, rest) = run(text, 45, |b| {
        b.is_ascii_hexdigit() || matches!(b, b':' | b'.')
    });
    (!a.is_empty()).then_some((a, rest))
}

fn parse_line(line: &str, v6: bool) -> Option<Line<'_>> {
    let family = if v6 { "IPv6 " } else { "IPv4 " };
    let one = |text| if v6 { v6_run(text) } else { v4_run(text) };
    // (the RegExps of IPv6 take capital and small letters)
    let behind = |kind: &str| {
        let head = format!("{kind}: {family}");
        let at = match v6 {
            true => line.to_ascii_lowercase().find(&head.to_ascii_lowercase()),
            false => line.find(&head),
        }?;
        line.get(at + head.len()..)
    };
    let subnet = || {
        let (network, rest) = one(behind("Subnet")?)?;
        let most = if v6 { 3 } else { 2 };
        let (bits, _) = run(rest.strip_prefix('/')?, most, |b| b.is_ascii_digit());
        Some(Line::Subnet(network, bits.parse().ok()?))
    };
    let range = || {
        let (start, rest) = one(behind("Range")?)?;
        let (end, _) = one(rest.strip_prefix('-')?)?;
        Some(Line::Range(start, end))
    };
    subnet()
        .or_else(|| Some(Line::Address(one(behind("Address")?)?.0)))
        .or_else(range)
}

fn from_json<'s>(
    cx: &mut Cx<'s>,
    this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let mut data = args.get(0);
    if let Some(s) = data.as_string() {
        let json = cx.intrinsic(IntrinsicId::Json);
        data = super::call_m(cx, json.into(), "parse", &[s.into()])?;
    }
    let fail = |cx: &mut Cx<'s>, data| {
        errors::invalid_arg_type(
            cx,
            &"data".into(),
            &["string".into(), "string[]".into()],
            data,
        )
    };
    if !cx.is_array_or_throw(data)? {
        return Err(fail(cx, data));
    }
    let count = length(cx, data)?;
    let mut lines = Vec::new();
    for i in 0..count {
        let v = item(cx, data, i)?;
        let Some(s) = v.as_string() else {
            return Err(fail(cx, data));
        };
        lines.push(cx.to_rust_string(s)?);
    }
    for line in &lines {
        for (name, v6) in [("IPv4", false), ("IPv6", true)] {
            if !line.contains(name) {
                continue;
            }
            let Some(rule) = parse_line(line, v6) else {
                continue;
            };
            let family = cx.key(if v6 { "ipv6" } else { "ipv4" }).value();
            match rule {
                Line::Subnet(network, bits) => {
                    let network = text(cx, network)?;
                    call_m(
                        cx,
                        this,
                        "addSubnet",
                        &[network, Local::number(bits), family],
                    )?;
                }
                Line::Address(a) => {
                    let a = text(cx, a)?;
                    call_m(cx, this, "addAddress", &[a, family])?;
                }
                Line::Range(start, end) => {
                    let (start, end) = (text(cx, start)?, text(cx, end)?);
                    call_m(cx, this, "addRange", &[start, end, family])?;
                }
            }
            break;
        }
    }
    Ok(Local::undefined())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    fn plain(s: &str) -> Plain {
        Plain::of(&s.parse().unwrap())
    }

    fn table(room: usize) -> Vec<u8> {
        let mut bytes = vec![0; Table::size(room)];
        set_word(&mut bytes, 8, room as u32);
        bytes
    }

    #[test]
    fn a_table_finds_what_it_has_and_forgets_what_goes() {
        let mut bytes = table(64);
        let mut t = Table(&mut bytes);
        for i in 0..64u8 {
            t.push(&whole(plain(&format!("10.0.0.{i}"))));
        }
        assert_eq!((t.added(), t.live()), (64, 64));
        for i in 0..64u8 {
            assert!(t.has_address(&plain(&format!("10.0.0.{i}"))));
            assert!(t.has_address(&plain(&format!("::ffff:10.0.0.{i}"))));
            assert!(!t.has_address(&plain(&format!("10.0.1.{i}"))));
        }
        let i = t.find(plain("10.0.0.7").bytes, WHOLE).unwrap();
        t.remove(i);
        assert!(!t.has_address(&plain("10.0.0.7")) && t.has_address(&plain("10.0.0.8")));
        assert_eq!((t.live(), t.rules().count()), (63, 63));
    }

    #[test]
    fn a_subnet_has_its_addresses_in_both_families() {
        let mut bytes = table(8);
        let mut t = Table(&mut bytes);
        let net = |s: &str, prefix| Rule {
            address: plain(s),
            prefix,
        };
        t.push(&net("192.168.1.77", 96 + 24));
        t.push(&net("2001:db8::", 32));
        for (a, is_in) in [
            ("192.168.1.1", true),
            ("::ffff:192.168.1.1", true),
            ("192.168.2.1", false),
            ("2001:db8:1::5", true),
            ("2001:db9::", false),
        ] {
            assert_eq!(t.has_network(&plain(a)), is_in, "{a}");
        }
        t.push(&net("::", 0));
        assert!(t.has_network(&plain("192.168.2.1")));
        assert_eq!(masked([255; 16], 1)[0], 128);
        assert_eq!(masked([255; 16], 128), [255; 16]);
    }

    #[test]
    fn equal_subnets_have_one_place_and_are_removed_one_by_one() {
        const MANY: usize = 512;
        let mut bytes = table(2 * MANY);
        let mut t = Table(&mut bytes);
        let net = |s: &str| Rule {
            address: plain(s),
            prefix: 96 + 8,
        };
        for _ in 0..MANY {
            t.push(&net("10.0.0.0"));
        }
        // (another text for the same addresses)
        t.push(&net("10.1.0.0"));
        t.push(&net("11.0.0.0"));
        let used = |t: &Table<'_>| {
            let places = (0..4 * MANY).filter(|at| word(t.0, HEAD + at * 4) != 0);
            places.count()
        };
        assert_eq!((t.live(), used(&t)), (MANY + 2, 2));
        let (a, b) = (plain("10.9.9.9"), plain("11.9.9.9"));
        for left in (0..MANY).rev() {
            t.take(&net("10.0.0.0"));
            assert_eq!(t.live(), left + 2);
            assert!(t.has_network(&a) && t.has_network(&b), "{left}");
        }
        t.take(&net("10.0.0.0"));
        assert_eq!(t.live(), 2);
        t.take(&net("10.1.0.0"));
        assert!(!t.has_network(&a) && t.has_network(&b));
        // The place is used again.
        t.push(&net("10.2.0.0"));
        assert!(t.has_network(&a));
        assert_eq!((t.live(), used(&t)), (2, 2));
    }

    #[test]
    fn a_range_knows_the_families() {
        let range = |a: &str, b: &str| (plain(a), plain(b));
        assert!(is_between(
            &plain("10.0.0.5"),
            &range("10.0.0.1", "10.0.0.9")
        ));
        assert!(is_between(
            &plain("::ffff:10.0.0.5"),
            &range("10.0.0.1", "10.0.0.9")
        ));
        assert!(!is_between(&plain("10.0.0.5"), &range("::", "ffff::")));
        assert!(is_between(&plain("::5"), &range("::", "ffff::")));
    }

    #[test]
    fn the_lines_of_a_list_are_read_as_node_does() {
        assert!(matches!(
            parse_line("Subnet: IPv4 192.168.1.0/24", false),
            Some(Line::Subnet("192.168.1.0", 24.0))
        ));
        assert!(matches!(
            parse_line("x address: ipv6 2001:db8::1", true),
            Some(Line::Address("2001:db8::1"))
        ));
        assert!(matches!(
            parse_line("Range: IPv4 10.0.0.1-10.0.0.10", false),
            Some(Line::Range("10.0.0.1", "10.0.0.10"))
        ));
        assert!(parse_line("Range: IPv4 10.0.0.1", false).is_none());
    }
}
