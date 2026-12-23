//! The record that the machine code and its host share, for one run.
//!
//! ```text
//! enter (Rust) --fills--> Call --read by--> the prologue
//!                          ^ position, unit, ticks, stack: written by the code at a host call,
//!                          | read back after it (the host may change them)
//!                          host: the Rust side of the run ([`crate::enter`])
//! ```

/// The free entries that one check of the backtrack stack gives. So many pushes may follow it with
/// no other check (V8 `RegExpStack::kStackLimitSlackSlotCount`).
pub(crate) const ROOM_ENTRIES: usize = 32;

/// The ticks (backtracks and jumps back) between two polls: those of the interpreter.
pub(crate) const TICKS: u32 = ep9_rx1::interpreter::POLL_INTERVAL;

/// How the code ended a run, and what a host call answers. From [`INTERRUPTED`] on the run ends.
pub(crate) const NO_MATCH: u32 = 0;
pub(crate) const MATCH: u32 = 1;
/// The poll said true.
pub(crate) const INTERRUPTED: u32 = 2;
/// The interpreter has to run this exec from the start.
pub(crate) const RETRY: u32 = 3;
/// A fact of [`crate::lower`] does not hold: a fault of this crate, seen by a debug build only.
pub(crate) const FALSE_FACT: u32 = 4;

/// The host function: the record and an [`crate::masm::Ask`].
pub(crate) type HostFn = extern "C" fn(*mut Call, u32) -> u32;

/// The record. (The pairs that a prologue loads are next to each other.)
#[repr(C)]
#[derive(Debug)]
pub(crate) struct Call {
    /// The first unit of the subject.
    pub(crate) subject: *const u8,
    /// The registers of the pattern.
    pub(crate) registers: *mut i32,
    /// The next free entry of the backtrack stack.
    pub(crate) stack: *mut i32,
    /// [`ROOM_ENTRIES`] entries before the end of the stack.
    pub(crate) room: *mut i32,
    /// The first entry of the stack.
    pub(crate) stack_base: *mut i32,
    /// 256 bytes: 1 for each unit of the class `\w`.
    pub(crate) words: *const u8,
    /// The upper 32 bits of each address in the code, in place.
    pub(crate) high: u64,
    /// Where the code goes on after a host call.
    pub(crate) resume: u64,
    pub(crate) position: u32,
    pub(crate) length: u32,
    pub(crate) unit: u32,
    pub(crate) ticks: u32,
    pub(crate) host: HostFn,
    /// The `Host` of the run.
    pub(crate) state: *mut (),
}

/// The offset of a field of [`Call`], for the code generators.
macro_rules! offset {
    ($field:ident) => {
        core::mem::offset_of!(crate::frame::Call, $field) as i32
    };
}
pub(crate) use offset;

/// The class `\w`, as bytes (V8 `RegExpMacroAssembler::word_character_map`).
pub(crate) static WORDS: [u8; 256] = {
    let mut map = [0; 256];
    let mut c = 0;
    while c < 128 {
        map[c] = matches!(c as u8, b'0'..=b'9' | b'A'..=b'Z' | b'_' | b'a'..=b'z') as u8;
        c += 1;
    }
    map
};
