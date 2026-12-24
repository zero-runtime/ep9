//! The graphs of small functions after the front half, as text: `tests/golden/graphs.txt`. A change of
//! the file needs a reason in the text of the commit.

mod common;

use common::check::trained;
use common::functions::GOLDEN;
use common::golden;

#[test]
fn the_graphs_of_small_functions() {
    let mut text = String::new();
    for (src, function, train) in GOLDEN {
        trained(src, *function, train, |t| {
            t.check(train);
            text += &format!("// {src}\n// after {train:?}\n{}\n", t.graph().0);
        });
    }
    golden("graphs.txt", &text);
}
