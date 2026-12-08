// Route OXC-SITES-LINT-GAPS-2, form B2-2 (d): an item macro of another crate whose call has no
// `fn` token. Its expansion can still write a fn body (here, think of `recurse_on!` as a macro
// that writes `fn parse_x(&mut self) { self.parse_x() }` from the name in the call), and the
// graph cannot see it. So such a call stops the run (exit 2), unless the macro is on the named
// list FOREIGN_ITEM_MACROS of the lint with the reason that it writes no fn body from the call:
// the 2 calls of the listed macros before it (the forms of oxc_parser context.rs, lexer/kind.rs
// and modifiers.rs) pass, so the finding names only `recurse_on!`.

bitflags! {
    pub struct Context: u16 {
        const In = 1 << 0;
        const Yield = 1 << 1;
    }
}

fieldless_enum! {
    pub enum Kind {
        Eof,
        Ident,
    }
}

other_crate::recurse_on! { ParserImpl, parse_x }

pub struct ParserImpl<C> {
    config: C,
}

impl<C> ParserImpl<C> {
    fn set_pure_on_call_or_new_expr() {}

    fn jsx_member_expression_eq() {}
}
