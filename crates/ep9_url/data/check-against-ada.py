#!/usr/bin/env python3
"""Compares the generated IDNA tables with ada-url's table blobs (R38 section 6.2, "Trust in the
generated file"). Run once in phase U2; its output is kept as
docs/research/artifacts/ada-port/u2-table-check.txt.

    python3 -I crates/ep9_url/data/check-against-ada.py <ada400.cpp> <ada411.cpp> <ucd dir> \
        [<tables.rs>]  > docs/research/artifacts/ada-port/u2-table-check.txt

<ada400.cpp> and <ada411.cpp> are ada's src/ada_idna.cpp at tag v4.0.0 and at tag v4.1.1
(`git show <tag>:src/ada_idna.cpp` in an ada-url clone; the checkout of
third_party/ada-url.commit has v4.1.1 only). <ucd dir> holds the Unicode files of
crates/ep9_url/data/fetch-ucd.sh. <tables.rs> defaults to crates/ep9_url/src/idna/tables.rs.

The script inflates each blob (raw DEFLATE, Python zlib), checks its size and CRC-32 against the
constants of the source, and reads the generated tables back from the Rust text (not from the
generator: the committed file is what is checked). Then, per code point, with ada's lookup rules:

    against the v4.0.0 blob (its data is Unicode 17 for these):
        mapping (status and mapping string), ID_Start, ID_Continue    every code point
    against the v4.1.1 blob (Unicode 18 data):
        combining marks, Bidi_Class, CCC, decomposition, composition,
        Joining_Type                                                   every code point assigned
                                                                       in UCD 17
    the raw arrays of each section are compared too (equal or not, for information).
    the order of the generated composition pairs: the second code points of each starter
    strictly increase (the runtime binary-searches them; the compare above sorts them)

Each difference is printed with its explanation. The script reads the UCD files with its own
parser (not the generator's) and checks that the generated value is the UCD value: then the
difference is a Unicode version difference of ada's data. A generated value that is not the UCD
value is a generator bug and counts as unexplained; the last line gives the count. The exit
status is 1 when that count is not 0.

The informational part repeats the v4.0.0 counts of R38 (class K6: the stale sections of the
table data that node ships) against the generated Unicode 17 tables.
"""
import bisect
import hashlib
import pathlib
import re
import struct
import sys
import zlib

SECTIONS = [  # ada's blob sections: name, struct code
    ("idna_stage1", "H"), ("idna_stage2", "H"), ("idna_bool_blocks", "Q"),
    ("idna_utf8_mappings", "B"), ("decomposition_index", "B"), ("decomposition_block", "H"),
    ("decomposition_data", "I"), ("ccc_index", "B"), ("ccc_block", "B"),
    ("composition_index", "B"), ("composition_block", "H"), ("composition_data", "I"),
    ("id_continue_flat", "I"), ("id_start_flat", "I"), ("dir_start", "I"), ("dir_final", "I"),
    ("dir_value", "B"), ("combining_flat", "I"), ("joining_start", "I"),
    ("joining_final", "I"), ("joining_value", "B"),
]
BIDI = ["NONE", "BN", "CS", "ES", "ON", "EN", "L", "R", "NSM", "AL", "AN", "ET", "WS", "RLO",
        "LRO", "PDF", "RLE", "RLI", "FSI", "PDI", "LRI", "B", "S", "LRE"]
JOINING = ["U", "C", "D", "L", "R", "T"]
TOP = 0x110000
unexplained = 0


def out(line=""):
    print(line)


def blob_id(data):
    return hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()


# ---------------------------------------------------------------------------------------------
# ada's blob


