//! What the inline caches of a function say in this isolate: its ShapeIds, the places of its fields, and the
//! cells that its accesses and calls name (T2, H43; `ep9_opt` calls them the live ids). The facts of
//! [`function_snapshot`](super::function_snapshot) are the same entries by content; a row here names a case
//! there by its index.
//!
//! ```text
//! IC entry ──case()──> PropertyCase ──the index in the fact──┐
//!     │                                                       ├──> LiveRow ──> a check of the ShapeId, a load
//!     └──the handler: the place, the holder, the cells────────┘
//!
//! Call slot (a FunctionInfo) + the instruction that made the callee ──> the function cell ──> a body
//! ```
//!
//! | Rule | Text |
//! |---|---|
//! | V1 | A slot has rows only if each key of its entry gives one. A site with one more shape stays generic: a check for the others would fail for that shape in each run |
//! | V2 | The addresses are good until the next GC. A hook of the tier manager is no GC point, so it reads the rows, compiles and calls [`TierCx::keep_cells`] in one hook call. The roots keep the shapes and the cells from then on: a ShapeId is an address, and a dead shape gives it to the next one |
//! | V3 | The function cell of a call is a guess: the IC has the FunctionInfo only. It comes from the value that the binding, the field or the frame has now, and it is taken only if it is a function of that FunctionInfo in the realm of the caller (rule V5). The code compares the callee with the cell in each run |
//! | V4 | Nothing here runs JS, allocates on the heap or changes a cell |
//! | V5 | The realm of a function is that of its closure, not the one that runs: a sample at a call comes in the realm of the caller. A body in the text of its caller runs in the realm of the caller, so only a function of the same realm has a row. With no closure, and more than 1 realm in the isolate, no function has one |

use ep9_bytecode::{FeedbackSlotKind, Instruction, Opcode, OperandKind, Register};
use ep9_facts::{Access, FactSnapshot, IcState, PropertyCase, PropertyFacts, SlotFacts};

use super::{Exporter, chain_depth, hc, key_index, native_address};
use crate::builtins;
use crate::error::FrameRef;
use crate::feedback;
use crate::frame::{HOLE, UNDEFINED, int32_bits, int32_of};
use crate::function_info::BUILTIN_ID;
use crate::ic::{self, hk, smi};
use crate::kinds::{self as kind, is_cell_bits};
use crate::object::{self, cell, rd, rd_i32};
use crate::runtime::{Root, Runtime, val};
use crate::shape;
use crate::tier::{FunctionRef, TierCx};
use crate::unit::FunctionInfo;
use crate::validity;

/// The rows of one function.
#[derive(Debug, Default)]
pub struct LiveRows<'t> {
    /// The cases of its named accesses, sorted by slot.
    pub cases: Vec<LiveRow<'t>>,
    /// Its call sites with one callee, sorted by slot.
    pub calls: Vec<LiveTarget<'t>>,
    /// Its `Construct` sites with one constructor, sorted by slot.
    pub news: Vec<LiveNew<'t>>,
    /// The functions in the fields of the prototypes that `cases` names. `slot` is the cell index of the holder.
    pub methods: Vec<(u64, LiveTarget<'t>)>,
    /// The ShapeId of the result objects of the builtin iterators, if one of `calls` is [`ARRAY_NEXT`].
    pub iter_result: Option<u32>,
}

/// The function `next` of the iterators of an Array, as a [`TargetIs`]: the table has more than one `next`.
pub const ARRAY_NEXT: TargetIs<'static> = TargetIs::Builtin("vm", "%ArrayIteratorPrototype%.next");

/// One shape at one named access.
#[derive(Clone, Copy, Debug)]
pub struct LiveRow<'t> {
    /// The feedback slot.
    pub slot: u32,
    /// The index of the case in the fact; 0 for a global.
    pub case: u32,
    /// The ShapeId of the receiver; 0 for a string.
    pub shape_id: u32,
    /// The place as a field handler (an int32 Value). At a store its kind says what the field takes. 0: no place.
    pub handler: u64,
    /// What the access does.
    pub access: LiveAccess<'t>,
}

