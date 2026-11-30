//! The ADR index (docs/adr/README.md section 5) and its Counts line. Moved from m0_exit.rs
//! (M4-P0, no logic change). The ADR ids ([`adr_ids`]) come from the tree, so a new ADR file
//! needs no code edit.

use super::read;
use std::collections::BTreeSet;
use std::path::Path;

/// The ADR ids of the plan: H1-H37, one per hard decision of docs/plan/02-architecture.md
/// section 6. The README index has a row for each, with its file or Not started (README
/// sections 1 and 5). This number does not change when an ADR is added: see [`adr_ids`].
pub(crate) const PLAN_ADRS: u32 = 37;

/// The ADR ids of the tree at `root`: H1-H37 of the plan ([`PLAN_ADRS`]) and the id of each
/// ADR file `docs/adr/H<nn>-*.md` (two digits, as `records::adr_files` reads them).
///
/// So H38 is an ADR id when `docs/adr/H38-*.md` is in the tree, and no code changes for it. An
/// id after H37 with no file is not an ADR id: an `ADR: H40` trailer with no `docs/adr/H40-*.md`
/// fails adr-lint part 1, as `ADR: H38` failed before the H38 file.
pub(crate) fn adr_ids(root: &Path) -> Result<BTreeSet<u32>, String> {
    let mut ids: BTreeSet<u32> = (1..=PLAN_ADRS).collect();
    for (id, _) in super::records::adr_files(root)? {
        // `H00-x.md` gives the id `H`: no number, not an ADR id.
        if let Ok(n) = id[1..].parse::<u32>() {
            ids.insert(n);
        }
    }
    Ok(ids)
}

/// The highest ADR id of the tree at `root`: the last of [`adr_ids`]. The README index and the
/// Counts line run from H1 to it.
pub(crate) fn top_id(root: &Path) -> Result<u32, String> {
    Ok(adr_ids(root)?.last().copied().unwrap_or(PLAN_ADRS))
}

/// One row of the ADR index (docs/adr/README.md section 5).
#[derive(Debug, Clone)]
pub(crate) struct AdrRow {
    pub(crate) id: String,
    pub(crate) fix_by: String,
    pub(crate) status: String,
}

pub(crate) fn adr_index(text: &str) -> Result<Vec<AdrRow>, String> {
    let rows: Vec<AdrRow> = text
        .lines()
        .filter(|l| l.starts_with("| H"))
        .filter_map(|l| {
            let cols: Vec<&str> = l
                .split(" | ")
                .map(|c| c.trim_matches(|ch| ch == '|' || ch == ' '))
                .collect();
            (cols.len() >= 6 && cols[0][1..].bytes().all(|b| b.is_ascii_digit())).then(|| AdrRow {
                id: cols[0].to_string(),
                fix_by: cols[2].to_string(),
                status: cols[4].to_string(),
            })
        })
        .collect();
    if rows.len() < PLAN_ADRS as usize {
        return Err(format!(
            "docs/adr/README.md: found {} index rows, expected H1-H{PLAN_ADRS}",
            rows.len()
        ));
    }
    Ok(rows)
}

/// X16 (plan v11; the 825702d6 class): the findings of the README index as m0-exit reads it
/// ([`adr_index`]): it parses, and its rows are H1 to H`top` ([`top_id`]: H37, or the newest
/// ADR file), each once, in order. A row after `top` names an ADR with no file. Empty: no
/// finding. adr-lint part 3 prints them, so an index that m0-exit cannot read fails adr-lint
/// too.
pub(crate) fn index_findings(readme: &str, top: u32) -> Vec<String> {
    let rows = match adr_index(readme) {
        Ok(r) => r,
        Err(e) => {
            return vec![format!(
                "{e} (the m0-exit index parse: rows `| H<n> | ... |` with 6 cells split by ` | `)"
            )];
        }
    };
    let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
    let want: Vec<String> = (1..=top).map(|n| format!("H{n}")).collect();
    if ids == want {
        Vec::new()
    } else {
        let missing: Vec<&str> = want
            .iter()
            .filter(|w| !ids.contains(&w.as_str()))
            .map(String::as_str)
            .collect();
        let extra: Vec<&str> = ids
            .iter()
            .filter(|i| !want.iter().any(|w| w == *i))
            .copied()
            .collect();
        vec![format!(
            "docs/adr/README.md: the index rows are not H1-H{top}, each once, in order (read {} rows: {}{}{})",
            ids.len(),
            ids.join(" "),
            if missing.is_empty() {
                String::new()
            } else {
                format!("; missing {}", missing.join(" "))
            },
            if extra.is_empty() {
                String::new()
            } else {
                format!("; no docs/adr/H<nn>-*.md file for {}", extra.join(" "))
            }
        )]
    }
}

pub(crate) fn merged(status: &str) -> bool {
    status.starts_with("Accepted") || status.starts_with("Frozen")
}

/// The README counts line, for the evidence.
pub(crate) fn counts_line(root: &Path) -> String {
    read(&root.join("docs/adr/README.md"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find(|l| l.starts_with("Counts on"))
                .map(|l| l.split(". ").next().unwrap_or(l).to_string())
        })
        .unwrap_or_default()
}