class Tables:
    """The sections of one table set, in ada's flat form."""

    def __init__(self, low_end, hi_start, hi_end, sec, rows):
        self.low_end, self.hi_start, self.hi_end = low_end, hi_start, hi_end
        self.s = sec
        self.dcols, self.ccols, self.kcols = rows

    # ada's idna_lookup + the mapping string
    def mapping(self, cp):
        s = self.s
        if cp < self.low_end:
            ref = s["idna_stage1"][cp >> 6]
            if ref & 0x8000:
                bit = (ref & 0x7FFF) * 64 + (cp & 63)
                return "valid" if (s["idna_bool_blocks"][bit >> 6] >> (bit & 63)) & 1 else \
                    "disallowed"
            v = s["idna_stage2"][ref + (cp & 63)]
        elif self.hi_start <= cp < self.hi_end:
            v = 0
        else:
            return "disallowed"
        if v == 0xFFFF:
            return "valid"
        if v == 0xFFFE:
            return "disallowed"
        if v == 0:
            return "ignored"
        u = s["idna_utf8_mappings"]
        end = u.index(0, v)
        return bytes(u[v:end]).decode("utf-8")

    def decomposition(self, cp):
        s = self.s
        base = s["decomposition_index"][cp >> 8] * self.dcols + (cp & 255)
        e0, e1 = s["decomposition_block"][base], s["decomposition_block"][base + 1]
        seq = s["decomposition_data"][e0 >> 2:e1 >> 2]
        return (e0 & 3, tuple(seq)) if seq else (0, ())

    def ccc(self, cp):
        s = self.s
        return s["ccc_block"][s["ccc_index"][cp >> 8] * self.ccols + (cp & 255)]

    def composition_pairs(self, cp):
        """The (second, composite) pairs of the starter cp, in table order."""
        s = self.s
        base = s["composition_index"][cp >> 8] * self.kcols + (cp & 255)
        a, b = s["composition_block"][base], s["composition_block"][base + 1]
        d = s["composition_data"][a:b]
        return [(d[i], d[i + 1]) for i in range(0, len(d), 2)]

    def compositions(self, cp):
        return dict(self.composition_pairs(cp))

    @staticmethod
    def _in(flat, cp):
        lasts = flat[1::2]
        i = bisect.bisect_left(lasts, cp)
        return i < len(lasts) and cp >= flat[2 * i]

    def id_start(self, cp):
        return self._in(self.s["id_start_flat"], cp)

    def id_continue(self, cp):
        return self._in(self.s["id_continue_flat"], cp)

    def combining(self, cp):
        return self._in(self.s["combining_flat"], cp)

    def bidi(self, cp):
        s = self.s
        i = bisect.bisect_left(s["dir_final"], cp)
        ok = i < len(s["dir_start"]) and cp >= s["dir_start"][i]
        return BIDI[s["dir_value"][i]] if ok else "NONE"

    def joining(self, cp):
        s = self.s
        if "joining_start" not in s:
            return None
        i = bisect.bisect_left(s["joining_final"], cp)
        ok = i < len(s["joining_start"]) and cp >= s["joining_start"][i]
        return JOINING[s["joining_value"][i]] if ok else "U"


def ada_tables(path):
    src = path.read_text(encoding="utf-8")
    c = {}
    pattern = r"constexpr (?:size_t|uint32_t|uint16_t) (\w+)\s*=\s*(0x[0-9A-Fa-f]+|\d+)u?;"
    for m in re.finditer(pattern, src):
        c[m.group(1)] = int(m.group(2), 0)
    s = src.index("compressed[] = {")
    e = src.index("};", s)
    blob = bytes(int(x, 16) for x in re.findall(r"0x([0-9a-fA-F]{2})", src[s:e]))
    raw = zlib.decompress(blob, -15)
    facts = {
        "compressed": len(blob), "compressed_const": c["compressed_size"],
        "inflated": len(raw), "inflated_const": c["uncompressed_size"],
        "crc": zlib.crc32(raw), "crc_const": c["uncompressed_crc32"],
        "version": re.search(r"// IDNA\s+(\d+\.\d+\.\d+)", src).group(1),
    }
    if len(blob) != c["compressed_size"] or len(raw) != c["uncompressed_size"] or \
            zlib.crc32(raw) != c["uncompressed_crc32"]:
        sys.exit(f"{path.name}: the blob does not match its size and CRC-32 constants")
    sec = {}
    for name, code in SECTIONS:
        if "off_" + name in c:
            n = c["count_" + name]
            sec[name] = list(struct.unpack_from(f"<{n}{code}", raw, c["off_" + name]))
    t = Tables(c["IDNA_LOW_RANGE_END"], c["IDNA_HIGH_IGNORED_START"], c["IDNA_HIGH_IGNORED_END"],
               sec, (c["decomposition_block_cols"], c["ccc_block_cols"],
                     c["composition_block_cols"]))
    return t, facts


# ---------------------------------------------------------------------------------------------
# The generated tables, read back from the Rust text


