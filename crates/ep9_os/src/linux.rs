//! Linux: the facts that files of `/proc` and `/sys` give. No unsafe code.

use std::fs::read_to_string;
use std::io::{Error, ErrorKind, Result};

use crate::{Cpu, Memory};

pub(crate) fn uptime() -> Option<f64> {
    let s = read_to_string("/proc/uptime").ok()?;
    s.split_ascii_whitespace().next()?.parse().ok()
}

/// The pages of this process in memory: field 24 of `/proc/self/stat`.
pub(crate) fn resident_pages() -> Result<u64> {
    let s = read_to_string("/proc/self/stat")?;
    stat_rss(&s).ok_or_else(|| Error::from(ErrorKind::InvalidData))
}

/// (The name of the program is in brackets and can have spaces and brackets of its own.)
fn stat_rss(s: &str) -> Option<u64> {
    let (_, rest) = s.rsplit_once(')')?;
    rest.split_ascii_whitespace().nth(21)?.parse().ok()
}

/// The bytes of the row `name` of `/proc/meminfo`.
fn meminfo(all: &str, name: &str) -> u64 {
    let row = all
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'));
    let kib = row.and_then(|r| r.trim().strip_suffix("kB")?.trim().parse::<u64>().ok());
    kib.unwrap_or(0) * 1024
}

/// The number in a file of a cgroup; `max` is no limit; 0: no such file.
fn number(path: &str) -> u64 {
    match read_to_string(path) {
        Ok(s) if s.trim() == "max" => u64::MAX,
        Ok(s) => s.trim().parse().unwrap_or(0),
        Err(_) => 0,
    }
}

/// The limit of the cgroup of this process and what it uses (libuv's rules for cgroup v1 and v2);
/// `list`: `/proc/self/cgroup`. (0, 0): not known.
fn cgroup(list: &str, number: impl Fn(&str) -> u64) -> (u64, u64) {
    if let Some(own) = list.strip_prefix("0::/") {
        let own = own.lines().next().unwrap_or_default();
        let at = |f: &str| number(&format!("/sys/fs/cgroup/{own}/{f}"));
        return (
            limit(at("memory.high"), at("memory.max")),
            at("memory.current"),
        );
    }
    // v1: a row `9:memory:/path`.
    let own = list.lines().find_map(|l| {
        let (_, rest) = l.split_once(':')?;
        rest.strip_prefix("memory:/")
    });
    // Its "no limit" is the largest i64 at a page border.
    let v1 = |v: u64| {
        if v >= i64::MAX as u64 & !0xFFFF {
            u64::MAX
        } else {
            v
        }
    };
    let read = |dir: &str| {
        let at = |f: &str| number(&format!("/sys/fs/cgroup/memory/{dir}{f}"));
        (
            v1(at("memory.soft_limit_in_bytes")),
            v1(at("memory.limit_in_bytes")),
            at("memory.usage_in_bytes"),
        )
    };
    let (mut high, mut max, mut used) = own.map_or((0, 0, 0), |own| read(&format!("{own}/")));
    if high == 0 || max == 0 {
        (high, max, used) = read("");
    }
    (limit(high, max), used)
}

fn limit(high: u64, max: u64) -> u64 {
    if high == 0 || max == 0 {
        0
    } else {
        high.min(max)
    }
}

pub(crate) fn memory(rlimit: u64) -> Memory {
    let info = read_to_string("/proc/meminfo").unwrap_or_default();
    let list = read_to_string("/proc/self/cgroup").unwrap_or_default();
    memory_of(&info, cgroup(&list, number), rlimit, list.is_empty())
}

