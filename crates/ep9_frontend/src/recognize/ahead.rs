//! A second pass over a long eval text, at the same time as the first one: the front-end worker of the
//! thread, which waits while a small job runs on the caller, reads functions from the end of the
//! text backwards.
//!
//! ```text
//! text      | block 0 | block 1 | block 2 | block 3 | block 4 | block 5 |
//! caller      ------- the pass --------->             takes the functions that are ready
//! worker                          <--- 3 <--- 4 <--- 5   each block: its functions, alone
//! ```
//!
//! | # | Rule | Why |
//! |---|---|---|
//! | A1 | The first pass reads the text to its end by the grammar. At the `(` of a function it takes the result of the helper, if there is one, and goes on after the `}` | The helper guesses where a function starts (the word can stand in a string). What it reads from there is used only when the first pass finds a function there |
//! | A2 | A result is used only for the same place (its first byte and its `(`), strictness and own name, for a plain function with no hint of a call, outside of every class body, and with [`DEPTH`] levels of nesting to spare. It has no private name | The facts of a function depend on its text and on these. So the facts of a text that both take are the same with a helper and without one, whatever the two threads do. Debug builds compare the two. But a text can take the full path in one run and not in another, because two tables of a pass hold more than one function: the names ([`super::Reason::HashProbe`]; the first pass does not get the local names of these functions) and the guesses of [`ArrowScan`] (each starts at another `(`). A pass that takes the text is right in both cases (R1). Known limit: for a text that layer 0 counts as too deep by mistake, the full path gives a RangeError, and the recognizer runs it |
//! | A3 | The first pass never waits, but for A8 at its end. A block that is not ready is read here | A thread that does not run costs nothing but the start |
//! | A4 | The helper stops at the block of the first pass, and at the end of that pass. It looks before each function, and it reads at most [`REACH`] bytes for one | The next job of the worker does not wait long. A longer function has functions in it, which were read before it |
//! | A5 | An error of the helper is no error of the text: there is no result then | R1 of the recognizer |
//! | A6 | The helper gives up after [`TRIAL`] blocks with few functions, and when its results take [`KEPT`] bytes | A2 takes nothing in a class body, so a text of classes gains nothing. A long comment can be full of functions that nobody takes |
//! | A7 | No helper if the process has too few processors for all its threads that compile ([`worker::has_a_spare_processor`]) | There it takes the time of another first pass |
//! | A8 | The first pass ends only when the helper has no lent text any more ([`SourceText::is_lent`]), on every way: the drop of [`Ahead`] waits for the function that the helper reads | The bytes are those of a cell of the GC heap. They can be gone right after the eval (T4 of `eval_text.rs` in `ep9_vm`) |

use core::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use ep9_bytecode::SourceText;

use super::lex::{ArrowScan, Lexer, T};
use super::names::{ARGUMENTS, EVAL};
use super::stmt::{Accessor, Shape};
use super::{ClassNode, Code, Context, Gram, Limits, MAX_NEST, NameId, Node, Parser, class};
use crate::l1::LimitScope;
use crate::regex_check::Literals;
use crate::worker;

/// The bytes of the shortest text with a helper. The pass over it takes some 0.3 ms, and the start of
/// the helper some 0.01 ms.
const LONG: usize = 32 << 10;
/// The bytes of a block. A shorter one has the tables of the names set up more often.
const BLOCK: usize = 8 << 10;
/// A4. Also the most white space, and the longest name, at the start of a function that it looks at.
const REACH: usize = 16 << 10;
/// After so many blocks the helper stops if less than a quarter of their bytes is in functions that it
/// read: a text of classes, methods or data gains nothing, and the results would only take memory.
const TRIAL: usize = 8;
/// The most bytes that the results of one helper take. Those of the programs in `third_party` are 0.1 to 0.7
/// times their text; the smallest functions, `function(){}`, give 10 times theirs.
const KEPT: usize = 32 << 20;
/// A2: the most levels ([`super::MAX_NEST`]) in a function that the helper reads.
const DEPTH: u32 = 64;
/// [`Shared::first`] after the end of the first pass.
const OVER: u32 = u32::MAX;
/// In [`super::Facts::free`] during the pass: a name of [`Ahead::names`].
const FAR: NameId = 1 << 31;

/// What the two threads share.
struct Shared {
    /// The helper holds the lock for a block. A text with bytes of its own stays here, so the helper can
    /// still read a function when the eval is over. A lent one is taken out (A8).
    text: Mutex<Option<SourceText>>,
    /// The bytes of the text are those of another owner.
    lent: bool,
    /// The bytes of a block.
    size: usize,
    blocks: Box<[OnceLock<Block>]>,
    /// The block in which the first pass is, or [`OVER`].
    first: AtomicU32,
    /// The first pass is in strict code. A guess for the functions behind it.
    strict: AtomicBool,
}

