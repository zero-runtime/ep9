//! `judge [-v] <program.mjs or .js> <run.facts> ...`: the facts of the step beside those of a run, by program.
//! A `.js` file is a script, any other one a module.
//!
//! The columns are the places where the run saw something: right, wide, wrong, missing
//! (`ep9_aot::compare`). `-v` prints each place that is not right.

use ep9_aot::compare::{Verdict, compare, counts};
use ep9_aot::{LinkOptions, LinkUnit, link};

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let verbose = args.first().is_some_and(|a| a == "-v");
    if verbose {
        args.remove(0);
    }
    println!("| program | kind | right | wide | wrong | missing |\n|---|---|---|---|---|---|");
    for pair in args.chunks(2) {
        let text = std::fs::read_to_string(&pair[0]).expect("the program");
        let unit = if pair[0].ends_with(".js") {
            ep9_frontend::compile_script(&text, ep9_frontend::Strictness::Sloppy)
        } else {
            ep9_frontend::compile_module(&text)
        };
        let unit = unit.expect("a program");
        let run = ep9_facts::FactSnapshot::decode(&std::fs::read(&pair[1]).expect("the facts"));
        let run = run.expect("a facts file");
        let same = run.records().all(|(k, f)| {
            let func = unit.functions.get(k.function as usize);
            func.and_then(|x| x.feedback_slots.get(k.slot as usize)) == Some(&f.kind())
        });
        assert!(same, "the facts of another text");
        let imports = unit
            .module_records
            .as_ref()
            .map_or(0, |m| m.requested_modules.len());
        let units = [LinkUnit {
            unit: &unit,
            imports: vec![None; imports],
        }];
        // A debug build is slow: no time limit.
        let options = LinkOptions {
            budget: std::time::Duration::from_secs(600),
        };
        let facts = link(&units, 0, &options);
        let places = compare(&facts.snapshots[0], &run);
        let name = pair[0].rsplit('/').next().unwrap_or_default();
        let mut all = [0u32; 4];
        for (kind, n) in counts(&places) {
            println!(
                "| {name} | {kind} | {} | {} | {} | {} |",
                n[0], n[1], n[2], n[3]
            );
            for i in 0..4 {
                all[i] += n[i];
            }
        }
        println!(
            "| {name} | all | {} | {} | {} | {} |",
            all[0], all[1], all[2], all[3]
        );
        eprintln!("{name}: {:?}", facts.report);
        if verbose {
            for p in places.iter().filter(|p| p.verdict != Verdict::Right) {
                println!(
                    "  {:?} f{} slot {} {}",
                    p.verdict, p.key.function, p.key.slot, p.kind
                );
                println!(
                    "     run:  {:.6000}",
                    format!("{:?}", run.get(p.key.function, p.key.slot))
                );
                let link = facts.snapshots[0].get(p.key.function, p.key.slot);
                println!("     link: {:.6000}", format!("{link:?}"));
            }
        }
    }
}