/// What a [`LiveRow`] does. A cell is an index of [`LiveCells`].
#[derive(Clone, Copy, Debug)]
pub enum LiveAccess<'t> {
    /// A field of the receiver.
    Own,
    /// A field of `holder`, while the cell `valid` says so.
    Proto { holder: u32, valid: u32 },
    /// No object has the property, while the cell `valid` says so.
    Missing { valid: u32 },
    /// A new field: the receiver gets the shape `to`.
    Add { to: u32, valid: Option<u32> },
    /// A getter or a setter of `holder`: the field has the cell `pair`, whose function is `function`, a cell
    /// of `body`.
    Accessor {
        holder: u32,
        valid: u32,
        pair: u32,
        function: u32,
        body: FunctionRef<'t>,
    },
    /// The length of a string.
    StringLength,
    /// A field of `holder`, a prototype of a string, while the cell `valid` says so.
    OfString { holder: u32, valid: u32 },
    /// A binding of the lexical record.
    Lexical,
    /// A property of the global object, while the lexical record has the shape `lexical`.
    Global { lexical: u32 },
}

/// The function of a call.
#[derive(Clone, Copy, Debug)]
pub struct LiveTarget<'t> {
    /// The feedback slot.
    pub slot: u32,
    /// The function: an index of [`LiveCells`].
    pub callee: u32,
    /// What it is.
    pub is: TargetIs<'t>,
}

/// The constructor of a `Construct` site, a function of a unit, and its objects before their first store.
#[derive(Clone, Copy, Debug)]
pub struct LiveNew<'t> {
    /// The feedback slot.
    pub slot: u32,
    /// The function: an index of [`LiveCells`].
    pub callee: u32,
    /// The same.
    pub body: FunctionRef<'t>,
    /// The ShapeId of a new object.
    pub first: u32,
    /// The fields inside it.
    pub capacity: u16,
    /// The `prototype` of the constructor, if that can change: an index of [`LiveCells`]. The constructor has it at
    /// `layout::FUNCTION_PROTOTYPE`.
    pub prototype: Option<u32>,
    /// The field initializer of a class: an index of [`LiveCells`], and the function.
    pub initializer: Option<(u32, FunctionRef<'t>)>,
}

/// What a [`LiveTarget`] is.
#[derive(Clone, Copy, Debug)]
pub enum TargetIs<'t> {
    /// A builtin: the name of its module and its own.
    Builtin(&'static str, &'static str),
    /// A function of a unit.
    Function(FunctionRef<'t>),
}

/// The cells and the shapes that the rows of one code name (rule V2).
#[derive(Debug, Default)]
pub struct LiveCells {
    cells: Vec<u64>,
    shapes: Vec<u64>,
}

impl LiveCells {
    /// The cells, by the index that the rows have.
    pub fn cells(&self) -> &[u64] {
        &self.cells
    }

    /// The index of the cell `c`.
    fn add(&mut self, c: u64) -> u32 {
        let i = self.cells.iter().position(|&x| x == c);
        i.unwrap_or_else(|| {
            self.cells.push(c);
            self.cells.len() - 1
        }) as u32
    }

    /// The ShapeId of the shape `s`.
    fn shape(&mut self, rt: &Runtime, s: u64) -> u32 {
        if !self.shapes.contains(&s) {
            self.shapes.push(s);
        }
        rt.heap.shape_id_of(cell(s)).get()
    }
}

/// The strong roots of the cells of one code (rule V2). [`TierCx::drop_cells`] ends them; they end with the
/// isolate too.
#[derive(Debug, Default)]
#[must_use]
pub struct CellRoots(Vec<u32>);

