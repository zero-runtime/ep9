//! The tier state of one isolate and the publish into the VM (T1 PR 3; the T1 S4 design,
//! section 3 "State per isolate" and section 12; routes TIER-JITDUMP-SEAT and
//! T1-PUBLISH-PROFILER-FAIL).
//!
//! | Rule | Where |
//! |---|---|
//! | The isolate's code chunks, each with its `CodeSpace`, live in the isolate's tier slot; the first is made at the first compile, so an isolate that compiles nothing pays nothing, and no process-wide store holds a chunk | [`Held::take`] |
//! | The code grows by chunks of [`CHUNK_LEN`] up to [`CODE_MAX`]: an object goes to the first chunk with room | [`IsolateTier::reserve`] |
//! | S-5: the state is out of the slot for the length of one hook call (the space lives in it, and the publish needs the `TierCx`) | [`Held`] |
//! | A hook that panics while it holds the state leaks the state: a slot may name code in its space | `Drop for Held` |
//! | A hook that panics before [`Held::take`] or after [`Held::put_back`] leaks the space too: the VM's sample call holds the state out of the slot then, and drops it in the unwind while the isolate lives | `Drop for IsolateTier` |
//! | A put back into a full slot leaks the state too; the slot keeps the state it holds | [`Held::put_back`] |
//! | S-1: the slot write is `Registered::commit`, in the slot step of the sink only | `VmSink` |
//! | Safe code outside the crate cannot reach the registry and slot steps: `VmSink` is crate-private, and [`publish`] (unsafe) is its only maker | `VmSink` |
//! | S-2: a registration with no commit takes its registry entry back | `ep9_vm::tier::Registered` |
//! | The profiler step is advisory (H38 D6 failure rule) | `VmSink`: the closure returns nothing |
//! | The code form (the CALL car): the registry step registers the form of the code (form N for [`publish`]; [`publish_form`] names it) | `VmSink`: `TierCx::register_form` |

use core::mem::ManuallyDrop;
use core::ops::{Deref, DerefMut, Range};
use std::io;

use ep9_platform::CodeRange;
use ep9_vm::DispatchKind;
use ep9_vm::tier::{CodeForm, FunctionRef, InstallRefused, Registered, TierCx};

use crate::space::{CodeSpace, PublishSink, Published, Reserved, UnwindSpec, Unwound};

/// The bytes of one code chunk of an isolate: a multiple of the page size and of the
/// allocation granularity on every host (16 KiB, 64 KiB). The process code range has 128 MiB,
/// so 256 isolates can hold a chunk at a time. An object longer than a chunk is refused.
/// The number is from the T1 S6 size report (aarch64, `--tier-report`): the most text of 4
/// v8-v7 kernels is 145,636 bytes with `--tier=baseline` (raytrace), and the rule is 2 times
/// that, up to a power of 2. The forced tier filled 256 KiB on raytrace.
pub const CHUNK_LEN: usize = 512 << 10;

/// The most code memory of one isolate, taken [`CHUNK_LEN`] by [`CHUNK_LEN`]; then the next
/// object is refused (H38-Q4). 16 isolates at the limit fill the process code range, and then
/// the others get no more chunks. The rule of the number (T1 S6 head 3b, proposed): the
/// smallest power of 2 that is at least 1.5 times the text of all functions that
/// octane-typescript offers with `--tier=baseline` (4,009,840 bytes on aarch64). The unit
/// tests have 2 chunks, so that they can fill them.
pub const CODE_MAX: usize = if cfg!(test) { 2 * CHUNK_LEN } else { 8 << 20 };

/// What the tier manager of one isolate counts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Publishes that reached the slot write.
    pub published: u64,
    /// Publishes that the registry step refused. Each leaves its object in the space as bytes
    /// that never run (no free in v1, H38-Q4).
    pub refused: u64,
}