def rust_tables(path):
    text = path.read_text(encoding="utf-8")
    consts = {m.group(1): int(m.group(2).replace("_", ""), 0) for m in re.finditer(
        r"pub(?:\(crate\))? const (\w+): (?:u8|u16|u32|usize) = (0x[0-9A-Fa-f_]+|\d+);", text)}
    ver = re.search(r"pub const UNICODE_VERSION: \(u8, u8, u8\) = \((\d+), (\d+), (\d+)\);", text)
    enums = {}
    for m in re.finditer(r"pub\(crate\) enum (\w+) \{(.*?)\n\}", text, re.S):
        enums[m.group(1)] = {v.group(1): int(v.group(2)) for v in
                             re.finditer(r"\n\s+(\w+) = (\d+),", m.group(2))}
    alias = {a.group(2): a.group(1) for a in re.finditer(r"use (\w+) as (\w+);", text)}

    def static(name):
        m = re.search(r"pub\(crate\) static " + name + r": ([^=]+) = (.*?);\n", text, re.S)
        if not m:
            sys.exit(f"tables.rs: no static {name}")
        return m.group(1).strip(), m.group(2)

    def numbers(body):
        return [int(x.replace("_", ""), 0) for x in re.findall(r"0x[0-9A-Fa-f_]+|\d+", body)]

    sec = {}
    flat1 = {"idna_stage1": "IDNA_STAGE1", "idna_stage2": "IDNA_STAGE2",
             "idna_bool_blocks": "IDNA_BOOL_BLOCKS", "decomposition_index": "DECOMPOSITION_INDEX",
             "decomposition_data": "DECOMPOSITION_DATA", "ccc_index": "CCC_INDEX",
             "composition_index": "COMPOSITION_INDEX", "composition_data": "COMPOSITION_DATA",
             "dir_start": "DIR_START", "dir_final": "DIR_FINAL",
             "joining_start": "JOINING_START", "joining_final": "JOINING_FINAL",
             # [[u32; 2]] pairs and [[T; COLS]] rows read flat, as ada stores them
             "id_continue_flat": "ID_CONTINUE", "id_start_flat": "ID_START",
             "combining_flat": "COMBINING_RANGES"}
    for key, name in flat1.items():
        ty, body = static(name)
        if ty.startswith("&[[u32; 2]]"):
            body = body.replace("[u32; 2]", "")
        sec[key] = numbers(body.replace(ty, ""))
    for key, name, cols in (("decomposition_block", "DECOMPOSITION_BLOCK",
                             "DECOMPOSITION_BLOCK_COLS"),
                            ("ccc_block", "CCC_BLOCK", "CCC_BLOCK_COLS"),
                            ("composition_block", "COMPOSITION_BLOCK", "COMPOSITION_BLOCK_COLS")):
        _, body = static(name)
        values = numbers(body)
        if len(values) % consts[cols]:
            sys.exit(f"tables.rs: {name} is not whole rows")
        sec[key] = values
    for key, name, enum in (("dir_value", "DIR_VALUE", "Direction"),
                            ("joining_value", "JOINING_VALUE", "JoiningType")):
        _, body = static(name)
        values = []
        for a, v in re.findall(r"(\w+)::(\w+)", body):
            if alias.get(a, a) != enum:
                sys.exit(f"tables.rs: {name} holds {a}::{v}")
            values.append(enums[enum][v])
        sec[key] = values
    _, body = static("IDNA_UTF8_MAPPINGS")
    lit = re.fullmatch(r'b"(.*)"', body.strip(), re.S).group(1)
    lit = re.sub(r"\\\n\s*", "", lit)
    data = bytearray()
    i = 0
    while i < len(lit):
        ch = lit[i]
        if ch != "\\":
            data.append(ord(ch))
            i += 1
        elif lit[i + 1] == "0":
            data.append(0)
            i += 2
        elif lit[i + 1] == "x":
            data.append(int(lit[i + 2:i + 4], 16))
            i += 4
        elif lit[i + 1] in "\\\"":
            data.append(ord(lit[i + 1]))
            i += 2
        else:
            sys.exit(f"tables.rs: unknown escape {lit[i:i + 2]!r}")
    sec["idna_utf8_mappings"] = list(data)
    # ada's enum orders must be the generated ones
    if list(enums["Direction"]) != [b.capitalize() for b in BIDI] or \
            list(enums["JoiningType"]) != JOINING:
        sys.exit("tables.rs: the Direction or JoiningType order is not ada's")
    t = Tables(consts["IDNA_LOW_RANGE_END"], consts["IDNA_HIGH_IGNORED_START"],
               consts["IDNA_HIGH_IGNORED_END"], sec,
               (consts["DECOMPOSITION_BLOCK_COLS"], consts["CCC_BLOCK_COLS"],
                consts["COMPOSITION_BLOCK_COLS"]))
    return t, ".".join(ver.groups()), text


