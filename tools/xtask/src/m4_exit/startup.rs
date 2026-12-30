//! Parts 1, 2b and 8a: the start-up reads of `tools/bench/startup/g13.mjs` against the rows of
//! STARTUP-SET.
//!
//! The reader counts from the times of each round; the ratios that the JSON states are for people.
//! Class W of 10-quality.md section 3: the gate is best of N, on a gate host only. So a JSON of any
//! other machine reads OPEN with the word "provisional" and says whether the line is met there.

use super::*;

/// Class W: the fewest rounds.
const MIN_ROUNDS: usize = 20;
/// The rounds are void when the middle half of the ratios is wider than this share of their median
/// (`VOID_IQR` of tools/bench/lib/stats.mjs).
const VOID_IQR: f64 = 0.05;
/// Speed gates are hard on these two targets (10-quality.md section 3, "Platforms").
pub(super) const HARD: [&str; 2] = ["macos-arm64", "linux-x64"];
const TOOL: &str = "tools/bench/startup/g13.mjs";
const HOSTS: &str = "tools/bench/hosts";
/// The word for a row whose runs gave a wrong status or wrong bytes.
const FAILS: &str = ": fails: ";
pub(super) const G13_HOW: &str = "node tools/bench/startup/g13.mjs --ep9 <ep9> --ep9c <ep9c> --starts <starts> --out <json> (its header has the steps)";

/// A line of the plan: a ratio of two cases, and the side on which it holds.
struct Gate {
    row: &'static str,
    /// (over, under): the names of the two cases.
    ratio: (&'static str, &'static str),
    line: f64,
    /// The ratio must be at most `line`; else at least.
    at_most: bool,
    /// The row has rounds with an empty file cache too, and the line must hold there as well.
    cold: bool,
    /// A pair that the report shows beside the gate; no line reads it.
    beside: Option<(&'static str, &'static str, &'static str)>,
    /// The builds that must hold: exit 1 is about the JIT mode (07-runtime.md, the start-up row);
    /// a speed line of A1 needs both builds (a1-design.md section 7, "Builds").
    builds: &'static [&'static str],
}

const GATES: [Gate; 3] = [
    Gate {
        row: "ep9-e-0",
        ratio: ("ep9", "node"),
        line: 1.0,
        at_most: true,
        cold: true,
        beside: None,
        builds: &["jit"],
    },
    Gate {
        row: "typescript-js-1-call",
        ratio: ("source", "unit"),
        line: 2.0,
        at_most: false,
        cold: false,
        beside: Some(("node with its own code cache", "source", "node-cached")),
        builds: &["jit", "jitless"],
    },
    Gate {
        row: "tsc/small-project",
        ratio: ("cold", "warm"),
        line: 1.5,
        at_most: false,
        cold: false,
        beside: Some(("`tsc -v`", "cold-v", "warm-v")),
        builds: &["jit", "jitless"],
    },
];

pub(super) fn startup_row(c: &Ctx, p: &Part) -> Cell {
    let Some(gate) = p.sources.iter().find_map(|s| match s {
        Source::Row { file, id } if *file == STARTUP_SET => GATES.iter().find(|g| g.row == *id),
        _ => None,
    }) else {
        return cell(Status::Open, "the part names no STARTUP-SET row");
    };
    let set = match tree_file(c, STARTUP_SET) {
        Ok(t) => t,
        Err(e) => return cell(Status::Open, format!("{STARTUP_SET}: {e}")),
    };
    let id = gate.row;
    let pin = |id: &str| match set_row(&set, id).as_deref() {
        None => Err(format!("{STARTUP_SET} has no row `{id}`")),
        Some([_, "pinned", source]) => Ok(source.to_string()),
        Some([_, st, ..]) => Err(format!(
            "{STARTUP_SET} row `{id}` is {st}: no pinned input yet"
        )),
        Some(_) => Err(format!("{STARTUP_SET} row `{id}` has no status")),
    };
    let (source, node) = match (pin(id), pin("ep9-e-0")) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => return cell(Status::Open, e),
    };
    let mut cells = Vec::new();
    for t in TARGETS {
        for &build in gate.builds {
            let hard = HARD.contains(&t);
            let one = match find(c, t, build, id) {
                Ok(Some((path, j, row))) => {
                    let name = path.display();
                    let read = checked(c, t, j, row, &source, &node).and_then(|()| read(gate, row));
                    match read {
                        Err(e) => cell(Status::Open, format!("{name}: {e}")),
                        Ok(r) => judge(c, gate, j, &r, &name.to_string()),
                    }
                }
                Ok(None) if hard => {
                    not_given(&format!("--g13 {t}=<json> ({build} build)"), G13_HOW)
                }
                Ok(None) => continue,
                Err(e) => cell(Status::Open, e),
            };
            // The speed of a tracked target informs and does not decide; a wrong result always fails.
            let wrong = one.status == Status::Fail && one.evidence.contains(FAILS);
            let one = if hard || wrong {
                one
            } else {
                cell(
                    Status::NotApplicable,
                    format!("tracked, no gate: {}", one.evidence),
                )
            };
            cells.push((format!("{t}, {build}"), one));
        }
    }
    let mut got = join(cells);
    if got.status == Status::NotApplicable {
        got.status = Status::Pass;
    }
    got
}