fn memory_of(info: &str, (limit, used): (u64, u64), rlimit: u64, no_cgroup: bool) -> Memory {
    let total = meminfo(info, "MemTotal");
    let free = meminfo(info, "MemAvailable");
    let available = if no_cgroup {
        0
    } else if limit == 0 || limit > total {
        // (libuv: no limit, or one that the machine does not have)
        free
    } else {
        limit.saturating_sub(used)
    };
    Memory {
        total,
        free,
        available,
        constrained: match (limit, rlimit) {
            (0, r) => r,
            (c, 0) => c,
            (c, r) => c.min(r),
        },
    }
}

/// The CPU names that libuv knows for the part numbers of arm64.
const PARTS: [(&str, &str); 44] = [
    ("0x811", "ARM810"),
    ("0x920", "ARM920"),
    ("0x922", "ARM922"),
    ("0x926", "ARM926"),
    ("0x940", "ARM940"),
    ("0x946", "ARM946"),
    ("0x966", "ARM966"),
    ("0xa20", "ARM1020"),
    ("0xa22", "ARM1022"),
    ("0xa26", "ARM1026"),
    ("0xb02", "ARM11 MPCore"),
    ("0xb36", "ARM1136"),
    ("0xb56", "ARM1156"),
    ("0xb76", "ARM1176"),
    ("0xc05", "Cortex-A5"),
    ("0xc07", "Cortex-A7"),
    ("0xc08", "Cortex-A8"),
    ("0xc09", "Cortex-A9"),
    ("0xc0d", "Cortex-A17"),
    ("0xc0f", "Cortex-A15"),
    ("0xc0e", "Cortex-A17"),
    ("0xc14", "Cortex-R4"),
    ("0xc15", "Cortex-R5"),
    ("0xc17", "Cortex-R7"),
    ("0xc18", "Cortex-R8"),
    ("0xd01", "Cortex-A32"),
    ("0xd03", "Cortex-A53"),
    ("0xd04", "Cortex-A35"),
    ("0xd05", "Cortex-A55"),
    ("0xd06", "Cortex-A65"),
    ("0xd07", "Cortex-A57"),
    ("0xd08", "Cortex-A72"),
    ("0xd09", "Cortex-A73"),
    ("0xd0a", "Cortex-A75"),
    ("0xd0b", "Cortex-A76"),
    ("0xd0c", "Neoverse-N1"),
    ("0xd0d", "Cortex-A77"),
    ("0xd0e", "Cortex-A76AE"),
    ("0xd13", "Cortex-R52"),
    ("0xd41", "Cortex-A78"),
    ("0xd42", "Cortex-A78AE"),
    ("0xd4a", "Neoverse-E1"),
    ("0xd4b", "Cortex-A78C"),
    ("0xd4f", "Neoverse-V2"),
];

pub(crate) fn cpus() -> Result<Vec<Cpu>> {
    let stat = read_to_string("/proc/stat")?;
    let info = read_to_string("/proc/cpuinfo").unwrap_or_default();
    Ok(cpus_of(&stat, &info, |n| {
        let f = format!("/sys/devices/system/cpu/cpu{n}/cpufreq/scaling_cur_freq");
        number(&f)
    }))
}