/// The functions that start in one block, and what [`super::Facts`] has of them.
#[derive(Default)]
struct Block {
    strict: bool,
    /// By `open`.
    functions: Vec<Far>,
    nodes: Vec<Node>,
    classes: Vec<ClassNode>,
    free: Vec<NameId>,
    /// The places of the names that the functions leave to the code around them.
    left: Vec<(u32, u32)>,
    /// The places of the names in `free`.
    names: Vec<(u32, u32)>,
}

/// A function of a [`Block`]: its parts in the lists of that.
struct Far {
    /// Its first byte, as in [`Shape::start`].
    start: u32,
    /// Its `(`.
    open: u32,
    end: u32,
    /// Its name is a name of its own (a function expression).
    own: bool,
    /// Its node.
    node: u32,
    height: u32,
    visits: usize,
    nodes: Range<usize>,
    classes: Range<usize>,
    free: Range<usize>,
    left: Range<usize>,
}

impl Block {
    /// The bytes that it takes until the end of the pass.
    fn bytes(&self) -> usize {
        size_of_val(&self.functions[..])
            + size_of_val(&self.nodes[..])
            + size_of_val(&self.classes[..])
            + size_of_val(&self.free[..])
            + size_of_val(&self.left[..])
            + size_of_val(&self.names[..])
    }
}

impl Far {
    /// Its bytes from the `(` on.
    fn len(&self) -> usize {
        (self.end - self.open) as usize
    }
}

/// The helper of a pass, on the side of the first pass. At its end the helper stops.
pub(super) struct Ahead {
    shared: Arc<Shared>,
    /// Per block: where its names start in `names`, or [`OVER`].
    bases: Vec<u32>,
    names: Vec<(u32, u32)>,
}

#[cfg(test)]
std::thread_local! {
    /// The functions that the passes of this thread took.
    pub(super) static TAKEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.shared.first.store(OVER, Ordering::Relaxed);
        worker::take_back();
        if self.shared.lent {
            // A8. The helper holds the lock for one function more at most.
            drop(self.shared.text().take());
        }
    }
}

impl Shared {
    fn new(text: &SourceText, size: usize) -> Self {
        // A `"use strict"` for the whole text, or for the function around it.
        let start = &text.as_bytes()[..text.len().min(1 << 10)];
        let strict = start.windows(10).any(|w| w == b"use strict");
        let blocks = text.len().div_ceil(size);
        Self {
            text: Mutex::new(Some(text.clone())),
            lent: text.is_lent(),
            size,
            blocks: (0..blocks).map(|_| OnceLock::new()).collect(),
            first: AtomicU32::new(0),
            strict: AtomicBool::new(strict),
        }
    }

    /// A panic of the helper changes nothing in the text.
    fn text(&self) -> MutexGuard<'_, Option<SourceText>> {
        self.text.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The first pass is in the block `at` or behind it.
    fn is_past(&self, at: usize) -> bool {
        self.first.load(Ordering::Relaxed) as usize >= at
    }
}

impl Ahead {
    fn new(shared: Arc<Shared>) -> Self {
        Self {
            bases: vec![OVER; shared.blocks.len()],
            names: Vec::with_capacity(shared.blocks.len().saturating_mul(8)),
            shared,
        }
    }

    /// Starts the helper of a pass over `text`. `None`: the text is short, no processor is spare, or this
    /// thread has no worker that waits.
    pub(super) fn start(text: &SourceText) -> Option<Self> {
        if text.len() < LONG || !worker::has_a_spare_processor() {
            return None;
        }
        let shared = Arc::new(Shared::new(text, BLOCK));
        let far = Arc::clone(&shared);
        // A5. The blocks are set whole or not at all.
        let help = move || drop(catch_unwind(AssertUnwindSafe(|| help(&far))));
        worker::offer(Box::new(move |_| help())).then(|| Self::new(shared))
    }

    /// Test only: a helper that has read all blocks of `size` bytes.
    #[cfg(test)]
    pub(super) fn ready(text: &SourceText, size: usize, strict: bool) -> Self {
        let shared = Arc::new(Shared::new(text, size));
        shared.strict.store(strict, Ordering::Relaxed);
        help(&shared);
        Self::new(shared)
    }