/// The tier state of one isolate, in its tier slot (`TierCx::state`): the code spaces, each
/// the owner of one chunk of the process code range, and the counts. It drops with the
/// isolate, after `Cx`, when no code of the isolate runs (`ep9_vm` `tier.rs`): the unwind
/// registrations, then the code memory, then the chunk (its pages go back to the range).
///
/// A drop while the thread panics leaks the spaces. A hook that panics before [`Held::take`]
/// or after [`Held::put_back`] unwinds out of the VM's sample call, which holds the state out
/// of the slot for the hook call, so the state drops while the isolate lives and a dispatch
/// slot may name code in its space; an embedder can catch the panic and call that code. Only a
/// build that unwinds gets there (debug and test builds; the release profile aborts, H23).
#[derive(Debug)]
pub struct IsolateTier {
    /// Dropped by `Drop for IsolateTier` only when the thread does not panic.
    spaces: ManuallyDrop<Vec<CodeSpace>>,
    counts: Counts,
}

/// A code space with a new chunk of the process code range.
fn new_space() -> io::Result<CodeSpace> {
    let range = CodeRange::process().map_err(io::Error::other)?;
    CodeSpace::new(range.alloc(CHUNK_LEN)?)
}

impl IsolateTier {
    /// A state with 1 code space of [`CHUNK_LEN`] bytes from the process code range.
    pub fn new() -> io::Result<IsolateTier> {
        Ok(IsolateTier {
            spaces: ManuallyDrop::new(vec![new_space()?]),
            counts: Counts::default(),
        })
    }

    /// Room for one object ([`CodeSpace::reserve`]) in the first space that has it, else in a
    /// new space. `OutOfMemory`, a refusal that the caller keeps, if the isolate has
    /// [`CODE_MAX`] bytes, if the object is longer than a chunk (then no chunk is taken), or if
    /// the process code range has no chunk left.
    pub fn reserve(&mut self, text_len: usize, unwind: UnwindSpec) -> io::Result<Reserved<'_>> {
        let room = |s: &CodeSpace| s.has_room(text_len, &unwind);
        let at = match self.spaces.iter().position(room) {
            Some(at) => at,
            None => {
                let more = self.spaces.len() < CODE_MAX / CHUNK_LEN;
                let fits = unwind.object_len(text_len).is_some_and(|n| n <= CHUNK_LEN);
                if !more || !fits {
                    return Err(io::Error::new(
                        io::ErrorKind::OutOfMemory,
                        "the code spaces of the isolate are full",
                    ));
                }
                self.spaces.push(new_space()?);
                self.spaces.len() - 1
            }
        };
        self.spaces[at].reserve(text_len, unwind)
    }

    /// The code spaces, in the order of their first object.
    pub fn spaces(&self) -> &[CodeSpace] {
        &self.spaces
    }

    /// The counts.
    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Counts the result of one [`publish`].
    pub fn count(&mut self, r: &Result<Published, PublishError>) {
        match r {
            Ok(_) => self.counts.published += 1,
            Err(_) => self.counts.refused += 1,
        }
    }
}

impl Drop for IsolateTier {
    /// Drops the spaces, or leaks them while the thread panics (the doc of [`IsolateTier`]).
    fn drop(&mut self) {
        if !std::thread::panicking() {
            // SAFETY: this is the one drop of `spaces`; nothing reads the field after it.
            unsafe { ManuallyDrop::drop(&mut self.spaces) }
        }
    }
}

/// The isolate's [`IsolateTier`] while a hook holds it out of the tier slot (rule S-5): the
/// code space lives in the state, and [`publish`] needs the `TierCx`. [`Held::put_back`] puts
/// it back. A `Held` dropped with no `put_back` (a panic in the hook), or put back into a full
/// slot, leaks the state: a slot may name code in its space, so the space must not be freed
/// while the isolate lives.
#[derive(Debug)]
pub struct Held(Option<Box<IsolateTier>>);