/// `khz(n)`: the clock of the CPU `n` now.
fn cpus_of(stat: &str, info: &str, khz: impl Fn(u32) -> u64) -> Vec<Cpu> {
    let key = if cfg!(target_arch = "aarch64") {
        "CPU part"
    } else {
        "model name"
    };
    // The model of each CPU: the rows of a CPU follow its row `processor`.
    let mut models: Vec<(u32, &str)> = Vec::new();
    let mut now = None;
    for l in info.lines() {
        let Some((k, v)) = l.split_once(':') else {
            continue;
        };
        let (k, v) = (k.trim(), v.trim());
        if k == "processor" {
            now = v.parse().ok();
        } else if k == key
            && let Some(n) = now
        {
            let part = PARTS.iter().find(|p| p.0 == v).map_or("unknown", |p| p.1);
            models.push((n, if key == "CPU part" { part } else { v }));
        }
    }
    let row = |l: &str| {
        let (name, rest) = l.split_once(' ')?;
        let n: u32 = name.strip_prefix("cpu")?.parse().ok()?;
        let t: Vec<f64> = rest
            .split_ascii_whitespace()
            .filter_map(|v| v.parse().ok())
            .collect();
        // (100 ticks in a second; field 5 is the wait for a disk, which libuv leaves out)
        let ms = |i: usize| t.get(i).copied().unwrap_or(0.0) * 10.0;
        let model = models.iter().find(|m| m.0 == n).map_or("unknown", |m| m.1);
        Some(Cpu {
            model: model.to_string(),
            speed_mhz: (khz(n) / 1000) as f64,
            user: ms(0),
            nice: ms(1),
            sys: ms(2),
            idle: ms(3),
            irq: ms(5),
        })
    };
    stat.lines().filter_map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_of_proc() {
        assert_eq!(
            meminfo("MemTotal:  12 kB\nMemAvailable: 7 kB\n", "MemAvailable"),
            7168
        );
        assert_eq!(meminfo("MemTotal:  12 kB\n", "MemAvailable"), 0);
        let stat = "17 (a) b (c) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 1234 9 9";
        assert_eq!(stat_rss(stat), Some(1234));
        assert_eq!(stat_rss("17 (a"), None);
    }

    #[test]
    fn the_limits_of_a_container() {
        let v2 = |p: &str| match p {
            "/sys/fs/cgroup/a/b/memory.max" => 1000,
            "/sys/fs/cgroup/a/b/memory.high" => u64::MAX,
            "/sys/fs/cgroup/a/b/memory.current" => 300,
            _ => 0,
        };
        assert_eq!(cgroup("0::/a/b\n", v2), (1000, 300));
        assert_eq!(cgroup("0::/other\n", v2), (0, 0));
        let v1 = |p: &str| match p {
            "/sys/fs/cgroup/memory/d/memory.limit_in_bytes" => 500,
            "/sys/fs/cgroup/memory/d/memory.soft_limit_in_bytes" => i64::MAX as u64 & !0xFFF,
            "/sys/fs/cgroup/memory/d/memory.usage_in_bytes" => 20,
            _ => 0,
        };
        assert_eq!(cgroup("3:cpu:/x\n9:memory:/d\n", v1), (500, 20));
        let info = "MemTotal: 100 kB\nMemAvailable: 50 kB\n";
        let m = memory_of(info, (1000, 300), 0, false);
        assert_eq!((m.available, m.constrained), (700, 1000));
        let m = memory_of(info, (u64::MAX, 300), 0, false);
        assert_eq!((m.available, m.constrained), (50 * 1024, u64::MAX));
        assert_eq!(memory_of(info, (0, 0), 77, false).constrained, 77);
        assert_eq!(memory_of(info, (0, 0), 0, true).available, 0);
    }

    #[test]
    fn the_cpus() {
        let stat = "cpu  9 9 9 9 9 9\ncpu0 1 2 3 4 5 6 7\ncpu2 10 0 0 0 0 0 0\nintr 5\n";
        let key = if cfg!(target_arch = "aarch64") {
            "CPU part\t: 0xd0c"
        } else {
            "model name\t: Neoverse-N1"
        };
        let info = format!("processor\t: 0\n{key}\n\nprocessor\t: 1\nflags: x\n");
        let c = cpus_of(stat, &info, |n| u64::from(n) * 1_000_500);
        assert_eq!(c.len(), 2);
        let first = Cpu {
            model: "Neoverse-N1".into(),
            speed_mhz: 0.0,
            user: 10.0,
            nice: 20.0,
            sys: 30.0,
            idle: 40.0,
            irq: 60.0,
        };
        assert_eq!(c.first(), Some(&first));
        assert_eq!(
            c.get(1).map(|c| (c.model.as_str(), c.speed_mhz)),
            Some(("unknown", 2001.0))
        );
    }
}