impl TierCx<'_> {
    /// The rows of `f` beside its `facts` ([`TierCx::facts`]). `closure`: a cell of `cells` that is a function
    /// cell of `f`, if one is known.
    pub fn live_rows<'t>(
        &self,
        f: FunctionRef<'t>,
        closure: Option<u32>,
        facts: &FactSnapshot,
        cells: &mut LiveCells,
    ) -> LiveRows<'t> {
        let (rt, fi) = (self.runtime(), f.info());
        let Some(v) = feedback::vector(fi) else {
            return LiveRows::default();
        };
        let mut look = Look {
            rt,
            fi,
            v,
            insns: f.instructions().collect(),
            context: None,
            realm: None,
            frame: None,
            ex: Exporter::new(rt),
        };
        look.ex.local = true;
        look.place(
            self,
            closure.and_then(|i| cells.cells.get(i as usize).copied()),
        );
        look.rows(f.slot_kinds(), facts, cells)
    }

    /// Strong roots for the cells and the shapes of `cells` (rule V2), before the hook returns.
    pub fn keep_cells(&mut self, cells: &LiveCells) -> CellRoots {
        let all = cells.cells.iter().chain(&cells.shapes);
        let rt = self.runtime();
        let root = |&c: &u64| rt.host_roots.add(&rt.heap, c);
        CellRoots(all.map(root).collect())
    }

    /// Ends the roots `r`: no code that names their cells is mapped any more.
    pub fn drop_cells(&mut self, r: CellRoots) {
        for i in r.0 {
            self.runtime().host_roots.remove(i);
        }
    }
}

/// How far a guess of a callee goes back (rule V3).
const FAR: usize = 64;
/// The most accesses behind each other in it.
const DEEP: u32 = 3;
/// The most contexts that a function pushed itself.
const PUSHED: u32 = 3;

/// The rows of one function in the making.
struct Look<'a, 't> {
    rt: &'a Runtime,
    fi: &'t FunctionInfo,
    v: u64,
    insns: Vec<Instruction<'t>>,
    /// The context that the function was made in.
    context: Option<u64>,
    /// Its realm (rule V5).
    realm: Option<u64>,
    /// A live frame of the function.
    frame: Option<*mut u64>,
    ex: Exporter<'a>,
}