# ---------------------------------------------------------------------------------------------
# The UCD, read again (an own parser, for the explanations)


def ucd_lines(path):
    with open(path, encoding="utf-8") as f:
        for line in f:
            body = line.split("#", 1)[0].strip()
            if body:
                yield [x.strip() for x in body.split(";")]


def span(field):
    lo, _, hi = field.partition("..")
    return int(lo, 16), int(hi or lo, 16)


class Ucd:
    def __init__(self, d):
        self.rows = {}
        first = None
        for f in ucd_lines(d / "UnicodeData.txt"):
            cp = int(f[0], 16)
            if f[1].endswith(", First>"):
                first = cp
                continue
            lo = first if f[1].endswith(", Last>") else cp
            for c in range(lo, cp + 1):
                self.rows[c] = f
            first = None
        self.idna = {}
        for f in ucd_lines(d / "IdnaMappingTable.txt"):
            lo, hi = span(f[0])
            for c in range(lo, hi + 1):
                self.idna[c] = f
        self.joining = {}
        for f in ucd_lines(d / "DerivedJoiningType.txt"):
            lo, hi = span(f[0])
            for c in range(lo, hi + 1):
                self.joining[c] = f[1]
        self.fce = set()
        for f in ucd_lines(d / "DerivedNormalizationProps.txt"):
            if f[1] == "Full_Composition_Exclusion":
                lo, hi = span(f[0])
                self.fce.update(range(lo, hi + 1))
        self.props = {}
        for f in ucd_lines(d / "DerivedCoreProperties.txt"):
            if f[1] in ("ID_Start", "ID_Continue"):
                lo, hi = span(f[0])
                self.props.setdefault(f[1], set()).update(range(lo, hi + 1))

    def assigned(self, cp):
        return cp in self.rows

    def mapping(self, cp):
        f = self.idna[cp]
        if f[1] in ("valid", "deviation"):
            return "valid"
        if f[1] in ("disallowed", "ignored"):
            return f[1]
        return "".join(chr(int(x, 16)) for x in f[2].split())

    def bidi(self, cp):
        return self.rows[cp][4] if cp in self.rows else "NONE"

    def ccc(self, cp):
        return int(self.rows[cp][3]) if cp in self.rows else 0

    def combining(self, cp):
        return cp in self.rows and self.rows[cp][2] in ("Mn", "Mc", "Me")

    def joining_type(self, cp):
        short = {"Join_Causing": "C", "Dual_Joining": "D", "Left_Joining": "L",
                 "Right_Joining": "R", "Transparent": "T", "Non_Joining": "U"}
        v = self.joining.get(cp, "U")
        return short.get(v, v)

    def _one(self, cp):
        f = self.rows.get(cp)
        if not f or not f[5]:
            return None, None
        parts = f[5].split()
        tag = parts[0].startswith("<")
        return tag, [int(x, 16) for x in (parts[1:] if tag else parts)]

    def _full(self, cp, compat):
        tag, one = self._one(cp)
        if one is None or (tag and not compat):
            return [cp]
        return [x for c in one for x in self._full(c, compat)]

    def decomposition(self, cp):
        tag, one = self._one(cp)
        if one is None:
            return (0, ())
        if tag:
            return (1, tuple(self._full(cp, True)))
        nfd = self._full(cp, False)
        return (2 if self._full(cp, True) != nfd else 0, tuple(nfd))


# ---------------------------------------------------------------------------------------------


def u(cp):
    return f"U+{cp:04X}"


def fmt_mapping(v):
    if v in ("valid", "disallowed", "ignored"):
        return v
    return "mapped to " + " ".join(u(ord(c)) for c in v)


def fmt_decomposition(v):
    return f"flags {v[0]} [{' '.join(u(c) for c in v[1])}]"


def fmt_pairs(v):
    return "[" + ", ".join(f"{u(s)} -> {u(k)}" for s, k in v) + "]"


def compare(title, cps, ours, theirs, ucd_value, ucd, fmt=str, limit=40):
    """Per code point compare; every difference is explained by the UCD read or counted."""
    global unexplained
    diffs = [cp for cp in cps if ours(cp) != theirs(cp)]
    bad = [cp for cp in diffs if ours(cp) != ucd_value(cp)]
    unexplained += len(bad)
    out(f"  {title}: {len(diffs)} code points differ"
        + (f"; {len(bad)} of them are not the UCD value (GENERATOR BUG)" if bad else ""))
    for cp in diffs[:limit]:
        tag = "GENERATOR BUG: not the UCD value" if cp in bad else "generated = the UCD value"
        name = ucd.rows[cp][1] if cp in ucd.rows else "unassigned"
        out(f"    {u(cp)} {name}: generated {fmt(ours(cp))}, ada {fmt(theirs(cp))} ({tag})")
    if len(diffs) > limit:
        more = len([cp for cp in bad if cp not in diffs[:limit]])
        out(f"    ... and {len(diffs) - limit} more ({more} of them not the UCD value)")
    return diffs


