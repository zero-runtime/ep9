//! `chaos <in.facts> <seed> <one | n> <out.facts>`: the facts with wrong records on purpose, one or one of each
//! `n` (`ep9_aot::chaos`). Prints what it changed. A unit built with them must print what the program prints.

use ep9_aot::chaos::{Amount, mutate};
use ep9_facts::{decode_set, encode_set};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [from, seed, amount, to] = &args[..] else {
        panic!("usage: chaos <in.facts> <seed> <one | n> <out.facts>");
    };
    let seed: u64 = seed.parse().expect("a number");
    let amount = match amount.as_str() {
        "one" => Amount::One,
        n => Amount::Share(n.parse().expect("a number")),
    };
    let mut set = decode_set(&std::fs::read(from).expect("the facts")).expect("a facts file");
    for facts in &mut set {
        let (wrong, done) = mutate(facts, seed, amount);
        for c in done {
            println!("f{} slot {}: {}", c.at.function, c.at.slot, c.what);
        }
        *facts = wrong;
    }
    std::fs::write(to, encode_set(&set).expect("facts that keep the format")).expect("a file");
}