    /// Gives `names` the names of the helper, and `free` their ids there.
    pub(super) fn finish(&mut self, names: &mut Vec<(u32, u32)>, free: &mut [NameId]) {
        if self.names.is_empty() {
            return;
        }
        let base = names.len() as u32;
        for id in free.iter_mut().filter(|id| **id & FAR != 0) {
            *id = (*id & !FAR) + base;
        }
        names.reserve(self.names.len());
        names.append(&mut self.names);
    }
}

/// The job of the helper.
fn help(shared: &Shared) {
    let _limit = LimitScope::small();
    let (mut covered, mut kept) = (0, 0);
    for (done, at) in (1..shared.blocks.len()).rev().enumerate() {
        // A6.
        let gains = done < TRIAL || covered / done >= shared.size / 4;
        if shared.is_past(at) || !gains || kept >= KEPT {
            return;
        }
        let text = shared.text();
        let Some(block) = text.as_ref().and_then(|text| read(shared, text, at)) else {
            return;
        };
        covered += block.functions.iter().map(Far::len).sum::<usize>();
        kept += block.bytes();
        let _ = shared.blocks[at].set(block);
    }
}

/// The functions that start in the block `at`. `None`: the first pass is there.
fn read(shared: &Shared, text: &str, at: usize) -> Option<Block> {
    let mut block = Block {
        strict: shared.strict.load(Ordering::Relaxed),
        ..Block::default()
    };
    let mut from = at * shared.size;
    let end = text.len().min(from + shared.size);
    let mut head = Head::next(text.as_bytes(), from, end);
    if head.is_none() {
        return Some(block);
    }
    let mut p = Parser::<false>::new(
        text,
        shared.size,
        Code::Script,
        Literals::Unknown,
        shared.size / 64 + 4,
        Limits::whole(usize::MAX),
        ArrowScan::default(),
    );
    p.cx.strict = block.strict;
    p.nest = MAX_NEST - DEPTH;
    let around = p.cx;
    while let Some(this) = head {
        if shared.is_past(at) {
            return None;
        }
        // Not taken: the functions in it can be.
        from = this.open as usize;
        if let Some(far) = p.far_function(&this, around, &mut block.left) {
            from = far.end as usize;
            block.functions.push(far);
        }
        head = Head::next(text.as_bytes(), from, end);
    }
    // They stay until the end of the first pass, so they take no more than they need.
    if !block.functions.is_empty() {
        block.names = p.names.ranges();
        block.nodes = p.nodes.as_slice().into();
        block.classes = p.classes.as_slice().into();
        block.free = p.free.as_slice().into();
        block.functions.shrink_to_fit();
        block.left.shrink_to_fit();
        block.names.shrink_to_fit();
    }
    Some(block)
}

/// What is probably the start of a function: `function (`, or with a name.
struct Head {
    /// The `f`.
    start: u32,
    /// The `(`.
    open: u32,
    /// The name of an expression.
    own: Option<(u32, u32)>,
}

impl Head {
    /// The first one that starts in `from..end`.
    fn next(text: &[u8], mut from: usize, end: usize) -> Option<Self> {
        const WORD: &[u8] = b"function";
        while let Some(i) = text[from.min(end)..end].iter().position(|&b| b == b'f') {
            let start = from + i;
            from = start + 1;
            if text[start..].starts_with(WORD)
                && let Some(head) = Self::at(text, start, start + WORD.len())
            {
                return Some(head);
            }
        }
        None
    }

    /// The word `function` is `start..end`. `None`: it is a part of a longer word, or a generator, or
    /// a function that is probably called at once (A2).
    fn at(text: &[u8], start: usize, end: usize) -> Option<Self> {
        let is_word = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$');
        let is_space = |b: &u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r');
        // (No scan is longer than [`REACH`]: the end of the pass can wait for it, A8.)
        let near = |from: usize| text[from..].iter().take(REACH);
        let skip = |from: usize| from + near(from).take_while(|b| is_space(b)).count();
        let before = |to: usize| {
            let from = to.saturating_sub(REACH);
            let at = text[from..to].iter().rposition(|b| !is_space(b));
            at.map_or((0, b';'), |i| (from + i, text[from + i]))
        };
        if start > 0 && is_word(&text[start - 1]) {
            return None;
        }
        let (at, last) = before(start);
        match last {
            // `(function` is a group, but for the first argument of a call.
            b'(' if !matches!(before(at).1, b')' | b']') && !is_word(&before(at).1) => return None,
            b'!' | b'~' | b'+' | b'-' => return None,
            _ => {}
        }
        let name = skip(end);
        let name_end = name + near(name).take_while(|b| is_word(b)).count();
        let open = skip(name_end);
        if text.get(open) != Some(&b'(') || (name_end > name && name == end) {
            return None;
        }
        // After these a statement starts, and the name of a declaration is one of the code around it.
        let declares = matches!(last, b';' | b'{' | b'}');
        Some(Self {
            start: start as u32,
            open: open as u32,
            own: (name_end > name && !declares).then_some((name as u32, name_end as u32)),
        })
    }
}