/// The JSON of target `t` and preset `build` that has the row `id`.
#[allow(clippy::type_complexity)]
fn find<'c>(
    c: &'c Ctx,
    t: &str,
    build: &str,
    id: &str,
) -> Result<Option<(&'c PathBuf, &'c Json, &'c Json)>, String> {
    let mut found = None;
    for (path, j) in c
        .g13
        .iter()
        .filter(|(x, ..)| x == t)
        .map(|(_, p, j)| (p, j))
    {
        let line = j.get("build").and_then(Json::str).unwrap_or("");
        let preset = line
            .split(';')
            .find_map(|w| w.trim().strip_prefix("preset "));
        if preset != Some(build) {
            continue;
        }
        let rows = j.get("rows").and_then(Json::arr).unwrap_or(&[]);
        for row in rows {
            if row.get("id").and_then(Json::str) != Some(id) {
                continue;
            }
            if found.is_some() {
                return Err(format!("two reads of the row `{id}` for {t}; give one"));
            }
            found = Some((path, j, row));
        }
    }
    Ok(found)
}

/// The provenance of a read, and the pins that it used. Err is the OPEN reason.
fn checked(c: &Ctx, t: &str, j: &Json, row: &Json, source: &str, node: &str) -> Result<(), String> {
    let s = |k: &str| j.get(k).and_then(Json::str);
    if s("tool") != Some(TOOL) || j.get("form").and_then(Json::num) != Some(1.0) {
        return Err(format!("not a JSON of {TOOL} in form 1"));
    }
    if s("target") != Some(t) {
        return Err(format!("it is a read of {:?}", s("target")));
    }
    json_fresh(&c.root, j)?;
    if s("node").map(|v| format!("node:{}", v.trim_start_matches('v'))) != Some(node.into()) {
        return Err(format!("node {:?}, the pin is {node}", s("node")));
    }
    if row.get("source").and_then(Json::str) != Some(source) {
        return Err("its pins are not those of the row at HEAD".into());
    }
    Ok(())
}

/// What a row holds.
enum Read<'j> {
    /// (`fails` or `not built`, the reasons)
    None(&'j str, String),
    Times {
        warm: Ratio,
        cold: Option<Ratio>,
        beside: Option<Ratio>,
    },
}

struct Ratio {
    best: f64,
    median: f64,
    low: f64,
    high: f64,
    rounds: usize,
    void: bool,
}

fn read<'j>(g: &Gate, row: &'j Json) -> Result<Read<'j>, String> {
    let state = row.get("state").and_then(Json::str).unwrap_or("");
    if state == "fails" || state == "not built" {
        let why = row.get("why").and_then(Json::arr).unwrap_or(&[]);
        let why: Vec<&str> = why.iter().filter_map(Json::str).collect();
        return Ok(Read::None(state, why.join("; ")));
    }
    if state != "read" {
        return Err(format!("the state {state:?} of the row"));
    }
    let of = |set: &str, (a, b): (&str, &str)| ratio(row.get(set), a, b);
    Ok(Read::Times {
        warm: of("times", g.ratio)?,
        cold: match row.get("cold") {
            None | Some(Json::Null) => None,
            Some(_) => Some(of("cold", g.ratio)?),
        },
        beside: match g.beside {
            Some((_, a, b)) => Some(of("times", (a, b))?),
            None => None,
        },
    })
}

/// `a / b` from the times of each round.
fn ratio(times: Option<&Json>, a: &str, b: &str) -> Result<Ratio, String> {
    let of = |name: &str| -> Result<Vec<f64>, String> {
        let list = times.and_then(|t| t.get(name)).and_then(Json::arr);
        let ms: Option<Vec<f64>> = list.map(|l| l.iter().filter_map(Json::num).collect());
        let good = |x: &f64| *x > 0.0 && x.is_finite();
        ms.filter(|m| m.len() == list.map_or(0, <[Json]>::len) && m.iter().all(good))
            .ok_or_else(|| format!("no times of the case `{name}`"))
    };
    let (x, y) = (of(a)?, of(b)?);
    if x.len() != y.len() || x.len() < MIN_ROUNDS {
        return Err(format!(
            "{} and {} rounds of `{a}` and `{b}`; class W needs {MIN_ROUNDS} pairs",
            x.len(),
            y.len()
        ));
    }
    let best = |v: &[f64]| v.iter().copied().fold(f64::INFINITY, f64::min);
    let mut r: Vec<f64> = x.iter().zip(&y).map(|(x, y)| x / y).collect();
    r.sort_by(f64::total_cmp);
    let median = quantile(&r, 0.5);
    let k = interval_rank(r.len());
    Ok(Ratio {
        best: best(&x) / best(&y),
        median,
        low: r[k - 1],
        high: r[r.len() - k],
        rounds: r.len(),
        void: (quantile(&r, 0.75) - quantile(&r, 0.25)) / median > VOID_IQR,
    })
}

