//! Many functions in one text: a piece of the text of a unit (05-aot.md stage A3).
//!
//! JIT text calls the routines of a slab that the process has one time ([`crate::shared_routines`]). A unit has
//! no address to call, so each piece of its text brings the routines that its functions call, and the calls are
//! distances inside the piece:
//!
//! ```text
//!  JIT     function --bl Stub(id)--> the slab of the process
//!  piece   [ the routines that these functions call | function | function | ... ]
//!                      ^--bl, a distance in the text--/
//! ```
//!
//! There is one translator: the text of a function is the one of [`translate_shared`], byte for byte but for the
//! distances. So each path that T1 gets, a unit has too.
//!
//! The routines are leaves up to a jump into a callee (`templates/shared.rs`): they have no frame, and the
//! return address is where the call of a leaf puts it.
//!
//! [`translate_shared`]: crate::translate_shared

use ep9_masm::{CodeDesc, Label, Target};

use crate::request::{Arch, Control, Refusal, VmLayout};
use crate::templates::shared::{NO_ENTRY, SHARED_ROUTINE_COUNT, SiteTexts, some_routines};
use crate::translate::Translation;

/// The routines that a text calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wanted([bool; SHARED_ROUTINE_COUNT]);

impl Default for Wanted {
    fn default() -> Wanted {
        Wanted([false; SHARED_ROUTINE_COUNT])
    }
}

impl Wanted {
    /// Adds the routines that `t` calls. True if one of them is new.
    pub fn add(&mut self, t: &Translation) -> bool {
        let mut new = false;
        for r in &t.desc.relocs {
            if let Some(Target::Stub(id)) = r.target()
                && let Some(w) = self.0.get_mut(id as usize)
            {
                new |= !*w;
                *w = true;
            }
        }
        new
    }
}

/// The start of a function in a piece is a multiple of this.
pub const PLACE: usize = 16;

/// What the texts of a piece have in common.
#[derive(Clone, Copy, Debug)]
pub struct PieceFacts {
    /// The target.
    pub arch: Arch,
    /// The control form.
    pub control: Control,
    /// The VM facts.
    pub layout: VmLayout,
    /// The calls, the accesses and the constructs of a site.
    pub texts: SiteTexts,
}

/// The text of a piece.
#[derive(Clone, Debug)]
pub struct Piece {
    /// The text: its relocations name nothing outside but the table and the IC words.
    pub desc: CodeDesc,
    /// The routines are the first bytes of the text, up to here.
    pub shared: u32,
    /// Where each function starts. Its offsets ([`Translation::unwind`], [`Translation::loops`]) count from there.
    pub functions: Vec<u32>,
}

/// The length of the routines `wanted`.
pub fn routines_len(facts: &PieceFacts, wanted: &Wanted) -> Result<usize, Refusal> {
    let PieceFacts {
        arch,
        control,
        layout,
        texts,
    } = facts;
    Ok(some_routines(*arch, *control, *layout, texts, &wanted.0)?
        .desc
        .text
        .len())
}

/// One text of the functions `all`, which [`translate_shared`](crate::translate_shared) made with the facts `facts`.
pub fn piece(facts: &PieceFacts, all: &[&Translation]) -> Result<Piece, Refusal> {
    let mut wanted = Wanted::default();
    for t in all {
        wanted.add(t);
    }
    let PieceFacts {
        arch,
        control,
        layout,
        texts,
    } = facts;
    let routines = some_routines(*arch, *control, *layout, texts, &wanted.0)?;
    let mut desc = routines.desc;
    let shared = desc.text.len() as u32;
    // No text calls an entry that is not there: it has the label of nothing.
    let nothing = Label(u32::MAX);
    let labels = routines.entries.map(|at| match at {
        NO_ENTRY => nothing,
        at => desc.label_at(at),
    });
    let mut functions = Vec::with_capacity(all.len());
    for t in all {
        functions.push(
            desc.append(&t.desc, PLACE, &labels)
                .map_err(|_| Refusal::Emit)?,
        );
    }
    Ok(Piece {
        desc,
        shared,
        functions,
    })
}