impl<'t> Look<'_, 't> {
    /// Finds a closure of the function: the one that the caller knows, the one of a frame, or the callee of the
    /// call that asks.
    fn place(&mut self, cx: &TierCx<'_>, closure: Option<u64>) {
        let fits = |f: u64| {
            is_cell_bits(f)
                && kind::is_function(f)
                && core::ptr::eq(object::function_info(f), self.fi)
        };
        let mut found = closure.filter(|&f| fits(f));
        let top = self.rt.stack().fp();
        if found.is_none() && !top.is_null() && top.addr() == cx.frame() {
            if core::ptr::eq(FrameRef(top).info(), self.fi) {
                self.frame = Some(top);
                found = Some(FrameRef(top).callee()).filter(|&f| fits(f));
            } else {
                found = called(top, cx.offset()).filter(|&f| fits(f));
            }
        }
        self.context = found.map(object::function_context);
        self.realm = match found {
            Some(f) => Some(object::function_realm(f)),
            None if self.rt.look.has_realms() => None,
            None => Some(self.rt.root(Root::Realm)),
        };
    }

    fn rows(
        mut self,
        kinds: &[FeedbackSlotKind],
        facts: &FactSnapshot,
        cells: &mut LiveCells,
    ) -> LiveRows<'t> {
        use FeedbackSlotKind as K;
        let mut out = LiveRows::default();
        let id = self.fi.function_id;
        for (i, k) in kinds.iter().enumerate() {
            let i = i as u32;
            let Some(fact) = facts.get(id, i) else {
                continue;
            };
            let from = out.cases.len();
            let whole = match (k, fact) {
                (K::LoadNamed, SlotFacts::LoadNamed(f)) => {
                    self.property(i, f, true, cells, &mut out.cases)
                }
                (K::StoreNamed, SlotFacts::StoreNamed(f)) => {
                    self.property(i, f, true, cells, &mut out.cases)
                }
                (K::DefineNamedOwn, SlotFacts::DefineNamedOwn(f)) => {
                    self.property(i, f, false, cells, &mut out.cases)
                }
                (K::LoadGlobal | K::LoadGlobalInsideTypeof | K::StoreGlobal, _) => {
                    let row = self.global(i, cells);
                    out.cases.extend(row);
                    row
                }
                _ => continue,
            };
            // Rule V1.
            if whole.is_none() {
                out.cases.truncate(from);
            }
        }
        for row in &out.cases {
            let LiveAccess::Proto { holder, .. } = row.access else {
                continue;
            };
            if out
                .methods
                .iter()
                .any(|m| m.1.slot == holder && m.0 == row.handler)
            {
                continue;
            }
            let f = ic::read_field(cells.cells[holder as usize], int32_of(row.handler));
            if let Some((callee, is)) = f.and_then(|f| self.target(f, cells)) {
                let slot = holder;
                out.methods
                    .push((row.handler, LiveTarget { slot, callee, is }));
            }
        }
        out.methods.sort_by_key(|m| m.1.slot);
        for (i, k) in kinds.iter().enumerate() {
            let i = i as u32;
            if let (K::Call, Some(SlotFacts::Call(f))) = (k, facts.get(id, i))
                && f.callees.state == IcState::Monomorphic
            {
                let slot = i;
                let at = self.call_at(i);
                if at.is_some_and(|at| self.insns[at].opcode == Opcode::Construct) {
                    out.news.extend(self.constructor(i, cells));
                } else if let Some((callee, is)) = self.callee(i, cells) {
                    out.calls.push(LiveTarget { slot, callee, is });
                    if let (TargetIs::Builtin(_, name), TargetIs::Builtin(_, next)) =
                        (is, ARRAY_NEXT)
                        && name == next
                    {
                        let shape = shape::made_iter_result_shape(self.rt);
                        out.iter_result = shape.map(|s| cells.shape(self.rt, s));
                    }
                }
            }
        }
        out
    }

    /// The constructor of the `Construct` at the slot `i`: the key of its slot.
    fn constructor(&self, i: u32, cells: &mut LiveCells) -> Option<LiveNew<'t>> {
        let rt = self.rt;
        let f = feedback::key(self.v, i);
        // Rule V5.
        let realm = self.realm?;
        let info = js_function(realm, f)?;
        let first = crate::construct_ic::first_object(rt, f)?;
        let initializer = match first.initializer {
            Some(i) => Some((i, js_function(realm, i)?)),
            None => None,
        };
        Some(LiveNew {
            slot: i,
            callee: cells.add(f),
            body: FunctionRef::of(info),
            first: cells.shape(rt, first.shape),
            capacity: first.capacity,
            prototype: first.prototype.map(|p| cells.add(p)),
            initializer: initializer.map(|(i, info)| (cells.add(i), FunctionRef::of(info))),
        })
    }

    /// The rows of the named access at slot `i`; `None`: a key has none.
    fn property(
        &mut self,
        i: u32,
        facts: &PropertyFacts,
        check_chain: bool,
        cells: &mut LiveCells,
        out: &mut Vec<LiveRow<'t>>,
    ) -> Option<LiveRow<'t>> {
        let (_, keys) = self.ex.entry(self.v, i);
        let mut last = None;
        for &k in &keys {
            let raw = ic::find_raw(self.v, i, k)?;
            // The function of the field is read below, from the field itself.
            let case = self.ex.case(&[], k, ic::find(self.v, i, k)?, check_chain)?;
            let access = case.access.with_no_function();
            let same = |c: &PropertyCase| {
                c.receiver == case.receiver && c.access.with_no_function() == access
            };
            let case = facts.cases.iter().position(same)? as u32;
            let (handler, access) = self.access(k, raw, cells)?;
            let string = k == ic::KEY_STRING;
            let row = LiveRow {
                slot: i,
                case,
                shape_id: if string { 0 } else { cells.shape(self.rt, k) },
                handler,
                access,
            };
            out.push(row);
            last = Some(row);
        }
        last
    }

    /// The place and the kind of the case with the shape `k` and the handler `raw`, which
    /// [`Exporter::case`] took: its cells are there, and valid where the kind asks for that.
    fn access(&mut self, k: u64, raw: u64, cells: &mut LiveCells) -> Option<(u64, LiveAccess<'t>)> {
        if val(raw).is_int32() {
            let kind = int32_of(raw) & smi::KIND_MASK;
            if kind == smi::STRING_LENGTH {
                return Some((0, LiveAccess::StringLength));
            }
            let field = matches!(kind, smi::FIELD_IN_OBJECT | smi::FIELD_OUT_OF_LINE)
                || smi::is_checked(kind);
            return field.then_some((raw, LiveAccess::Own));
        }
        let c = cell(raw);
        let (valid, r, location) = (rd(c, hc::CELL), rd(c, hc::REF), rd_i32(c, hc::LOCATION));
        let place = int32_bits(location);
        Some(match rd_i32(c, hc::KIND) {
            hk::PROTO_LOAD if k == ic::KEY_STRING => (
                place,
                LiveAccess::OfString {
                    holder: cells.add(r),
                    valid: cells.add(valid),
                },
            ),
            _ if k == ic::KEY_STRING => return None,
            hk::PROTO_LOAD => (
                place,
                LiveAccess::Proto {
                    holder: cells.add(r),
                    valid: cells.add(valid),
                },
            ),
            hk::MISSING => (
                0,
                LiveAccess::Missing {
                    valid: cells.add(valid),
                },
            ),
            hk::ADD => {
                // The kind of the new field: T0 asks the shape at each hit.
                let field = key_index(r, location)?;
                let rep = shape::details_at(r, usize::from(field)).rep();
                let place = smi::checked(location, rep)?;
                debug_assert_eq!(usize::from(field), shape::count(k));
                let to = cells.shape(self.rt, r);
                let valid = is_cell_bits(valid).then(|| cells.add(valid));
                (int32_bits(place), LiveAccess::Add { to, valid })
            }
            kind @ (hk::GETTER | hk::SETTER) => {
                let pair = ic::holder_pair(c)?;
                let f = match kind {
                    hk::GETTER => crate::accessor::getter(pair),
                    _ => crate::accessor::setter(pair),
                };
                let access = LiveAccess::Accessor {
                    holder: cells.add(r),
                    valid: cells.add(valid),
                    pair: cells.add(pair),
                    function: cells.add(f),
                    body: FunctionRef::of(js_function(self.realm?, f)?),
                };
                (place, access)
            }
            _ => return None,
        })
    }

    /// The lexical record and the global object of the function's realm.
    fn globals(&self) -> Option<[u64; 2]> {
        use object::realmf::{GLOBAL_LEXICAL, GLOBAL_OBJECT};
        let realm = self.realm?;
        Some([GLOBAL_LEXICAL, GLOBAL_OBJECT].map(|at| object::record_get(realm, at)))
    }

    /// The row of the global access at slot `i`: the case of the shapes that the 2 objects have now. Each new
    /// global gives the global object another shape, so an entry has older cases too.
    fn global(&mut self, i: u32, cells: &mut LiveCells) -> Option<LiveRow<'t>> {
        let [lexical, object] = self.globals()?;
        let now = [lexical, object].map(|o| kind::is_object(o).then(|| shape::shape_of(o)));
        let (_, keys) = self.ex.entry(self.v, i);
        let k = *keys.iter().find(|&&k| now.contains(&Some(k)))?;
        let h = ic::find_raw(self.v, i, k)?;
        let (handler, access) = if val(h).is_int32() {
            let kind = int32_of(h) & smi::KIND_MASK;
            let field = matches!(kind, smi::FIELD_IN_OBJECT | smi::FIELD_OUT_OF_LINE);
            field.then_some((h, LiveAccess::Lexical))?
        } else {
            let c = cell(h);
            let lexical = rd(c, hc::REF);
            if rd_i32(c, hc::KIND) != hk::GLOBAL || Some(lexical) != now[0] {
                return None;
            }
            let lexical = cells.shape(self.rt, lexical);
            (
                int32_bits(rd_i32(c, hc::LOCATION)),
                LiveAccess::Global { lexical },
            )
        };
        Some(LiveRow {
            slot: i,
            case: 0,
            shape_id: cells.shape(self.rt, k),
            handler,
            access,
        })
    }

    /// The function cell `f` as a target, if it is one of this realm that has a name.
    fn target(&mut self, f: u64, cells: &mut LiveCells) -> Option<(u32, TargetIs<'t>)> {
        let realm = self.realm?;
        if let Some(info) = js_function(realm, f) {
            let is = TargetIs::Function(FunctionRef::of(info));
            return Some((cells.add(f), is));
        }
        if !is_cell_bits(f) || !kind::is_function(f) {
            return None;
        }
        let addr = core::ptr::from_ref(object::function_info(f)).addr();
        let (id, is) = self.builtin(addr)?;
        // Another function object of the same builtin is no target of ours.
        (self.intrinsic(id) == Some(f)).then(|| (cells.add(f), is))
    }

    /// The function object of the builtin `id` in the function's realm. While another realm runs, nobody knows it.
    fn intrinsic(&self, id: builtins::BuiltinId) -> Option<u64> {
        let here = self.realm == Some(self.rt.root(Root::Realm));
        here.then(|| builtins::existing_function(self.rt, id))?
    }

    /// The builtin whose FunctionInfo is at `addr`.
    fn builtin(&mut self, addr: usize) -> Option<(builtins::BuiltinId, TargetIs<'t>)> {
        let Some(ep9_facts::FunctionRef::Builtin(bits)) = self.ex.builtin_infos().get(&addr) else {
            return None;
        };
        let bits = *bits;
        let tables = core::iter::once(&crate::natives::VM_TABLE).chain(self.rt.builtins.table());
        for m in tables.flat_map(|t| t.modules.iter()) {
            for (d, def) in m.defs.iter().enumerate() {
                let id = m.id(d as u16);
                if id.bits() == bits {
                    let next = builtins::BuiltinId::new(
                        crate::natives::VM_BLOCK,
                        crate::natives::vm::ITERATOR_NEXT,
                    );
                    if bits == next.bits() {
                        return Some((id, ARRAY_NEXT));
                    }
                    return Some((id, TargetIs::Builtin(m.name, def.name)));
                }
            }
        }
        None
    }

    /// The callee of the call site at slot `i` (rule V3).
    fn callee(&mut self, i: u32, cells: &mut LiveCells) -> Option<(u32, TargetIs<'t>)> {
        let key = feedback::key(self.v, i);
        if key == UNDEFINED || key == HOLE || is_cell_bits(key) {
            return None;
        }
        let addr = native_address(key)?;
        if let Some((id, _)) = self.builtin(addr) {
            let f = self.intrinsic(id)?;
            return self.target(f, cells);
        }
        let want = |f: u64| {
            is_cell_bits(f)
                && kind::is_function(f)
                && core::ptr::from_ref(object::function_info(f)).addr() == addr
        };
        let at = self.call_at(i)?;
        let f = self.value(self.insns[at].register(0), at, DEEP, &want)?;
        self.target(f, cells)
    }

    /// The call at the slot `i`: its callee is in operand 0.
    fn call_at(&self, i: u32) -> Option<usize> {
        self.insns.iter().position(|x| {
            let slot = (0..x.operand_count()).find(|&j| x.operand_kind(j) == OperandKind::Slot);
            slot.is_some_and(|j| x.unsigned(j) == i) && x.operand_kind(0) == OperandKind::Reg
        })
    }

    /// A value that the register `r` can have at the instruction `at`, and that is a `want`: what the last
    /// instruction before it that writes the register loads, as the heap is now, or what the live frame has.
    fn value(&self, r: Register, at: usize, deep: u32, want: &dyn Fn(u64) -> bool) -> Option<u64> {
        let from = at.saturating_sub(FAR);
        let made = (from..at).rev().find(|&i| {
            let x = &self.insns[i];
            (0..x.operand_count())
                .any(|j| x.operand_kind(j) == OperandKind::RegOut && x.register(j) == r)
        });
        let found = made.and_then(|i| match self.insns[i].opcode {
            Opcode::Star => self.loaded(i.checked_sub(1)?, deep, want),
            Opcode::Mov => self.value(self.insns[i].register(0), i, deep, want),
            _ => self.loaded(i, deep, want),
        });
        found.or_else(|| {
            // SAFETY: the frame is one of the function that the register is of.
            let v = unsafe { frame_value(self.frame?, r) };
            Some(v).filter(|&v| want(v))
        })
    }

    /// The same for what the instruction `i` puts into the accumulator.
    fn loaded(&self, i: usize, deep: u32, want: &dyn Fn(u64) -> bool) -> Option<u64> {
        use Opcode as O;
        let x = &self.insns[i];
        let deep = deep.checked_sub(1)?;
        match x.opcode {
            O::Ldar => self.value(x.register(0), i, deep, want),
            O::LdaGlobal => {
                let (IcState::Monomorphic, keys) = self.ex.entry(self.v, x.unsigned(1)) else {
                    return None;
                };
                let h = ic::find(self.v, x.unsigned(1), *keys.first()?)?;
                let v = if val(h).is_int32() {
                    ic::read_field(self.globals()?[0], int32_of(h))
                } else {
                    let c = cell(h);
                    let global = rd_i32(c, hc::KIND) == hk::GLOBAL;
                    let object = self.globals()?[1];
                    global.then(|| ic::read_field(object, rd_i32(c, hc::LOCATION)))?
                };
                v.filter(|&v| want(v))
            }
            O::LdaContextSlot | O::LdaImmutableContextSlot | O::LdaContextSlotStar => {
                self.context_value(x.unsigned(1), x.unsigned(2), want)
            }
            O::LdaCurrentContextSlot
            | O::LdaImmutableCurrentContextSlot
            | O::LdaCurrentContextSlotStar => self.context_value(x.unsigned(0), 0, want),
            O::LdaModuleVariable => {
                let m = crate::module::module_of_context(self.context?, 0)?;
                crate::module::cell_get(m, x.operand(0) as i32).filter(|&v| want(v))
            }
            O::GetNamedProperty | O::GetNamedPropertyStar => {
                let (_, keys) = self.ex.entry(self.v, x.unsigned(2));
                keys.into_iter().find_map(|k| {
                    if k == ic::KEY_STRING || !is_cell_bits(k) || !shape::is_shape(k) {
                        return None;
                    }
                    let h = ic::find(self.v, x.unsigned(2), k)?;
                    let v = if val(h).is_int32() {
                        let is = |o: u64| kind::is_object(o) && shape::shape_of(o) == k;
                        let o = self.value(x.register(0), i, deep, &is)?;
                        ic::read_field(o, int32_of(h))
                    } else {
                        let c = cell(h);
                        let holder = rd(c, hc::REF);
                        let there = rd_i32(c, hc::KIND) == hk::PROTO_LOAD
                            && validity::is_valid(rd(c, hc::CELL))
                            && holder != UNDEFINED;
                        there.then(|| ic::read_field(holder, rd_i32(c, hc::LOCATION)))?
                    };
                    v.filter(|&v| want(v))
                })
            }
            _ => None,
        }
    }

    /// Slot `slot` of the context `depth` hops out. The function can have pushed contexts of its own, so the
    /// ones that are nearer to the context that it was made in count too.
    fn context_value(&self, slot: u32, depth: u32, want: &dyn Fn(u64) -> bool) -> Option<u64> {
        let from = depth.saturating_sub(PUSHED);
        (from..=depth).rev().find_map(|d| {
            let mut c = self.context?;
            for _ in 0..d {
                if !is_cell_bits(c) || !kind::is_context(c) {
                    return None;
                }
                c = object::context_previous(c);
            }
            let there = is_cell_bits(c) && kind::is_context(c);
            let v = there.then(|| object::context_get(c, slot))?;
            v.filter(|&v| want(v))
        })
    }
}