impl Parser<'_, false> {
    /// Reads the function at `head` in the context `around`. `None`: it is not valid, too long, too deep,
    /// or it uses a private name; then nothing of it stays.
    fn far_function(
        &mut self,
        head: &Head,
        around: Context,
        left: &mut Vec<(u32, u32)>,
    ) -> Option<Far> {
        let (nodes, classes, free) = (self.nodes.len(), self.classes.len(), self.free.len());
        let (nest, visits, from) = (self.nest, self.names.visits(), left.len());
        self.height = 0;
        let node = self.read_function(head);
        if let Ok(node) = node
            && !self.cx.private
            && self.private.count == 0
        {
            self.names.take_left(left);
            return Some(Far {
                start: head.start,
                open: head.open,
                end: self.nodes[node as usize].end,
                own: head.own.is_some(),
                node: node - nodes as u32,
                height: self.height,
                visits: self.names.visits() - visits,
                nodes: nodes..self.nodes.len(),
                classes: classes..self.classes.len(),
                free: free..self.free.len(),
                left: from..left.len(),
            });
        }
        self.names.forget_scopes();
        self.nodes.truncate(nodes);
        self.classes.truncate(classes);
        self.free.truncate(free);
        self.labels.clear();
        self.private = class::PrivateNames::default();
        (self.cx, self.nest, self.why, self.repeats) = (around, nest, None, false);
        // The next one can be in the text of this one, and that can be another text there: no hint and no
        // guess stays.
        (self.hint, self.arrows) = (u32::MAX, ArrowScan::default());
        None
    }

    fn read_function(&mut self, head: &Head) -> Gram<u32> {
        let end = self.text.len().min(head.open as usize + REACH);
        self.lx = Lexer::between(self.text, head.open as usize, end);
        self.lx.next();
        let own_name = match head.own {
            Some((start, end)) => {
                let id = self.names.intern(start, end);
                Some(self.named(id)?)
            }
            None => None,
        };
        if own_name.is_some_and(|id| id <= ARGUMENTS) {
            return self.unexpected();
        }
        self.function(Shape {
            start: head.start,
            goal: false,
            generator: false,
            is_async: false,
            accessor: Accessor::No,
            method: false,
            derived_constructor: false,
            own_name,
            hinted: false,
        })
    }
}

