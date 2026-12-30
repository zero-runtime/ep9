//! The class fields of TypeScript with `useDefineForClassFields: false` (the clear header flag
//! `TS_USE_DEFINE_FOR_CLASS_FIELDS`, H03): a field is an assignment, as in the output of tsc 6.0.3
//! with that option. The CLI has no option for it yet, so the programs run through the VM here.

use ep9_bytecode::TsFlags;
use ep9_frontend::{CompileOptions, Goal};
use ep9_vm::{Isolate, IsolateConfig};

const SET: TsFlags = TsFlags {
    use_define_for_class_fields: false,
    ..TsFlags::DEFAULT
};

/// The value of the global `r` after `source`, or the message of its error.
fn result(source: &'static str, flags: TsFlags) -> String {
    let run = move || {
        let options = CompileOptions::default();
        let unit = ep9_frontend::compile_typescript(source, Goal::Script, flags, options)
            .unwrap_or_else(|error| panic!("{source}: {error}"));
        let mut isolate = Isolate::new(IsolateConfig {
            builtins: Some(&ep9_builtins::TABLE),
            ..IsolateConfig::default()
        })
        .expect("an isolate");
        isolate
            .with_cx_checkpoint(|cx| {
                cx.run_script(unit, "fields.ts")?;
                let r = cx.global_binding("r")?.expect("the global r");
                cx.to_rust_string(r)
            })
            .unwrap_or_else(|error| error.message)
    };
    // Debug builds have no tail calls: run on a big stack, as the other tests of the VM do.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(run)
        .expect("a thread")
        .join()
        .expect("no panic")
}