/// The number of the function `f` of a builtin table, of any realm.
fn builtin_function(f: u64) -> Option<u16> {
    let function = is_cell_bits(f) && kind::is_function(f);
    let id = function.then(|| object::function_info(f).function_id)?;
    let low = id & !BUILTIN_ID;
    (id & BUILTIN_ID != 0).then(|| u16::try_from(low).ok())?
}

/// The FunctionInfo of the cell `f`, if it is a function of a unit in the realm `realm`.
fn js_function<'t>(realm: u64, f: u64) -> Option<&'t FunctionInfo> {
    if !is_cell_bits(f) || !kind::is_function(f) || object::function_realm(f) != realm {
        return None;
    }
    let info: &'t FunctionInfo = object::function_info(f);
    let named = has_code(info) && info.function_id != 0;
    (named && info.loaded_unit().is_some_and(|u| !u.is_fragment())).then_some(info)
}

/// True if `info` has its bytecode: no stub, no host function, and no function that waits for its first call.
fn has_code(info: &FunctionInfo) -> bool {
    info.host.is_none() && info.is_bytecode() && !info.code.is_null()
}

/// The value of the register `r` in the live frame `fp`.
///
/// # Safety
/// `r` is a register operand of the function of the frame.
unsafe fn frame_value(fp: *mut u64, r: Register) -> u64 {
    let at = r.to_operand() as isize;
    let at = if at < 0 {
        at - crate::frame::HEADER as isize
    } else {
        at
    };
    // SAFETY: a register operand of verified code names a slot of a live frame of its function.
    unsafe { *fp.offset(at) }
}