impl<const FILE: bool> Parser<'_, FILE> {
    /// The current token is the `(` of the function `shape`: takes the result of the helper. Its node
    /// then, and the token after the function is current.
    pub(super) fn take_far(&mut self, shape: &Shape) -> Gram<Option<u32>> {
        let Some(mut ahead) = self.ahead.take() else {
            return Ok(None);
        };
        let taken = self.take_from(&mut ahead, shape);
        #[cfg(test)]
        if let Ok(Some(_)) = taken {
            TAKEN.set(TAKEN.get() + 1);
        }
        self.ahead = Some(ahead);
        taken
    }

    fn take_from(&mut self, ahead: &mut Ahead, shape: &Shape) -> Gram<Option<u32>> {
        let Ahead {
            shared,
            bases,
            names,
            ..
        } = ahead;
        let open = self.lx.start;
        // The block has the functions whose first byte is in it.
        let at = shape.start as usize / shared.size;
        shared.first.store(at as u32, Ordering::Relaxed);
        shared.strict.store(self.cx.strict, Ordering::Relaxed);
        // A2.
        let plain = matches!(shape.accessor, Accessor::No)
            && !(shape.goal || shape.generator || shape.is_async || shape.hinted)
            && !(shape.method || shape.derived_constructor)
            && self.cx.classes == 0
            && self.nest + DEPTH <= MAX_NEST;
        if !plain || self.lx.kind != T::LParen {
            return Ok(None);
        }
        let Some(block) = shared.blocks.get(at).and_then(OnceLock::get) else {
            return Ok(None);
        };
        let found = block.functions.binary_search_by_key(&open, |f| f.open);
        let Some(far) = found.ok().map(|i| &block.functions[i]) else {
            return Ok(None);
        };
        // Another start: a comment before the `(` has the word too, as in `function a // function b`. The
        // name is another one then. The list of each function is in the room, as in `close_node`.
        if far.start != shape.start
            || block.strict != self.cx.strict
            || far.own != shape.own_name.is_some()
            || self.free.len() + far.free.len() >= self.room
        {
            return Ok(None);
        }
        let counted = self.names.add_visits(far.visits);
        self.named(counted)?;
        for &(start, len) in &block.left[far.left.clone()] {
            let id = self.names.intern(start, start + len);
            let id = self.named(id)?;
            if id == EVAL {
                self.names.found_at(id, start);
            }
            self.names.reference(id);
        }
        if bases[at] == OVER {
            bases[at] = names.len() as u32;
            names.extend_from_slice(&block.names);
        }
        let first = self.nodes.len();
        let moved = |i: u32| i - far.nodes.start as u32 + first as u32;
        let free = self.free.len() as u32;
        let listed = |i: u32| i - far.free.start as u32 + free;
        let nodes = block.nodes[far.nodes.clone()].iter();
        self.nodes.extend(nodes.map(|n| Node {
            next: moved(n.next),
            free: listed(n.free),
            body_free: listed(n.body_free),
            all_free: listed(n.all_free),
            ..*n
        }));
        let classes = block.classes[far.classes.clone()].iter();
        self.classes.extend(classes.map(|c| ClassNode {
            constructor: c.constructor.map(moved),
            ..*c
        }));
        let far_free = block.free[far.free.clone()].iter();
        self.free.extend(far_free.map(|id| (id + bases[at]) | FAR));
        let node = first as u32 + far.node;
        self.nodes[node as usize].placed = self.cx.placed > shape.start;
        self.height = self.height.max(far.height);
        // As at the end of `function`.
        self.hinted = false;
        self.lx.skip_to(far.end);
        self.lx.next();
        Ok(Some(node))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blocks that a helper reads, of all blocks of `text`.
    fn read_blocks(text: &str) -> (usize, usize) {
        let shared = Shared::new(&text.into(), BLOCK);
        help(&shared);
        let read = shared.blocks.iter().filter(|b| b.get().is_some()).count();
        (read, shared.blocks.len())
    }

    /// A6. The block 0 is never read.
    #[test]
    fn the_helper_gives_up_on_a_text_with_few_functions() {
        let ran = crate::l1::run(crate::l1::WORKER, || {
            let functions = "x = function(a){ return a + b };\n".repeat(8_000);
            let (read, all) = read_blocks(&functions);
            assert_eq!(read, all - 1);
            for other in ["m(a){ return a + b }\n", "[1, 2, 3], ", "/* function */ "] {
                let (read, all) = read_blocks(&other.repeat(20_000));
                assert!(all > 2 * TRIAL, "{all}");
                assert_eq!(read, TRIAL, "{other}");
            }
        });
        assert!(ran.is_ok());
    }

    /// A6: a comment full of functions.
    #[test]
    fn the_results_of_a_helper_have_a_limit() {
        let ran = crate::l1::run(crate::l1::WORKER, || {
            let one = "function(){}\n";
            let shared = Shared::new(&one.repeat(KEPT / size_of::<Far>()).as_str().into(), BLOCK);
            help(&shared);
            let read = shared.blocks.iter().filter_map(OnceLock::get);
            let kept: usize = read.map(Block::bytes).sum();
            assert!((KEPT..KEPT + (1 << 20)).contains(&kept), "{kept}");
            assert!(shared.blocks[1].get().is_none());
        });
        assert!(ran.is_ok());
    }

    /// A8: the bytes that the search for one start reads.
    #[test]
    fn the_start_of_a_function_is_near() {
        let open = |text: &str| Head::next(text.as_bytes(), 0, text.len()).map(|h| h.open);
        // (white space can stand before the name and behind it)
        for (gap, found) in [(REACH - 1, true), (2 * REACH + 1, false)] {
            for text in [
                format!("x = function{}(a){{}}", " ".repeat(gap)),
                format!("x = function f{}(a){{}}", "o".repeat(gap - 1)),
            ] {
                let at = found.then(|| text.find('(').expect("a list") as u32);
                assert_eq!(open(&text), at, "{gap}");
            }
        }
        // With no byte before it in reach, it counts as the start of a statement: a guess, as the others.
        let far = format!("x ={}function f(a){{}}", " ".repeat(REACH + 1));
        let head = Head::next(far.as_bytes(), 0, far.len()).expect("a function");
        assert!(head.own.is_none());
        let near = far.replacen("  ", "", 1);
        let head = Head::next(near.as_bytes(), 0, near.len()).expect("a function");
        assert!(head.own.is_some());
    }
}