impl Held {
    /// Takes the isolate's state out of the tier slot of `cx`; at the first call it makes the
    /// state ([`IsolateTier::new`]: the chunk and the code space). `InvalidData` if the slot
    /// holds a state of another type (the slot keeps it); the error of `IsolateTier::new` if
    /// the code range has no room (the slot stays empty, so a later call tries again).
    pub fn take(cx: &mut TierCx<'_>) -> io::Result<Held> {
        let slot = cx.state();
        let tier = match slot.take() {
            None => Box::new(IsolateTier::new()?),
            Some(any) => match any.downcast::<IsolateTier>() {
                Ok(tier) => tier,
                Err(other) => {
                    *slot = Some(other);
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the tier slot holds a state of another tier manager",
                    ));
                }
            },
        };
        Ok(Held(Some(tier)))
    }

    /// Puts the state back into the tier slot of `cx`. If the slot holds a state already (a
    /// second [`Held::take`] in the same hook found the slot empty, made a new state and put
    /// it back first), the slot keeps that state and this one is not put back: it leaks, as a
    /// `Held` dropped with no `put_back` does (`Drop for Held`). A dispatch slot may name code
    /// in either space, so neither space is freed while the isolate lives. The check runs in
    /// every build.
    pub fn put_back(mut self, cx: &mut TierCx<'_>) {
        let slot = cx.state();
        if slot.is_some() {
            // `self` drops here with its state: `Drop for Held` leaks it.
            return;
        }
        *slot = self.0.take().map(|t| t as Box<dyn core::any::Any>);
    }
}

impl Deref for Held {
    type Target = IsolateTier;

    fn deref(&self) -> &IsolateTier {
        self.0.as_deref().expect("a held state")
    }
}

impl DerefMut for Held {
    fn deref_mut(&mut self) -> &mut IsolateTier {
        self.0.as_deref_mut().expect("a held state")
    }
}

impl Drop for Held {
    /// Not put back: leak the state, so no code that a slot names is freed.
    fn drop(&mut self) {
        if let Some(tier) = self.0.take() {
            core::mem::forget(tier);
        }
    }
}

/// The [`PublishSink`] of one function of the VM: the D6 registry, profiler and slot steps
/// through the `ep9_vm` seat (T1 PR 3, routes TIER-JITDUMP-SEAT and
/// T1-PUBLISH-PROFILER-FAIL).
///
/// | Step | What it does |
/// |---|---|
/// | registry | `TierCx::register_form` (the kind byte as a `DispatchKind`, the form of the sink): the checks, the tier word, the registry entry. A refusal is kept ([`VmSink::refusal`]) and stops the publish |
/// | profiler | calls the closure: advisory, it returns nothing |
/// | slot | `Registered::commit`: the slot write, last (R4) |
///
/// A sink dropped between its registry and slot steps (a panic in the profiler closure) drops
/// its `Registered`, which takes the registry entry back (rule S-2).
///
/// Crate-private: its registry and slot steps are safe trait methods that register and
/// install any range they get, so only [`publish`] (unsafe) makes a sink, and it gives the
/// sink to `Unwound::publish` only.
pub(crate) struct VmSink<'a, 't: 'r, 'r, P> {
    cx: &'a mut TierCx<'t>,
    f: FunctionRef<'r>,
    form: CodeForm,
    pending: Option<Registered<'r>>,
    refused: Option<InstallRefused>,
    profiler: P,
}

impl<'a, 't: 'r, 'r, P: FnMut(Range<usize>, &str)> VmSink<'a, 't, 'r, P> {
    /// A sink that publishes code of the form `form` for `f`, with the profiler step
    /// `profiler`.
    ///
    /// # Safety
    /// Every range given to the registry step is the text of code with the ABI of `form` (the
    /// `NativeEntry` ABI for form N; the T0 handler ABI and the jump rules for form T,
    /// `TierCx::register_form`) that runs the bytecode of `f` and follows the `RuntimeTable`
    /// rules (the contract of `TierCx::install`), and it stays mapped and unchanged while the
    /// isolate lives: its space is in the isolate's tier state ([`Held::put_back`]).
    pub(crate) unsafe fn new(
        cx: &'a mut TierCx<'t>,
        f: FunctionRef<'r>,
        form: CodeForm,
        profiler: P,
    ) -> Self {
        VmSink {
            cx,
            f,
            form,
            pending: None,
            refused: None,
            profiler,
        }
    }

    /// The refusal of the registry step, if it refused.
    pub(crate) fn refusal(&self) -> Option<InstallRefused> {
        self.refused
    }
}

