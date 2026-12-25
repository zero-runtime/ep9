//! Parts 3a and 3b: the reports of the tsc and prettier gate, in the form that
//! `tools/m4-tools/README.md` fixes.

use super::*;

const TOOL: &str = "tools/m4-tools/run.mjs";
pub(super) const TOOLS_HOW: &str = "the report of tools/m4-tools/run.mjs on that target (tools/m4-tools/README.md, \"The report\")";

/// The pins of a gate (docs/research/33-m4-pins.md, P3 and P4).
struct Gate {
    part: &'static str,
    name: &'static str,
    package: &'static str,
    integrity: &'static str,
    input: &'static str,
    files: u64,
}

const GATES: [Gate; 2] = [
    Gate {
        part: "3a",
        name: "tsc",
        package: "typescript@6.0.3",
        integrity: "sha512-y2TvuxSZPDyQakkFRPZHKFm+KKVqIisdg9/CZwm9ftvKXLP8NRWj38/ODjNbr43SsoXqNuAisEf1GdCxqWcdBw==",
        input: "honojs/hono@5ca49b0720755c585c9a9835f0a479ceea36fb52",
        files: 376,
    },
    Gate {
        part: "3b",
        name: "prettier",
        package: "prettier@3.10.2",
        integrity: "sha512-VQGIFOC0JNYLvfT57+Tre9wvgpc1Njx0JcnTDwRD6IFQGPTfPMghvi2A7gSwa/I0emKTK4KpBIN4mWYHyCDNDQ==",
        input: "sha256 6b41f369a9f24efdd78e477f6ea75eae956573f46650f263f322d9b5a08050a6",
        files: 100,
    },
];

pub(super) fn tool_gate(c: &Ctx, p: &Part) -> Cell {
    let Some(gate) = GATES.iter().find(|g| g.part == p.id) else {
        return cell(Status::Open, "no gate with this part");
    };
    let cells = TARGETS
        .iter()
        .map(|&t| {
            let one = match c.tools.get(t) {
                None => not_given(&format!("--tools {t}=<json>"), TOOLS_HOW),
                Some((path, j)) => match report(c, t, j) {
                    Err(e) => cell(Status::Open, format!("{}: {e}", path.display())),
                    Ok(runs) => {
                        let got = runs_ok(gate, runs);
                        cell(got.status, format!("{}: {}", path.display(), got.evidence))
                    }
                },
            };
            (t.to_string(), one)
        })
        .collect();
    join(cells)
}

/// The runs of a report after its checks. Err is the OPEN reason.
fn report<'j>(c: &Ctx, t: &str, j: &'j Json) -> Result<&'j [Json], String> {
    let s = |k: &str| j.get(k).and_then(Json::str);
    if s("tool") != Some(TOOL) || j.get("form").and_then(Json::num) != Some(1.0) {
        return Err(format!("not a report of {TOOL} in form 1"));
    }
    if s("target") != Some(t) {
        return Err(format!("it is the report of {:?}", s("target")));
    }
    if s("node") != Some("v24.22.1") {
        return Err(format!("node {:?}, not v24.22.1", s("node")));
    }
    json_fresh(&c.root, j)?;
    j.get("runs")
        .and_then(Json::arr)
        .ok_or_else(|| "no list of runs".into())
}

fn runs_ok(g: &Gate, runs: &[Json]) -> Cell {
    let mut status = Status::Pass;
    let mut said = Vec::new();
    let mut t0 = false;
    for r in runs {
        let s = |k: &str| r.get(k).and_then(Json::str);
        if s("gate") != Some(g.name) {
            continue;
        }
        let mode = s("mode").unwrap_or("a run with no mode");
        t0 |= mode == "T0";
        // Another input, or a shim, is no run of this gate.
        let mut open = Vec::new();
        for (k, want) in [
            ("package", g.package),
            ("integrity", g.integrity),
            ("input", g.input),
        ] {
            if s(k) != Some(want) {
                open.push(format!("{k} {:?}, the pin is {want}", s(k)));
            }
        }
        if r.get("shim").and_then(Json::bool) != Some(false) {
            open.push("a shim stood in for functions of node".into());
        }
        let n = |k: &str| whole(r, &[k]);
        if n("files") != Some(g.files) || n("node_status") != Some(0) {
            open.push(format!(
                "node wrote {:?} files with status {:?}, not {} with 0",
                n("files"),
                n("node_status"),
                g.files
            ));
        }
        let mut bad = Vec::new();
        if n("status") != Some(0) {
            bad.push(format!("ep9 ended with status {:?}", n("status")));
        }
        for k in ["differ", "missing", "extra"] {
            match r.get(k).and_then(Json::arr) {
                Some([]) => {}
                Some(l) => {
                    let paths: Vec<String> =
                        l.iter().filter_map(Json::str).map(str::to_string).collect();
                    bad.push(format!("{k}: {}", some_paths(&paths)));
                }
                None => open.push(format!("no list `{k}`")),
            }
        }
        if n("same") != n("files") {
            bad.push(format!("{:?} files are the same", n("same")));
        }
        if r.get("same_stdout").and_then(Json::bool) != Some(true) {
            bad.push("another stdout".into());
        }
        bad.extend(s("why").map(str::to_string));
        let one = match (open.is_empty(), bad.is_empty()) {
            (false, _) => Status::Open,
            (true, false) => Status::Fail,
            (true, true) => Status::Pass,
        };
        status = status.max(one);
        open.extend(bad);
        said.push(format!(
            "{mode} {}: {} of {} files equal to node{}",
            one.name(),
            n("same").unwrap_or(0),
            g.files,
            because(&open)
        ));
    }
    if !t0 {
        status = status.max(Status::NotRun);
        said.push(format!("no {} run in T0", g.name));
    }
    cell(status, said.join("; "))
}
