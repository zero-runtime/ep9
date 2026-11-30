//! The ADR index (docs/adr/README.md section 5) and its Counts line. Moved from m0_exit.rs
//! (M4-P0, no logic change). The ADR ids ([`adr_ids`]) come from the tree, so a new ADR file
//! needs no code edit.

use super::read;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The ADR ids of the plan: H1-H37, one per hard decision of docs/plan/02-architecture.md
/// section 6. The README index has a row for each, with its file or Not started (README
/// sections 1 and 5). This number does not change when an ADR is added: see [`adr_ids`].
/// Only these ids can be Not started with no file; an ADR after H37 has its file.
pub(crate) const PLAN_ADRS: u32 = 37;

/// The ADR files of a tree ([`adr_files`]): the one list that adr-lint parts 1 (trailers), 2
/// (review records) and 3 (Counts and the index) read.
#[derive(Debug, Default)]
pub(crate) struct AdrFiles {
    /// Each file named `docs/adr/H<nn>-<slug>.md` (two digits, H01-H99, and a slug that is not
    /// empty), sorted by name, with its id. Two files can have one id: [`Self::findings`] names
    /// them.
    pub(crate) all: Vec<(u32, String)>,
    /// One file per id: the first of its files.
    pub(crate) by_id: BTreeMap<u32, String>,
    /// The bad names: a file `docs/adr/H<digit>*.md` with another name (it gives no ADR id),
    /// and an id with two or more files (all their names). adr-lint part 3 prints them.
    pub(crate) findings: Vec<String>,
}

impl AdrFiles {
    /// The ADR ids: H1-H37 of the plan ([`PLAN_ADRS`]) and the id of each file.
    pub(crate) fn ids(&self) -> BTreeSet<u32> {
        (1..=PLAN_ADRS).chain(self.by_id.keys().copied()).collect()
    }

    /// The highest ADR id: H37, or the highest id of a file.
    pub(crate) fn top(&self) -> u32 {
        self.by_id
            .keys()
            .next_back()
            .map_or(PLAN_ADRS, |n| (*n).max(PLAN_ADRS))
    }
}

/// The ADR id of the file name `H<nn>-<slug>.md`: two digits (01-99) and a slug that is not
/// empty. `None` for another name, such as `H38-.md`, `H38.md`, `H038-x.md` or `H00-x.md`.
fn file_id(name: &str) -> Option<u32> {
    let (num, slug) = name
        .strip_prefix('H')?
        .strip_suffix(".md")?
        .split_once('-')?;
    if num.len() != 2 || !num.bytes().all(|b| b.is_ascii_digit()) || slug.is_empty() {
        return None;
    }
    num.parse().ok().filter(|n| *n >= 1)
}

/// The ADR files of the tree at `root` ([`AdrFiles`]). Each file of `docs/adr` whose name
/// starts with `H` and a digit and ends with `.md` is an ADR file: it must be named
/// `H<nn>-<slug>.md`, and no two files have one id. A bad name is a finding, not an error.
pub(crate) fn adr_files(root: &Path) -> Result<AdrFiles, String> {
    let dir = root.join("docs/adr");
    let rd = std::fs::read_dir(&dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| {
            n.ends_with(".md")
                && n.strip_prefix('H')
                    .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        })
        .collect();
    names.sort();
    let mut f = AdrFiles::default();
    for name in names {
        let rel = format!("docs/adr/{name}");
        match file_id(&name) {
            Some(n) => {
                f.by_id.entry(n).or_insert_with(|| rel.clone());
                f.all.push((n, rel));
            }
            None => f.findings.push(format!(
                "{rel}: an ADR file name is H<nn>-<slug>.md (two digits, H01-H99, and a slug); this file gives no ADR id"
            )),
        }
    }
    for n in f.by_id.keys() {
        let same: Vec<&str> = f
            .all
            .iter()
            .filter(|(i, _)| i == n)
            .map(|(_, rel)| rel.as_str())
            .collect();
        if same.len() > 1 {
            let count = if same.len() == 2 {
                "two".to_string()
            } else {
                same.len().to_string()
            };
            f.findings.push(format!(
                "{}: {count} ADR files for H{n} (one file per ADR id)",
                same.join(" and ")
            ));
        }
    }
    Ok(f)
}

/// The ADR ids of the tree at `root`: H1-H37 of the plan ([`PLAN_ADRS`]) and the id of each
/// ADR file `docs/adr/H<nn>-<slug>.md` ([`adr_files`]).
///
/// So H38 is an ADR id when `docs/adr/H38-<slug>.md` is in the tree, and no code changes for
/// it. An id after H37 with no file is not an ADR id: an `ADR: H40` trailer with no
/// `docs/adr/H40-<slug>.md` fails adr-lint part 1, as `ADR: H38` failed before the H38 file.
pub(crate) fn adr_ids(root: &Path) -> Result<BTreeSet<u32>, String> {
    Ok(adr_files(root)?.ids())
}

/// The highest ADR id of the tree at `root`: the last of [`adr_ids`]. The README index and the
/// Counts line run from H1 to it.
pub(crate) fn top_id(root: &Path) -> Result<u32, String> {
    Ok(adr_files(root)?.top())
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Codex F2 (adrmax review of 7f6b3f7f): an ADR file is named `H<nn>-<slug>.md`, two digits
    /// (H01-H99) and a slug that is not empty.
    #[test]
    fn adr_file_names() {
        for (name, id) in [
            ("H01-front-end-boundary.md", 1),
            ("H38-t1-tier.md", 38),
            ("H99-x.md", 99),
            ("H38--x.md", 38),
        ] {
            assert_eq!(file_id(name), Some(id), "{name}");
        }
        for bad in [
            "H38-.md",
            "H38.md",
            "H038-x.md",
            "H3-x.md",
            "H00-x.md",
            "H3x-y.md",
            "H38-x.txt",
            "h38-x.md",
            "README.md",
        ] {
            assert_eq!(file_id(bad), None, "{bad}");
        }
    }
}