impl<'t: 'r, 'r, P: FnMut(Range<usize>, &str)> PublishSink for VmSink<'_, 't, 'r, P> {
    fn registry(&mut self, code: Range<usize>, kind: u8) -> io::Result<()> {
        let kind = DispatchKind::from_u8(kind).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "not a dispatch kind byte")
        })?;
        // SAFETY: the contract of `VmSink::new` covers every range given to this step. The
        // type is crate-private and `publish_form` is its only maker, which gives the sink to
        // `Unwound::publish` only, so `code` is the text of the object that it publishes.
        match unsafe { self.cx.register_form(self.f, kind, self.form, code) } {
            Ok(r) => {
                self.pending = Some(r);
                Ok(())
            }
            Err(e) => {
                self.refused = Some(e);
                Err(io::Error::other(format!("the VM refused the code: {e:?}")))
            }
        }
    }

    fn profiler(&mut self, code: Range<usize>, name: &str) {
        (self.profiler)(code, name);
    }

    fn slot(&mut self, entry: usize) {
        let r = self
            .pending
            .take()
            .expect("the D6 order: the registry step comes before the slot step");
        assert_eq!(r.entry().start, entry, "the slot names the registered code");
        r.commit();
    }
}

/// Why [`publish`] stopped: at the registry step, the last step that can refuse. The object
/// stays in the space (H38-Q4); the function stays on T0 with its tier word as it was.
#[derive(Debug)]
pub enum PublishError {
    /// The VM refused the registry step (`TierCx::register`).
    Refused(InstallRefused),
    /// The sink failed before it asked the VM (a kind byte that is no dispatch kind).
    Sink(io::Error),
}

/// Publishes `object` for `f` in the D6 order through the crate's `VmSink`: the registry
/// entry (`TierCx::register`), the profiler step (`profiler(code, name)`, advisory), then the
/// slot write (`Registered::commit`), last. From then on calls of `f` enter the code.
///
/// # Safety
/// The object is code with the `NativeEntry` ABI that runs the bytecode of `f` and follows
/// the `RuntimeTable` rules (the contract of `TierCx::install`), and it stays mapped and
/// unchanged while the isolate lives: its space is in the isolate's tier state
/// ([`Held::put_back`]).
pub unsafe fn publish<'t: 'r, 'r>(
    object: Unwound<'_>,
    cx: &mut TierCx<'t>,
    f: FunctionRef<'r>,
    name: &str,
    profiler: impl FnMut(Range<usize>, &str),
) -> Result<Published, PublishError> {
    // SAFETY: the caller's contract (form N code).
    unsafe { publish_form(object, cx, f, name, CodeForm::Nested, profiler) }
}

/// [`publish`] for code of the form `form` (the CALL car): the registry step is
/// `TierCx::register_form`, which refuses a form that the kind or the target cannot run
/// (form T on Windows) before anything changes.
///
/// # Safety
/// As [`publish`], with the ABI of `form`: for `CodeForm::Threaded`, the object's entry has
/// the T0 handler ABI (`(cx, pc, fp, acc) -> u64`, entered by a jump from the handler of byte
/// 0xFD) and leaves only by a jump through `Cx.table` (`TierCx::register_form`).
pub unsafe fn publish_form<'t: 'r, 'r>(
    object: Unwound<'_>,
    cx: &mut TierCx<'t>,
    f: FunctionRef<'r>,
    name: &str,
    form: CodeForm,
    profiler: impl FnMut(Range<usize>, &str),
) -> Result<Published, PublishError> {
    // SAFETY: the caller's contract.
    let mut sink = unsafe { VmSink::new(cx, f, form, profiler) };
    object
        .publish(&mut sink, name)
        .map_err(|e| match sink.refusal() {
            Some(r) => PublishError::Refused(r),
            None => PublishError::Sink(e),
        })
}
