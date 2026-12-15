// Codex review r1 #1 of DEPS-BUMP-3: a `use` or a `mod` in a block binds the first segment of a
// module path. Rust resolves the path through that binding, not through the module of the same
// name that the path names from the module of the use, so the call goes to the fn that calls
// back. Each name below is a free fn of 2 modules (2 nodes).
mod a {
    pub fn go(n: u32) -> u32 {
        n
    }
}
mod b {
    pub fn go(n: u32) -> u32 {
        super::up(n)
    }
    pub fn run(n: u32) -> u32 {
        crate::t::up2(n)
    }
}
mod d {
    pub fn walk(n: u32) -> u32 {
        n
    }
}

// 1. A block `use .. as`: `a::go` is `b::go`, not the `go` of the module `a`.
pub fn up(n: u32) -> u32 {
    use b as a;
    a::go(n)
}

// 2. A block `use` with no rename: `b::run` is `crate::b::run`, not the child module `t::b`.
pub mod t {
    mod b {
        pub fn run(n: u32) -> u32 {
            n
        }
    }
    pub fn up2(n: u32) -> u32 {
        use crate::b;
        b::run(n)
    }
}

// 3. A `mod` in a block: `d::walk` is the `walk` of the block mod, not the `walk` of `crate::d`.
pub fn up3(n: u32) -> u32 {
    mod d {
        pub fn walk(n: u32) -> u32 {
            crate::up3(n)
        }
    }
    d::walk(n)
}

struct ParserImpl<C> {
    config: C,
}

impl<C> ParserImpl<C> {
    fn set_pure_on_call_or_new_expr(&mut self) {}
    fn jsx_member_expression_eq() {}
}
