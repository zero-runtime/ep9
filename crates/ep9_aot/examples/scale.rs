//! `scale [--no-link] <file.js> ...` and `scale [--no-link] --graph <modules>`: the time of the step, without
//! the compile. With `--no-link` only the units are made, so two runs give the memory of the step.

use std::time::Instant;

use ep9_aot::{LinkOptions, LinkUnit, link};
use ep9_bytecode::VerifiedUnit;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let run = !args.iter().any(|a| a == "--no-link");
    let args: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| *a != "--no-link")
        .collect();
    if let ["--graph", n] = args[..] {
        let n: usize = n.parse().expect("a number of modules");
        let units: Vec<VerifiedUnit> = (0..n)
            .map(|i| ep9_frontend::compile_module(&module(i, n)).expect("a module"))
            .collect();
        // Module i names the modules 2i + 1 and 2i + 2.
        let to = |i: usize| (i < n).then_some(i);
        let list: Vec<LinkUnit<'_>> = units
            .iter()
            .enumerate()
            .map(|(i, unit)| LinkUnit {
                unit,
                imports: [2 * i + 1, 2 * i + 2]
                    .into_iter()
                    .filter(|&i| i < n)
                    .map(to)
                    .collect(),
            })
            .collect();
        return report(&format!("graph of {n}"), &list, run);
    }
    for file in args {
        let text = std::fs::read_to_string(file).expect("the file");
        let sloppy = ep9_frontend::Strictness::Sloppy;
        let unit = ep9_frontend::compile_script(&text, sloppy).expect("a script");
        let list = [LinkUnit {
            unit: &unit,
            imports: Vec::new(),
        }];
        report(file.rsplit('/').next().unwrap_or_default(), &list, run);
    }
}

fn report(name: &str, units: &[LinkUnit<'_>], run: bool) {
    let code: usize = units
        .iter()
        .flat_map(|u| u.unit.functions.iter())
        .map(|f| f.bytecode.len())
        .sum();
    if !run {
        return println!("{name}: {code} bytes of bytecode, no step");
    }
    let start = Instant::now();
    let out = link(units, 0, &LinkOptions::default());
    let ms = start.elapsed().as_secs_f64() * 1e3;
    let per = ms * 1e6 / code.max(1) as f64;
    println!(
        "{name}: {code} bytes of bytecode, {ms:.0} ms, {per:.0} ns for a byte, {:?}",
        out.report
    );
}

/// A module with a class, a function that makes objects of the next modules, and a loop.
fn module(i: usize, n: usize) -> String {
    let next: Vec<usize> = [2 * i + 1, 2 * i + 2]
        .into_iter()
        .filter(|&k| k < n)
        .collect();
    let mut s = String::new();
    for k in &next {
        s += &format!("import {{ C{k}, run{k} }} from './m{k}.mjs';\n");
    }
    s += &format!(
        "export class C{i} {{ constructor(a, b) {{ this.a = a; this.b = b; this.list = []; }}
           add(x) {{ this.list.push(x * 2); this.a = (this.a + x) | 0; return this; }}
           total() {{ let t = 0; for (const x of this.list) t += x; return t + this.b; }} }}
         export function run{i}(n) {{ const c = new C{i}(n, 0.5); for (let k = 0; k < n; k++) c.add(k); let t = c.total();\n"
    );
    for k in &next {
        s += &format!("t += run{k}(n) + new C{k}(1, 2).add(3).total();\n");
    }
    s + "return t; }\n"
}