/// The callee of the call at the offset `offset` of the live frame `fp`, if there is a call.
fn called(fp: *mut u64, offset: u32) -> Option<u64> {
    let info = FrameRef(fp).info();
    if !has_code(info) {
        return None;
    }
    let x = ep9_bytecode::decode_at(FunctionRef::of(info).bytecode(), offset).ok()?;
    let slot = (0..x.operand_count()).find(|&j| x.operand_kind(j) == OperandKind::Slot)?;
    let call = slot > 0 && x.operand_kind(0) == OperandKind::Reg;
    // SAFETY: the instruction is one of the function of the frame.
    call.then(|| unsafe { frame_value(fp, x.register(0)) })
}

/// A closure of `callee` that the call site at the slot `slot` of the function `site` can call: the guess of
/// rule V3 for a site whose cache has no function. `made`: a closure of `site`, if one is known; `frame`: a live
/// frame of it.
pub(crate) fn closure_at(
    rt: &Runtime,
    site: &FunctionInfo,
    made: Option<u64>,
    frame: Option<*mut u64>,
    slot: u32,
    callee: &FunctionInfo,
) -> Option<u64> {
    let v = feedback::vector(site)?;
    if !has_code(site) {
        return None;
    }
    let made = made.filter(|&f| crate::unit_links::is_closure(rt, f, site));
    let look = Look {
        rt,
        fi: site,
        v,
        insns: FunctionRef::of(site).instructions().collect(),
        context: made.map(object::function_context),
        // `is_closure` takes functions of the realm that runs only.
        realm: Some(rt.root(Root::Realm)),
        frame,
        ex: Exporter::new(rt),
    };
    let want = |f: u64| crate::unit_links::is_closure(rt, f, callee);
    let at = look.call_at(slot)?;
    look.value(look.insns[at].register(0), at, DEEP, &want)
}