/// Linear between the order statistics (type 7), as `quantile` of stats.mjs.
fn quantile(sorted: &[f64], q: f64) -> f64 {
    let h = (sorted.len() - 1) as f64 * q;
    let lo = h.floor() as usize;
    let hi = (lo + 1).min(sorted.len() - 1);
    sorted[lo] + (h - lo as f64) * (sorted[hi] - sorted[lo])
}

/// The rank k of the 95% interval (k, n + 1 - k) of a median, as `medianRanks` of stats.mjs.
fn interval_rank(n: usize) -> usize {
    let mut term = (0..n).fold(1.0, |t, _| t / 2.0);
    let (mut sum, mut k) = (0.0, 0);
    while k < n / 2 {
        sum += term;
        if 1.0 - 2.0 * sum < 0.95 {
            break;
        }
        term = term * (n - k) as f64 / (k + 1) as f64;
        k += 1;
    }
    k.max(1)
}

fn judge(c: &Ctx, g: &Gate, j: &Json, r: &Read, name: &str) -> Cell {
    let (warm, cold, beside) = match r {
        Read::None("fails", why) => return cell(Status::Fail, format!("{name}{FAILS}{why}")),
        Read::None(state, why) => return cell(Status::Open, format!("{name}: {state}: {why}")),
        Read::Times { warm, cold, beside } => (warm, cold, beside),
    };
    let sign = if g.at_most { "<=" } else { ">=" };
    let met = |r: &Ratio| (r.best <= g.line) == g.at_most || r.best == g.line;
    let text = |r: &Ratio| {
        format!(
            "{} / {} = {:.3} best of {}, median {:.3} ({:.3} to {:.3}), line {sign} {:.1}: {}{}",
            g.ratio.0,
            g.ratio.1,
            r.best,
            r.rounds,
            r.median,
            r.low,
            r.high,
            g.line,
            if met(r) { "met" } else { "NOT MET" },
            if r.void {
                ", but the rounds are uneven (void on a gate host)"
            } else {
                ""
            }
        )
    };
    let mut parts = vec![text(warm)];
    let mut open = Vec::new();
    if g.cold {
        match cold {
            Some(r) => parts.push(format!("with an empty file cache: {}", text(r))),
            None => open.push("no rounds with an empty file cache (--cold)".to_string()),
        }
    }
    if let (Some(r), Some((what, a, b))) = (beside, g.beside) {
        parts.push(format!(
            "beside it, no gate: {what}: {a} / {b} = {:.2} best, median {:.2}",
            r.best, r.median
        ));
    }
    let all: Vec<&Ratio> = [Some(warm), cold.as_ref()].into_iter().flatten().collect();
    if let Err(e) = gate_host(c, j) {
        open.push(format!("provisional: {e}"));
    } else if all.iter().any(|r| r.void) {
        open.push("void: the machine was not quiet".into());
    }
    let status = if !open.is_empty() {
        Status::Open
    } else if all.iter().all(|r| met(r)) {
        Status::Pass
    } else {
        Status::Fail
    };
    let cpu = j.path(&["host", "cpu"]).and_then(Json::str).unwrap_or("?");
    cell(
        status,
        format!("{name} ({cpu}): {}{}", parts.join("; "), because(&open)),
    )
}

/// A gate host: the JSON names a host file of the tree with `gate_host = true` for this processor,
/// and the load was low before and after. Err says what is missing.
fn gate_host(c: &Ctx, j: &Json) -> Result<(), String> {
    let h = |k: &str| j.path(&["host", k]);
    let Some(id) = h("id").and_then(Json::str) else {
        return Err("the machine is no gate host".into());
    };
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err(format!("the host id {id:?}"));
    }
    let text = tree_file(c, &format!("{HOSTS}/{id}.toml"))?;
    let line = |k: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(k)?.trim_start().strip_prefix('='))
            .map(|v| v.trim().trim_matches('"'))
    };
    if line("gate_host") != Some("true") || line("cpu") != h("cpu").and_then(Json::str) {
        return Err(format!(
            "{HOSTS}/{id}.toml is no gate host with this processor"
        ));
    }
    for when in ["load_before", "load_after"] {
        if j.path(&["host", when, "pass"]).and_then(Json::bool) != Some(true) {
            return Err(format!("the load guard did not pass ({when})"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ranks of the PERF-NOISE table (stats.mjs has the same ones).
    #[test]
    fn the_ranks_of_the_interval() {
        for (n, k) in [(31, 10), (25, 8), (20, 6), (15, 4), (10, 2), (7, 1), (6, 1)] {
            assert_eq!(interval_rank(n), k, "{n}");
        }
        assert_eq!(quantile(&[1.0, 2.0, 3.0, 4.0], 0.5), 2.5);
        assert_eq!(quantile(&[1.0, 2.0, 3.0, 4.0, 5.0], 0.25), 2.0);
    }
}