def pair_order(title, t):
    """Counts the starters whose second code points do not strictly increase (unsorted or
    repeated): ada's compose and normalize.rs search_pairs binary-search them."""
    global unexplained
    bad = []
    for cp in range(TOP):
        seconds = [s for s, _ in t.composition_pairs(cp)]
        if any(a >= b for a, b in zip(seconds, seconds[1:])):
            bad.append(cp)
    unexplained += len(bad)
    out(f"  {title}: {len(bad)} starters out of order" + (" (GENERATOR BUG)" if bad else ""))
    for cp in bad[:40]:
        out(f"    {u(cp)}: {fmt_pairs(t.composition_pairs(cp))}")
    return bad


def raw_line(name, ours, theirs):
    same = ours == theirs
    out(f"    {name:<22} {'equal' if same else 'differs'}  "
        f"(generated {len(ours)}, ada {len(theirs)})")


def main():
    args = sys.argv[1:]
    if len(args) not in (3, 4):
        sys.exit("usage: check-against-ada.py <ada400.cpp> <ada411.cpp> <ucd dir> [<tables.rs>]")
    p400, p411, d = pathlib.Path(args[0]), pathlib.Path(args[1]), pathlib.Path(args[2])
    here = pathlib.Path(__file__).resolve().parent
    tpath = pathlib.Path(args[3]) if len(args) == 4 else here.parent / "src" / "idna" / "tables.rs"
    a400, f400 = ada_tables(p400)
    a411, f411 = ada_tables(p411)
    gen, ver, text = rust_tables(tpath)
    ucd = Ucd(d)

    out("check-against-ada.py: the generated IDNA tables against ada-url's table blobs")
    out("(R38 section 6.2, \"Trust in the generated file\"; a run of phase U2)")
    out()
    out("Inputs")
    out(f"  crates/ep9_url/src/idna/tables.rs  sha256 {hashlib.sha256(text.encode()).hexdigest()}"
        f"  (UNICODE_VERSION {ver})")
    for tag, p, f in (("v4.0.0", p400, f400), ("v4.1.1", p411, f411)):
        out(f"  ada {tag} src/ada_idna.cpp  git blob {blob_id(p.read_bytes())}  (tables say IDNA "
            f"{f['version']})")
        out(f"    blob {f['compressed']} B raw DEFLATE -> {f['inflated']} B, CRC-32 "
            f"0x{f['crc']:08X}: equal to the source constants")
    for name in ("UnicodeData.txt", "IdnaMappingTable.txt", "DerivedNormalizationProps.txt",
                 "DerivedCoreProperties.txt", "DerivedJoiningType.txt"):
        out(f"  {name:<30} sha256 {hashlib.sha256((d / name).read_bytes()).hexdigest()}"
            "  (read by this script's own parser)")
    every = range(TOP)
    assigned = [cp for cp in every if ucd.assigned(cp)]
    out(f"  code points assigned in UCD {ver} (UnicodeData.txt, ranges filled): {len(assigned)}")
    out()

    out("1. Against the v4.0.0 blob, every code point U+0000..U+10FFFF")
    out("   (ada v4.0.0 says IDNA 17.0.0: its mapping and identifier sections are Unicode 17)")
    out("  raw arrays:")
    for key in ("idna_stage1", "idna_stage2", "idna_bool_blocks", "idna_utf8_mappings",
                "id_start_flat", "id_continue_flat"):
        raw_line(key, gen.s[key], a400.s[key])
    out(f"    IDNA_LOW_RANGE_END     generated 0x{gen.low_end:05X}, ada v4.0.0 0x{a400.low_end:05X}"
        f", ada v4.1.1 0x{a411.low_end:05X}")
    out(f"    high ignored run       generated {u(gen.hi_start)}..{u(gen.hi_end - 1)}, ada v4.0.0 "
        f"{u(a400.hi_start)}..{u(a400.hi_end - 1)}")
    out("  per code point:")
    compare("mapping (status, mapping string)", every, gen.mapping, a400.mapping, ucd.mapping,
            ucd, fmt_mapping)
    compare("ID_Start", every, gen.id_start, a400.id_start, lambda c: c in ucd.props["ID_Start"],
            ucd)
    compare("ID_Continue", every, gen.id_continue, a400.id_continue,
            lambda c: c in ucd.props["ID_Continue"], ucd)
    out()

    out(f"2. Against the v4.1.1 blob, the {len(assigned)} code points assigned in UCD {ver}")
    out("   (ada v4.1.1 says IDNA 18.0.0: a difference is a property that Unicode 18 changed, if")
    out("   the generated value is the UCD 17 value)")
    out("  raw arrays (they differ where Unicode 18 added code points):")
    for key in ("combining_flat", "dir_start", "dir_final", "dir_value", "ccc_index", "ccc_block",
                "decomposition_index", "decomposition_block", "decomposition_data",
                "composition_index", "composition_block", "composition_data", "joining_start",
                "joining_final", "joining_value"):
        raw_line(key, gen.s[key], a411.s[key])
    out("  per code point:")
    compare("combining mark (gc M)", assigned, gen.combining, a411.combining, ucd.combining,
            ucd)
    compare("Bidi_Class", assigned, gen.bidi, a411.bidi, ucd.bidi, ucd)
    compare("Canonical_Combining_Class", assigned, gen.ccc, a411.ccc, ucd.ccc, ucd)
    compare("decomposition (flags, full decomposition)", assigned, gen.decomposition,
            a411.decomposition, ucd.decomposition, ucd, fmt_decomposition)
    compare("Joining_Type", assigned, gen.joining, a411.joining, ucd.joining_type, ucd)
    # Composition: the pairs of a starter whose second code point and composite are assigned in
    # UCD 17 too (a pair with a Unicode 18 code point cannot be in the generated table).
    def pairs17(t):
        return lambda cp: tuple(sorted((s, k) for s, k in t.compositions(cp).items()
                                       if ucd.assigned(s) and ucd.assigned(k)))
    ucd_pairs = {}
    for c, f in ucd.rows.items():
        tag, one = ucd._one(c)
        if one and not tag and len(one) == 2 and c not in ucd.fce:
            ucd_pairs.setdefault(one[0], []).append((one[1], c))
    compare("composition (the pairs of each starter)", assigned, pairs17(gen), pairs17(a411),
            lambda cp: tuple(sorted(ucd_pairs.get(cp, []))), ucd, fmt_pairs)
    # The compare above sorts the pairs, so it cannot see their order; the runtime needs it.
    pair_order("composition pair order (the generated second code points of each starter "
               "strictly increase), every code point", gen)
    out()

    out("3. For information: the v4.0.0 blob against the generated Unicode 17 tables")
    out(f"   (R38 class K6: the sections of the data in node's ada 4.0.0 that are older than")
    out(f"   Unicode 17; code points assigned in UCD {ver})")
    marks = [cp for cp in assigned if gen.combining(cp) and not a400.combining(cp)]
    out(f"  combining marks missing in v4.0.0: {len(marks)} "
        f"(in v4.0.0 and not generated: "
        f"{sum(1 for cp in assigned if a400.combining(cp) and not gen.combining(cp))})")
    out(f"  Bidi_Class NONE in v4.0.0: "
        f"{sum(1 for cp in assigned if a400.bidi(cp) == 'NONE' and gen.bidi(cp) != 'NONE')}; "
        f"other Bidi_Class differences: "
        f"{sum(1 for cp in assigned if a400.bidi(cp) not in ('NONE', gen.bidi(cp)))}")
    out(f"  CCC 0 in v4.0.0, not 0 generated: "
        f"{sum(1 for cp in assigned if a400.ccc(cp) == 0 and gen.ccc(cp) != 0)}; "
        f"other CCC differences: "
        f"{sum(1 for cp in assigned if a400.ccc(cp) not in (0, gen.ccc(cp)))}")
    nodec = [cp for cp in assigned if gen.decomposition(cp)[0] != 1 and gen.decomposition(cp)[1]
             and not a400.decomposition(cp)[1]]
    other = [cp for cp in assigned
             if a400.decomposition(cp)[1] and a400.decomposition(cp) != gen.decomposition(cp)]
    out(f"  canonical decomposition missing in v4.0.0: {len(nodec)}; other decomposition "
        f"differences: {len(other)}")
    out()
    out(f"Unexplained differences: {unexplained}")
    sys.exit(1 if unexplained else 0)


if __name__ == "__main__":
    main()