/// (program, with `[[Set]]`, with `[[Define]]`).
const PROGRAMS: &[(&str, &str, &str)] = &[
    // A setter of the base class sees the field; a field with no value is nothing.
    (
        "var log = []; class B { set x(v: number) { log.push(v) } }
         class A extends B { x: number = 1; y: number } var a: any = new A;
         var r = [log, 'x' in a, Object.keys(a)].join('|')",
        "1|true|",
        "|true|x,y",
    ),
    (
        "class B { constructor() { (this as any).x = 5 } } class A extends B { x: number }
         var r = String(new A().x)",
        "5",
        "undefined",
    ),
    // Computed, string and number names; static fields; the value sees the ones in front.
    (
        "var k = 'c'; class A { a = 1; 'b' = this.a + 1; [k] = 3; 4 = 5; static s = 6; static t: 1 }
         var r = JSON.stringify([new A, A.s, 't' in A])",
        "[{\"4\":5,\"a\":1,\"b\":2,\"c\":3},6,false]",
        "[{\"4\":5,\"a\":1,\"b\":2,\"c\":3},6,true]",
    ),
    // A key is computed one time, in the order of the text, also with no value.
    (
        "var log = []; var k = (n: string) => { log.push(n); return n };
         class A { [k('a')] = log.push('v'); [k('b')]: 1; static [k('c')] = 1 } new A; new A;
         var r = log.join()",
        "a,b,c,v,v",
        "a,b,c,v,v",
    ),
    // tsc: the parameter properties come first, then the fields.
    (
        "class A { y = (this as any).x; constructor(public x = 3) {} } var r = JSON.stringify(new A)",
        "{\"x\":3,\"y\":3}",
        "{\"x\":3}",
    ),
    (
        "class B { b = 1 } class A extends B { y = this.b + (this as any).x; #p = this.y * 2;
           constructor(public x: number) { super(); r += this.#p } }
         var r = '', o = JSON.stringify(new A(4)); r += o",
        "10{\"b\":1,\"x\":4,\"y\":5}",
        "NaN{\"b\":1,\"x\":4,\"y\":null}",
    ),
    // String and number names with a parameter property, or with a parameter that has code in it.
    (
        "class A { a = 1; 's-t' = 't/' + (this as any).q; 5 = 2; 1n = 3; 1.5 = 4; ['c'] = 5; [7] = 6;
           constructor(public q: string) {} }
         class B { 's' = 1; 5 = 1; 1n = 2; constructor(q = 1) {} }
         class C { 's' = 1; constructor({ q }: any) {} } class D { 's' = 1; constructor(...q: any[]) {} }
         var r = JSON.stringify([new A('h'), new B, new C({}), new D])",
        "[{\"1\":3,\"5\":2,\"7\":6,\"q\":\"h\",\"a\":1,\"s-t\":\"t/h\",\"1.5\":4,\"c\":5},\
         {\"1\":2,\"5\":1,\"s\":1},{\"s\":1},{\"s\":1}]",
        "[{\"1\":3,\"5\":2,\"7\":6,\"q\":\"h\",\"a\":1,\"s-t\":\"t/undefined\",\"1.5\":4,\"c\":5},\
         {\"1\":2,\"5\":1,\"s\":1},{\"s\":1},{\"s\":1}]",
    ),
    // A computed key: one time at the class, and its value after the parameter properties.
    (
        "var log: any[] = []; var k = (n: string) => { log.push(n); return n };
         class A { a = (this as any).q; [k('k')] = (this as any).q; #p = (this as any).q;
           [Symbol.iterator] = 1; constructor(public q: number) { log.push(this.#p) } }
         var a = new A(4), b = new A(5); var r = [JSON.stringify([a, b]), ...log].join('|')",
        "[{\"q\":4,\"a\":4,\"k\":4},{\"q\":5,\"a\":5,\"k\":5}]|k|4|5",
        "[{\"q\":4},{\"q\":5}]|k||",
    ),
    // `[[Set]]` keeps the value of the key as it is, and each store makes a property key of it, after
    // the value. A native field, and each method, does that one time, at the class.
    (
        "var log = []; var k = (n: string): any => ({ toString() { log.push(n); return n } });
         class A { [k('a')] = log.push('v'); [k('b')]: 1; static [k('c')] = 1; [k('m')]() {} }
         class B extends A { [k('d')] = 1; constructor(public x: any) { super() } }
         new A; log.push('|'); new B(1); var r = log.join()",
        "m,c,v,a,|,v,a,d",
        "a,b,c,m,d,v,|,v",
    ),
    (
        "var k: any = { toString() { throw new Error('no key') } }; class A { [k] = 1 }
         var r; try { new A; r = 'made' } catch (e) { r = (e as Error).message }",
        "no key",
        "Error: no key",
    ),
    // A class with no constructor: the stores stand in one, unless they would mean something else there.
    (
        "class A { a = 1; b = this.a + 1; #p = this.b; c = () => this.#p; 'd-e' = [this.#p] }
         class B extends A { a = 5; e = this.c() } class C { a = new.target; b = this.a }
         class D { a = (() => { class D { a = 2 } return new D().a })(); b = class { a = this } }
         var r = JSON.stringify([new A, new A().c(), new B, new C, new D, new (new D().b)().a !== null,
           A.length, B.length, new B().constructor === B, Object.getOwnPropertyNames(A.prototype)])",
        "[{\"a\":1,\"b\":2,\"d-e\":[2]},2,{\"a\":5,\"b\":2,\"d-e\":[2],\"e\":2},{},{\"a\":2},true,0,0,true,[\"constructor\"]]",
        "[{\"a\":1,\"b\":2,\"d-e\":[2]},2,{\"a\":5,\"b\":2,\"d-e\":[2],\"e\":2},{},{\"a\":2},true,0,0,true,[\"constructor\"]]",
    ),
    // The text of the class and the error of a call stay.
    (
        "class A { a = 1 /* no constructor */ } var r = String(A); try { (A as any)() } catch (e) { r += (e as Error).name }",
        "class A { a = 1 /* no constructor */ }TypeError",
        "class A { a = 1 /* no constructor */ }TypeError",
    ),
    // tsc reads no name in the key of a field with no value.
    (
        "declare const brand: unique symbol; class A { readonly [brand]: true; constructor(public v: string) {} }
         var r = JSON.stringify(new A('a'))",
        "{\"v\":\"a\"}",
        "ReferenceError: brand is not defined",
    ),
    // The base class gives the same object two times: no hidden private name in it.
    (
        "class S { static i: any; constructor() { if (S.i) return S.i; S.i = this } }
         class A extends S { n = 0; constructor(private name: string) { super() } }
         class T { static i: any; constructor() { if (T.i) return T.i; T.i = this } }
         class B extends T { ['n' + 1] = 0; constructor(private name: string) { super() } }
         new A('x'); new B('x'); var r = JSON.stringify([new A('y'), new B('z')])",
        "[{\"name\":\"y\",\"n\":0},{\"name\":\"z\",\"n1\":0}]",
        "[{\"name\":\"y\",\"n\":0},{\"name\":\"z\",\"n1\":0}]",
    ),
    // The private names are there before the first store, the brand of the methods before the
    // parameters. The stores move into the constructor, or stay (the computed key).
    (
        "class A { a = this.f(); #b = 1; f(): any { return [this.#b] } }
         class B { a = this.f(); #b = 1; f(): any { return [this.#b, this.#m()] } #m() { return 2 }
           constructor(public x: any, public y = this.#m()) {} }
         class C { ['a'+''] = this.f(); #b = 1; f(): any { return [this.#b, this.#m()] } #m() { return 2 }
           constructor(public x: any, public y = this.#m()) {} g() { return this.#b } }
         var r = JSON.stringify([new A, new B(3), new C(3), new C(3).g()])",
        "[{\"a\":[null]},{\"x\":3,\"y\":2,\"a\":[null,2]},{\"x\":3,\"y\":2,\"a\":[null,2]},1]",
        "TypeError: Cannot read private member #b from an object whose class did not declare it",
    ),
    // With no public store tsc leaves the private fields alone.
    (
        "class A { #a = 1; #b = this.f(); f() { return this.#a } g() { return this.#b }
           constructor(public x: number) {} } var r = new A(1).g()",
        "1",
        "1",
    ),
    // The names in a value are those of the class, not those of the constructor.
    (
        "var q = 'outer'; class A { a = q; b = () => q; constructor(public x: any, q?: any) {} }
         class B { a = q; constructor(public x: any) { { let q = 1 } } }
         class C { a = q; b = new.target; constructor(public x: any, q?: any) {} }
         var a = new A(1, 2); var r = [a.a, a.b(), new B(1).a, new C(1, 2).a, new C(1).b].join()",
        "outer,outer,outer,outer,",
        "outer,outer,outer,outer,",
    ),
    // `super()` at two places and in an arrow function, with stores that cannot move.
    (
        "class B { b = 1 } class A extends B { ['a' + 1] = [this.b, (this as any).x, this.#p()]; #q = 5;
           #p() { return typeof this.#q }
           constructor(public x: number, how: number) {
             if (how) { const f = () => super(); f() } else super(); this['a1'].push(this.#q) } }
         var r = JSON.stringify([new A(4, 0), new A(3, 1)])",
        "[{\"b\":1,\"x\":4,\"a1\":[1,4,\"undefined\",5]},{\"b\":1,\"x\":3,\"a1\":[1,3,\"undefined\",5]}]",
        "TypeError: Cannot read private member #q from an object whose class did not declare it",
    ),
    // A class in a value, whose own stores moved.
    (
        "class A { a = new (class { z = [this.y]; constructor(public y: any) {} })((this as any).x);
           constructor(public x: number) {} } var r = JSON.stringify(new A(4))",
        "{\"x\":4,\"a\":{\"y\":4,\"z\":[4]}}",
        "{\"x\":4,\"a\":{\"z\":[null]}}",
    ),
    // A stack names no function that the lowering made.
    (
        "class B { set x(v: any) { r = new Error('').stack } } var r: any;
         class A extends B { [`y${1}`] = r = [r, new Error('').stack].join();
           constructor(public x: any) { [super()] } }
         new A(1); r = /[.]init|[.]fields|[.]late/.test(r)",
        "false",
        "false",
    ),
    // `super()` in an expression (tsc reports an error; the order is that of node).
    (
        "class B { b = 1 } class A extends B { y = [this.b, (this as any).x];
           constructor(public x: number) { const me = [super()][0]; this.y.push(+(me === this)) } }
         var r = JSON.stringify(new A(4))",
        "{\"b\":1,\"x\":4,\"y\":[1,4,1]}",
        "{\"b\":1,\"x\":4,\"y\":[1,null,1]}",
    ),
    // `super()` in the parameters, or only in a class in the body (tsc reports an error for both).
    (
        "class B { b = 1 } class A extends B { y = [this.b]; constructor(public x: any = (super(), 5)) { this.y.push(this.x) } }
         class C extends B { constructor(public x: any = (super(), 5)) { if (!x) super() } }
         class D extends B { constructor(public x: any) { return new (class extends B { constructor() { super() } })() as any } }
         var r = JSON.stringify([new A, new C]); try { new D(1) } catch (e) { r += (e as Error).name }",
        "[{\"b\":1,\"x\":5,\"y\":[1,5]},{\"b\":1,\"x\":5}]ReferenceError",
        "[{\"b\":1,\"x\":5,\"y\":[1,5]},{\"b\":1,\"x\":5}]ReferenceError",
    ),
    // Private fields are defined in both modes.
    (
        "class A { #a = 1; static #s = 2; get(o: object) { return #a in o ? this.#a + A.#s : 0 } }
         var r = [new A().get(new A), new A().get({})].join()",
        "3,0",
        "3,0",
    ),
    // A frozen receiver: the assignment throws, in the strict code of a class.
    (
        "class B { constructor() { Object.preventExtensions(this) } } class A extends B { x = 1 }
         var r; try { new A; r = 'no' } catch (e) { r = (e as Error).name }",
        "TypeError",
        "TypeError",
    ),
    (
        "class A { ['__proto__'] = null; f = () => this.g; g = 2 }
         var a: any = new A; var r = [a.f(), Object.getPrototypeOf(a) === null].join()",
        "2,true",
        "2,false",
    ),
    // The names of functions: an assignment to a member gives none.
    (
        "class A { f = () => 1; static g = class {} } var r = [new A().f.name, A.g.name].join()",
        ",",
        "f,g",
    ),
];

/// The early errors of JavaScript are the same with `[[Set]]`, also in a value that moves.
#[test]
fn the_early_errors_stay() {
    let options = CompileOptions::default();
    for constructor in ["", "constructor(public x: 1) {}"] {
        for (value, ok) in [
            ("1", true),
            ("interface", false),
            ("arguments", false),
            ("[() => arguments]", false),
            ("function () { return arguments }", true),
            ("await", true),
            ("yield", false),
            ("super()", false),
            ("super.a", true),
            ("new.target", true),
            ("this.#b", false),
        ] {
            let source = format!("class A extends B {{ a = {value}; {constructor} }}");
            for flags in [SET, TsFlags::DEFAULT] {
                let unit = ep9_frontend::compile_typescript(&source, Goal::Script, flags, options);
                assert_eq!(unit.is_ok(), ok, "{source} {flags:?}");
            }
        }
    }
}

#[test]
fn a_field_is_an_assignment() {
    for (source, set, define) in PROGRAMS {
        assert_eq!(result(source, SET), *set, "[[Set]]: {source}");
        assert_eq!(
            result(source, TsFlags::DEFAULT),
            *define,
            "[[Define]]: {source}"
        );
    }
}