impl Exporter<'_> {
    /// The access of a GETTER, SETTER or PROTO_DICT_LOAD handler `c` of the shape `k`. A getter of a builtin
    /// table on the chain has its number. For any other function the records of a unit say that the generic
    /// path ran (the module docs); those for a compile name the function of a unit that a holder on the
    /// chain has.
    pub(super) fn accessor(&mut self, k: u64, c: ep9_heap::CellPtr) -> Access {
        self.accessor_of(k, c).unwrap_or(Access::Generic)
    }

    fn accessor_of(&mut self, k: u64, c: ep9_heap::CellPtr) -> Option<Access> {
        let kind = rd_i32(c, hc::KIND);
        if !matches!(kind, hk::GETTER | hk::SETTER) {
            return None;
        }
        let pair = ic::holder_pair(c)?;
        let depth = chain_depth(shape::proto(k), Some(rd(c, hc::REF)))?;
        let f = match kind {
            hk::GETTER => crate::accessor::getter(pair),
            _ => crate::accessor::setter(pair),
        };
        if kind == hk::GETTER
            && depth > 0
            && let Some(id) = builtin_function(f)
        {
            let getter = ep9_facts::FunctionRef::Builtin(id);
            return Some(Access::Getter { depth, getter });
        }
        if !self.local {
            return None;
        }
        let info = js_function(self.rt.root(Root::Realm), f)?;
        let unit = info.loaded_unit()?;
        let function = ep9_facts::FunctionRef::Js {
            unit: self.unit_hash(unit),
            function: info.function_id,
        };
        Some(match kind {
            hk::GETTER => Access::Getter {
                depth,
                getter: function,
            },
            _ => Access::Setter {
                depth,
                setter: function,
            },
        })
    }
}
