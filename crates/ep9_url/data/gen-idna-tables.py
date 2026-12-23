#!/usr/bin/env python3
"""Writes crates/ep9_url/src/idna/tables.rs, the IDNA tables of the URL parser, from Unicode files.

    python3 -I crates/ep9_url/data/gen-idna-tables.py <dir> > crates/ep9_url/src/idna/tables.rs
    python3 -I crates/ep9_url/data/gen-idna-tables.py <dir> --check

<dir> holds the 6 input files of one Unicode version (crates/ep9_url/data/fetch-ucd.sh <dir>
fetches them from https://www.unicode.org/Public/<version>/ and checks their sha256 pins):

    IdnaMappingTable.txt           idna/            UTS 46 status and mapping
    UnicodeData.txt                ucd/             General_Category, ccc, Bidi_Class, decomposition
    DerivedNormalizationProps.txt  ucd/             Full_Composition_Exclusion, NFC_Quick_Check
    DerivedCoreProperties.txt      ucd/             ID_Start, ID_Continue
    DerivedBidiClass.txt           ucd/extracted/   Bidi_Class (checked against UnicodeData.txt)
    DerivedJoiningType.txt         ucd/extracted/   Joining_Type

The version line of each file that has one must agree. UnicodeData.txt has none, so the output
header names the sha256 of every input, and --check compares the whole file. The output is the
same for the same files.

The output has the table layout of ada-url v4.1.1 (src/ada_idna.cpp: the sections of its DEFLATE
blob and the constants of its mapping_tables.cpp), as Rust statics: no blob, no inflater, no
lazy init (docs/research/38-ada-url-port.md, R38 section 6). ada's own generator scripts are not
in the ada repository, so this is ep9 code; crates/ep9_url/data/check-against-ada.py compares its
output with ada's blobs (R38 section 6.2, "Trust in the generated file").

Sections (ada's names; the per-code-point meaning is the one ada's lookup code reads):

- Mapping (UTS 46 with Transitional_Processing=false, as the URL Standard sets it: a deviation
  code point is valid). A two-stage table for the code points below IDNA_LOW_RANGE_END: one stage1
  entry per block of 64 code points. A block whose code points are all valid or disallowed is a
  "bool" block: stage1 = IDNA_BOOL_FLAG | the index of one u64 word (bit i = code point i of the
  block is valid). Other blocks are "mixed": stage1 = the offset of 64 stage2 entries, each
  IDNA_VALID, IDNA_DISALLOWED, IDNA_IGNORED (0, the empty string) or the offset of a NUL-ended
  UTF-8 string in IDNA_UTF8_MAPPINGS. Words, blocks and strings are kept once, in code point
  order of their first use. Above IDNA_LOW_RANGE_END one run of ignored code points
  (IDNA_HIGH_IGNORED_START .. IDNA_HIGH_IGNORED_END) is ignored and every other code point is
  disallowed; the generator fails when the data does not have that form.
- Normalization (the 3-stage layout ada keeps from uni-algo): an index of 4352 bytes (one per
  256 code points) into deduplicated rows. Decomposition row entry = (offset << 2) | flags into
  DECOMPOSITION_DATA, 257 columns (column c + 1 ends code point c): flag 1 = a compatibility
  decomposition (the data is the full NFKD), else the data is the full canonical decomposition
  and flag 2 says that the NFKD differs from it. CCC rows hold the class. Composition row entry =
  the offset into COMPOSITION_DATA of the (second, composite) pairs of a starter, sorted by the
  second code point (the primary composites: a canonical decomposition of 2 code points that is
  not Full_Composition_Exclusion). Both data arrays start with one 0. A block with no
  decomposition (or no starter) gets the shared zero row; other rows hold absolute offsets.
  One table that ada has not (step S6 of the URL parser): NFC_QUICK, the same index into rows of
  256 bits, bit = the code point has NFC_Quick_Check Yes and class 0. A string of such code
  points is in NFC (UAX #15, "Detecting Normalization Forms").
- Identifier: one [first, last] pair per ID_Start or ID_Continue line, sorted.
- Validity: the General_Category M ranges (Mn, Mc, Me), merged; Bidi_Class ranges of the
  assigned code points (UnicodeData.txt; an unassigned code point has none, ada's NONE), merged;
  Joining_Type ranges (every value but U), merged.

Every table-derived constant is written here (R38 section 6.2, critic FIDELITY-2): the logic
source holds no number of a table header, and table sizes are .len() of the statics. The output
also holds const asserts on the layout facts the lookup code relies on.
"""
import difflib
import hashlib
import pathlib
import re
import sys

UNICODE_MAX = 0x10FFFF
BLOCK_BITS = 6
BLOCK_SIZE = 1 << BLOCK_BITS
VALID = 0xFFFF
DISALLOWED = 0xFFFE
IGNORED = 0x0000
BOOL_FLAG = 0x8000

# ada's `enum direction` (validity.cpp; "keep in sync with BIDI_CLASSES in
# scripts/unicode_data_table.py"): the value of a class is its index. NONE = no range.
BIDI_CLASSES = ["NONE", "BN", "CS", "ES", "ON", "EN", "L", "R", "NSM", "AL", "AN", "ET", "WS",
                "RLO", "LRO", "PDF", "RLE", "RLI", "FSI", "PDI", "LRI", "B", "S", "LRE"]
# The long names of DerivedBidiClass.txt.
BIDI_LONG = {
    "Arabic_Letter": "AL", "Arabic_Number": "AN", "Paragraph_Separator": "B",
    "Boundary_Neutral": "BN", "Common_Separator": "CS", "European_Number": "EN",
    "European_Separator": "ES", "European_Terminator": "ET", "First_Strong_Isolate": "FSI",
    "Left_To_Right": "L", "Left_To_Right_Embedding": "LRE", "Left_To_Right_Isolate": "LRI",
    "Left_To_Right_Override": "LRO", "Nonspacing_Mark": "NSM", "Other_Neutral": "ON",
    "Pop_Directional_Format": "PDF", "Pop_Directional_Isolate": "PDI", "Right_To_Left": "R",
    "Right_To_Left_Embedding": "RLE", "Right_To_Left_Isolate": "RLI",
    "Right_To_Left_Override": "RLO", "Segment_Separator": "S", "White_Space": "WS",
}
# ada's `enum class joining_type` (validity.cpp): code points without a range are U.
JOINING_TYPES = ["U", "C", "D", "L", "R", "T"]

INPUTS = [
    "IdnaMappingTable.txt",
    "UnicodeData.txt",
    "DerivedNormalizationProps.txt",
    "DerivedCoreProperties.txt",
    "DerivedBidiClass.txt",
    "DerivedJoiningType.txt",
]

OUTPUT = pathlib.Path(__file__).resolve().parent.parent / "src" / "idna" / "tables.rs"
WIDTH = 100


def die(msg):
    sys.exit(f"gen-idna-tables.py: {msg}")


def version(path):
    """The Unicode version of a file: `# Name-X.Y.Z.txt` on line 1 or `# Version: X.Y.Z` in the
    header; None for a file with neither (UnicodeData.txt)."""
    with open(path, encoding="utf-8") as f:
        head = [f.readline() for _ in range(12)]
    m = re.match(r"# \S+-(\d+\.\d+\.\d+)\.txt", head[0])
    if m:
        return m.group(1)
    for line in head:
        m = re.match(r"# Version: (\d+\.\d+\.\d+)\s*$", line)
        if m:
            return m.group(1)
    return None


def data_lines(path):
    """The fields of each data line (comments and blank lines dropped)."""
    with open(path, encoding="utf-8") as f:
        for line in f:
            body = line.split("#", 1)[0].strip()
            if body:
                yield [x.strip() for x in body.split(";")]


def cp_range(field):
    if ".." in field:
        lo, hi = (int(x, 16) for x in field.split(".."))
    else:
        lo = hi = int(field, 16)
    if not 0 <= lo <= hi <= UNICODE_MAX:
        die(f"bad code point range {field}")
    return lo, hi


def unicode_data(path):
    """UnicodeData.txt: code point -> (gc, ccc, bidi, decomposition field), with the First/Last
    range pairs filled in."""
    out = {}
    first = None
    for f in data_lines(path):
        cp = int(f[0], 16)
        row = (f[2], int(f[3]), f[4], f[5])
        if f[1].endswith(", First>"):
            first = (cp, row)
            continue
        if f[1].endswith(", Last>"):
            if first is None or first[1] != row:
                die(f"UnicodeData.txt: a Last line without its First line at {f[0]}")
            for c in range(first[0], cp + 1):
                out[c] = row
            first = None
            continue
        out[cp] = row
    return out


def merge(ranges):
    """Sorted (first, last, value) ranges -> adjacent ranges of one value merged."""
    out = []
    for lo, hi, v in sorted(ranges):
        if out and out[-1][2] == v and out[-1][1] + 1 == lo:
            out[-1] = (out[-1][0], hi, v)
        else:
            if out and lo <= out[-1][1]:
                die(f"overlapping ranges at U+{lo:04X}")
            out.append((lo, hi, v))
    return out


def runs(cps):
    """A sorted list of code points -> (first, last) runs."""
    out = []
    for c in cps:
        if out and out[-1][1] + 1 == c:
            out[-1][1] = c
        else:
            out.append([c, c])
    return [tuple(r) for r in out]


# ---------------------------------------------------------------------------------------------
# Mapping


def mapping_tables(path):
    status = [None] * (UNICODE_MAX + 1)
    for f in data_lines(path):
        lo, hi = cp_range(f[0])
        kind = f[1]
        if kind in ("valid", "deviation"):
            # Transitional_Processing=false (the URL Standard): a deviation is valid.
            value = VALID
        elif kind == "disallowed":
            value = DISALLOWED
        elif kind == "ignored":
            value = IGNORED
        elif kind == "mapped":
            if len(f) < 3 or not f[2]:
                die(f"IdnaMappingTable.txt: a mapped line without a mapping at {f[0]}")
            value = "".join(chr(int(x, 16)) for x in f[2].split())
        else:
            die(f"IdnaMappingTable.txt: unknown status {kind!r} at {f[0]} (the layout knows "
                "valid, deviation, mapped, ignored, disallowed)")
        for c in range(lo, hi + 1):
            if status[c] is not None:
                die(f"IdnaMappingTable.txt: U+{c:04X} has 2 lines")
            status[c] = value
    missing = [c for c in range(UNICODE_MAX + 1) if status[c] is None]
    if missing:
        die(f"IdnaMappingTable.txt: no line for U+{missing[0]:04X}")

    # The high range: above the last block that holds a code point that is not disallowed, one
    # run of ignored code points, every other code point disallowed (ada's 2 bounds).
    high = [c for c in range(UNICODE_MAX + 1) if status[c] == IGNORED and c >= 0x10000]
    ignored_runs = runs(high)
    if not ignored_runs:
        die("IdnaMappingTable.txt: no ignored run above the BMP")
    hi_start, hi_last = ignored_runs[-1]
    hi_end = hi_last + 1
    last = max(c for c in range(hi_start) if status[c] != DISALLOWED)
    low_end = (last // BLOCK_SIZE + 1) * BLOCK_SIZE
    if low_end > hi_start:
        die("IdnaMappingTable.txt: the low table reaches the high ignored run")
    for c in range(low_end, UNICODE_MAX + 1):
        want = IGNORED if hi_start <= c < hi_end else DISALLOWED
        if status[c] != want:
            die(f"IdnaMappingTable.txt: U+{c:04X} above the low table is neither in the ignored "
                "run nor disallowed")

    stage1, stage2, words, utf8 = [], [], [], bytearray(b"\0")
    word_ix, block_ix, string_ix = {}, {}, {"": IGNORED}
    for b in range(low_end // BLOCK_SIZE):
        block = status[b * BLOCK_SIZE:(b + 1) * BLOCK_SIZE]
        if all(v in (VALID, DISALLOWED) for v in block):
            word = sum(1 << i for i, v in enumerate(block) if v == VALID)
            if word not in word_ix:
                word_ix[word] = len(words)
                words.append(word)
            stage1.append(BOOL_FLAG | word_ix[word])
            continue
        entries = []
        for v in block:
            if isinstance(v, str):
                if v not in string_ix:
                    string_ix[v] = len(utf8)
                    utf8 += v.encode("utf-8") + b"\0"
                v = string_ix[v]
            entries.append(v)
        key = tuple(entries)
        if key not in block_ix:
            block_ix[key] = len(stage2)
            stage2.extend(entries)
        stage1.append(block_ix[key])
    if len(words) >= BOOL_FLAG or len(stage2) >= BOOL_FLAG:
        die("the mapping tables pass the 15-bit stage1 reference")
    if len(utf8) >= DISALLOWED:
        die("the UTF-8 mapping strings pass the 16-bit offset")
    return {
        "low_end": low_end, "hi_start": hi_start, "hi_end": hi_end,
        "stage1": stage1, "stage2": stage2, "words": words, "utf8": bytes(utf8),
    }


# ---------------------------------------------------------------------------------------------
# Normalization


def normalization_tables(ud, fce):
    canonical, compat = {}, {}
    for cp, (_, _, _, dec) in ud.items():
        if not dec:
            continue
        parts = dec.split()
        if parts[0].startswith("<"):
            compat[cp] = [int(x, 16) for x in parts[1:]]
        else:
            canonical[cp] = [int(x, 16) for x in parts]

    def full(cp, with_compat):
        one = canonical.get(cp)
        if one is None and with_compat:
            one = compat.get(cp)
        if one is None:
            return [cp]
        return [x for c in one for x in full(c, with_compat)]

    data = [0]
    rows, row_ix, index = [], {}, []
    for blk in range(0x110000 >> 8):
        row = []
        for cp in range(blk << 8, (blk + 1) << 8):
            if cp in compat:
                flags, seq = 1, full(cp, True)
            elif cp in canonical:
                seq = full(cp, False)
                flags = 2 if full(cp, True) != seq else 0
            else:
                flags, seq = 0, []
            row.append((len(data) << 2) | flags)
            data.extend(seq)
        row.append(len(data) << 2)
        if len(set(row)) == 1:
            row = [0] * len(row)  # a block with no decomposition: the shared zero row
        key = tuple(row)
        if key not in row_ix:
            row_ix[key] = len(rows)
            rows.append(row)
        index.append(row_ix[key])
    if (len(data) << 2) > 0xFFFF:
        die("the decomposition data passes the 14-bit offset")
    decomposition = (index, rows, data)

    rows, row_ix, index = [], {}, []
    for blk in range(0x110000 >> 8):
        row = tuple(ud.get(cp, ("", 0))[1] for cp in range(blk << 8, (blk + 1) << 8))
        if row not in row_ix:
            row_ix[row] = len(rows)
            rows.append(list(row))
        index.append(row_ix[row])
    ccc = (index, rows)

    pairs = {}
    for cp, seq in canonical.items():
        if len(seq) == 2 and cp not in fce:
            pairs.setdefault(seq[0], []).append((seq[1], cp))
    data = [0]
    rows, row_ix, index = [], {}, []
    for blk in range(0x110000 >> 8):
        row = []
        for cp in range(blk << 8, (blk + 1) << 8):
            row.append(len(data))
            for second, composite in sorted(pairs.get(cp, [])):
                data.extend((second, composite))
        row.append(len(data))
        if len(set(row)) == 1:
            row = [0] * len(row)  # a block with no starter: the shared zero row
        key = tuple(row)
        if key not in row_ix:
            row_ix[key] = len(rows)
            rows.append(row)
        index.append(row_ix[key])
    if len(data) > 0xFFFF:
        die("the composition data passes the 16-bit offset")
    composition = (index, rows, data)

    for name, (ix, rws, *_) in (("decomposition", decomposition), ("ccc", ccc),
                                ("composition", composition)):
        if len(rws) > 256:
            die(f"the {name} rows pass the 8-bit index")
    return decomposition, ccc, composition


def nfc_quick_table(ud, path):
    """The index and the rows of NFC_QUICK (8 words of 32 bits each): the code points with
    NFC_Quick_Check Yes (no line in DerivedNormalizationProps.txt) and combining class 0."""
    slow = {cp for cp, (_, ccc, _, _) in ud.items() if ccc}
    lines = [f for f in data_lines(path) if f[1] == "NFC_QC"]
    if not lines or any(len(f) != 3 or f[2] not in ("N", "M") for f in lines):
        die("DerivedNormalizationProps.txt: no NFC_QC line, or one that is not N or M")
    for f in lines:
        lo, hi = cp_range(f[0])
        slow.update(range(lo, hi + 1))
    rows, row_ix, index = [], {}, []
    for blk in range(0x110000 >> 8):
        row = tuple(sum(((blk << 8) + word * 32 + bit not in slow) << bit for bit in range(32))
                    for word in range(8))
        if row not in row_ix:
            row_ix[row] = len(rows)
            rows.append(row)
        index.append(row_ix[row])
    if len(rows) > 256:
        die("the NFC quick rows pass the 8-bit index")
    return index, rows


# ---------------------------------------------------------------------------------------------
# Identifier and validity


def property_lines(path, prop):
    return sorted(cp_range(f[0]) for f in data_lines(path) if f[1] == prop)


def bidi_ranges(ud, derived_path):
    derived = {}
    for f in data_lines(derived_path):
        lo, hi = cp_range(f[0])
        cls = BIDI_LONG.get(f[1], f[1])
        if cls not in BIDI_CLASSES:
            die(f"DerivedBidiClass.txt: unknown class {f[1]!r}")
        for c in range(lo, hi + 1):
            derived[c] = cls
    ranges = []
    for cp, (_, _, cls, _) in ud.items():
        if cls not in BIDI_CLASSES or cls == "NONE":
            die(f"UnicodeData.txt: unknown Bidi_Class {cls!r} at U+{cp:04X}")
        # Missing values (@missing) are not data lines: an assigned code point must have one.
        if derived.get(cp, "L") != cls:
            die(f"U+{cp:04X}: Bidi_Class {cls} in UnicodeData.txt, "
                f"{derived.get(cp, 'L')} in DerivedBidiClass.txt")
        ranges.append((cp, cp, BIDI_CLASSES.index(cls)))
    return merge(ranges)


def joining_ranges(path):
    ranges = []
    long_names = {"Join_Causing": "C", "Dual_Joining": "D", "Left_Joining": "L",
                  "Right_Joining": "R", "Transparent": "T", "Non_Joining": "U"}
    for f in data_lines(path):
        lo, hi = cp_range(f[0])
        jt = long_names.get(f[1], f[1])
        if jt not in JOINING_TYPES:
            die(f"DerivedJoiningType.txt: unknown type {f[1]!r}")
        if jt != "U":
            ranges.append((lo, hi, JOINING_TYPES.index(jt)))
    return merge(ranges)


def combining_ranges(ud):
    return runs(sorted(cp for cp, row in ud.items() if row[0] in ("Mn", "Mc", "Me")))


# ---------------------------------------------------------------------------------------------
# Output


def wrap(items, indent=4, width=WIDTH, sep=", ", end=","):
    """Items on lines of at most `width` columns."""
    lines, cur = [], ""
    pad = " " * indent
    for it in items:
        piece = it + end if not cur else sep + it + end
        if cur and len(pad) + len(cur) - len(end) + len(piece) > width:
            lines.append(pad + cur)
            cur = it + end
        else:
            cur = cur[:-len(end)] + piece if cur else piece
    if cur:
        lines.append(pad + cur)
    return lines


def hexs(values, digits=4):
    return [f"0x{v:0{digits}X}" for v in values]


def decs(values):
    return [str(v) for v in values]


def byte_string(data, indent=4, width=WIDTH):
    """A Rust byte string literal over several lines (a `\\` at the end of a line skips the
    line break and the indent of the next line)."""
    tokens = []
    for i, b in enumerate(data):
        if b == 0:
            # `\0` before a digit reads as an octal escape (clippy::octal_escapes)
            nxt = data[i + 1] if i + 1 < len(data) else None
            tokens.append("\\x00" if nxt is not None and 0x30 <= nxt <= 0x39 else "\\0")
        elif 0x20 <= b < 0x7F and b not in (0x22, 0x5C):
            tokens.append(chr(b))
        else:
            tokens.append(f"\\x{b:02X}")
    pad = " " * indent
    limit = width - len(pad) - 1  # the line ends with `\`
    chunks, cur = [], ""
    for t in tokens:
        if len(cur) + len(t) > limit:
            chunks.append(cur)
            cur = ""
        # The line break skips the white space at the start of the next line: escape a space
        # there.
        cur += "\\x20" if not cur and t == " " else t
    chunks.append(cur)
    # The first line starts the literal, each line but the last ends with `\`.
    lines = ["b\"\\"] + [pad + c + "\\" for c in chunks[:-1]] + [pad + chunks[-1] + "\""]
    return lines


def render(ver, shas, m, decomposition, ccc, composition, nfc_quick, id_start, id_continue,
           combining, bidi, joining):
    o = []
    w = o.append
    w("// Ported for ep9 from ada-url src/ada_idna.cpp at "
      "75f282df6bdc87dcb8c1e0b25065915cbe1b4a28 (v4.1.1).")
    w("// ada-url is MIT OR Apache-2.0; ep9 takes the MIT side: the text is in THIRD-PARTY-LICENSE "
      "(entry \"ada-url (MIT)\").")
    w("")
    w("//! The IDNA tables of the URL parser (generated; do not edit).")
    w("//!")
    w(f"//! Made by `crates/ep9_url/data/gen-idna-tables.py` from Unicode {ver}")
    w(f"//! (<https://www.unicode.org/Public/{ver}/>; `crates/ep9_url/data/fetch-ucd.sh` fetches")
    w("//! the inputs and checks their sha256). Unicode data, Unicode License v3")
    w("//! (THIRD-PARTY-LICENSE, entry \"Unicode Character Database\"). The layout is ada-url's")
    w("//! (`src/ada_idna.cpp` at v4.1.1: the sections of its table blob and the constants of its")
    w("//! `mapping_tables.cpp`); the data is not copied from ada. R38 section 6.")
    w("//!")
    w("//! ```text")
    w(f"//!  {'input (Unicode ' + ver + ')':<30} sha256")
    for name in INPUTS:
        w(f"//!  {name:<30} {shas[name]}")
    w("//! ```")
    w("//!")
    w("//! The generator's doc names the meaning of each section. Every table-derived constant")
    w("//! is here, and the const asserts at the end hold the layout facts that the lookups read.")
    w("")
    w("/// The Unicode version of the tables. Rule R-UCD (R38 section 6.3): the version of")
    w("/// `IdnaTestV2.json` at the WPT pin, not the engine's Unicode version.")
    a, b, c = (int(x) for x in ver.split("."))
    w(f"pub const UNICODE_VERSION: (u8, u8, u8) = ({a}, {b}, {c});")
    w("")
    w("// --- Mapping (ada: mapping_tables.cpp; the idna_* sections of table_store.hpp) -----")
    w("")
    w("/// The block size of the two-stage mapping table: 2^6 = 64 code points per stage1 entry.")
    w(f"pub(crate) const IDNA_BLOCK_BITS: u32 = {BLOCK_BITS};")
    w("/// `1 << IDNA_BLOCK_BITS`.")
    w(f"pub(crate) const IDNA_BLOCK_SIZE: u32 = {BLOCK_SIZE};")
    w("/// `IDNA_BLOCK_SIZE - 1`.")
    w(f"pub(crate) const IDNA_BLOCK_MASK: u32 = {BLOCK_SIZE - 1};")
    w("/// A stage2 value (and a lookup result): the code point is valid as it is.")
    w(f"pub(crate) const IDNA_VALID: u16 = 0x{VALID:04X};")
    w("/// A stage2 value (and a lookup result): the code point is disallowed.")
    w(f"pub(crate) const IDNA_DISALLOWED: u16 = 0x{DISALLOWED:04X};")
    w("/// A stage2 value (and a lookup result): the code point is ignored (offset 0 of")
    w("/// `IDNA_UTF8_MAPPINGS`, the empty string).")
    w(f"pub(crate) const IDNA_IGNORED: u16 = 0x{IGNORED:04X};")
    w("/// Bit 15 of a stage1 entry: set = the low 15 bits index `IDNA_BOOL_BLOCKS`; clear = the")
    w("/// entry is the offset of 64 entries in `IDNA_STAGE2`.")
    w(f"pub(crate) const IDNA_BOOL_FLAG: u16 = 0x{BOOL_FLAG:04X};")
    w("/// The two-stage table covers the code points below this bound: the highest code point")
    w("/// that is not disallowed below the high ignored run, rounded up to a block boundary.")
    w(f"pub(crate) const IDNA_LOW_RANGE_END: u32 = 0x{m['low_end']:05X};")
    w("/// The first code point of the ignored run above `IDNA_LOW_RANGE_END`; every other code")
    w("/// point at or above `IDNA_LOW_RANGE_END` is disallowed.")
    w(f"pub(crate) const IDNA_HIGH_IGNORED_START: u32 = 0x{m['hi_start']:05X};")
    w("/// The end (exclusive) of the ignored run above `IDNA_LOW_RANGE_END`.")
    w(f"pub(crate) const IDNA_HIGH_IGNORED_END: u32 = 0x{m['hi_end']:05X};")
    w("")
    w(f"/// Stage 1: one entry per 64 code points below `IDNA_LOW_RANGE_END` ({len(m['stage1'])}).")
    w("pub(crate) static IDNA_STAGE1: &[u16] = &[")
    o.extend(wrap(hexs(m["stage1"])))
    w("];")
    w("")
    w(f"/// Stage 2: the mixed blocks, 64 entries each ({len(m['stage2']) // BLOCK_SIZE} blocks).")
    w("pub(crate) static IDNA_STAGE2: &[u16] = &[")
    o.extend(wrap(hexs(m["stage2"])))
    w("];")
    w("")
    w(f"/// The bool blocks: bit i of a word = code point i of the block is valid "
      f"({len(m['words'])}).")
    w("pub(crate) static IDNA_BOOL_BLOCKS: &[u64] = &[")
    o.extend(wrap(hexs(m["words"], 16)))
    w("];")
    w("")
    w(f"/// The NUL-ended UTF-8 mapping strings; offset 0 is the empty string ({len(m['utf8'])} "
      "bytes).")
    w("pub(crate) static IDNA_UTF8_MAPPINGS: &[u8] = " + "\n".join(byte_string(m["utf8"])) + ";")
    w("")
    w("// --- Normalization (ada: normalization.cpp; the 3-stage tables of table_store.hpp) ----")
    w("")
    di, drows, ddata = decomposition
    ci, crows = ccc
    ki, krows, kdata = composition
    w("/// The columns of a decomposition row: 256 code points and the end of the last one.")
    w("pub(crate) const DECOMPOSITION_BLOCK_COLS: usize = 257;")
    w("/// The columns of a CCC row: 256 code points.")
    w("pub(crate) const CCC_BLOCK_COLS: usize = 256;")
    w("/// The columns of a composition row: 256 code points and the end of the last one.")
    w("pub(crate) const COMPOSITION_BLOCK_COLS: usize = 257;")
    w("")
    w("/// The decomposition row of each 256 code points.")
    w("pub(crate) static DECOMPOSITION_INDEX: &[u8] = &[")
    o.extend(wrap(decs(di)))
    w("];")
    w("")
    w("/// The decomposition rows: entry = (offset in `DECOMPOSITION_DATA` << 2) | flags; flag 1 =")
    w("/// a compatibility decomposition (the full NFKD), flag 2 = a canonical decomposition whose")
    w(f"/// NFKD differs ({len(drows)} rows).")
    w("pub(crate) static DECOMPOSITION_BLOCK: &[[u16; DECOMPOSITION_BLOCK_COLS]] = &[")
    for row in drows:
        w("    [")
        o.extend(wrap(decs(row), indent=8))
        w("    ],")
    w("];")
    w("")
    w(f"/// The full decompositions; entry 0 is not used ({len(ddata)}).")
    w("pub(crate) static DECOMPOSITION_DATA: &[u32] = &[")
    o.extend(wrap(hexs(ddata)))
    w("];")
    w("")
    w("/// The CCC row of each 256 code points.")
    w("pub(crate) static CCC_INDEX: &[u8] = &[")
    o.extend(wrap(decs(ci)))
    w("];")
    w("")
    w(f"/// The CCC rows: the Canonical_Combining_Class of each code point ({len(crows)} rows).")
    w("pub(crate) static CCC_BLOCK: &[[u8; CCC_BLOCK_COLS]] = &[")
    for row in crows:
        w("    [")
        o.extend(wrap(decs(row), indent=8))
        w("    ],")
    w("];")
    w("")
    w("/// The composition row of each 256 code points.")
    w("pub(crate) static COMPOSITION_INDEX: &[u8] = &[")
    o.extend(wrap(decs(ki)))
    w("];")
    w("")
    w("/// The composition rows: entry = the offset in `COMPOSITION_DATA` of the pairs of a")
    w(f"/// starter ({len(krows)} rows).")
    w("pub(crate) static COMPOSITION_BLOCK: &[[u16; COMPOSITION_BLOCK_COLS]] = &[")
    for row in krows:
        w("    [")
        o.extend(wrap(decs(row), indent=8))
        w("    ],")
    w("];")
    w("")
    w("/// The (second, composite) pairs of each starter, sorted by the second code point; entry 0")
    w(f"/// is not used ({len(kdata)}).")
    w("pub(crate) static COMPOSITION_DATA: &[u32] = &[")
    o.extend(wrap(hexs(kdata)))
    w("];")
    w("")
    qi, qrows = nfc_quick
    w("/// The words of an NFC quick row: 256 code points, 32 bits each.")
    w("pub(crate) const NFC_QUICK_BLOCK_WORDS: usize = 8;")
    w("")
    w("/// The NFC quick row of each 256 code points (not a table of ada).")
    w("pub(crate) static NFC_QUICK_INDEX: &[u8] = &[")
    o.extend(wrap(decs(qi)))
    w("];")
    w("")
    w("/// The NFC quick rows: bit `c % 32` of word `c % 256 / 32` = `c` has NFC_Quick_Check Yes and")
    w(f"/// Canonical_Combining_Class 0 ({len(qrows)} rows).")
    w("pub(crate) static NFC_QUICK_BLOCK: &[[u32; NFC_QUICK_BLOCK_WORDS]] = &[")
    for row in qrows:
        w("    [")
        o.extend(wrap(hexs(row, 8), indent=8))
        w("    ],")
    w("];")
    w("")
    w("// --- Identifier (ada: identifier.cpp; id_tables.cpp) -------------------------------")
    w("")
    w(f"/// ID_Continue: one [first, last] pair per line of `DerivedCoreProperties.txt`, sorted "
      f"({len(id_continue)}).")
    w("pub(crate) static ID_CONTINUE: &[[u32; 2]] = &[")
    o.extend(wrap([f"[0x{lo:04X}, 0x{hi:04X}]" for lo, hi in id_continue]))
    w("];")
    w("")
    w(f"/// ID_Start: one [first, last] pair per line of `DerivedCoreProperties.txt`, sorted "
      f"({len(id_start)}).")
    w("pub(crate) static ID_START: &[[u32; 2]] = &[")
    o.extend(wrap([f"[0x{lo:04X}, 0x{hi:04X}]" for lo, hi in id_start]))
    w("];")
    w("")
    w("// --- Validity (ada: validity.cpp) --------------------------------------------------")
    w("")
    w("/// A Bidi_Class value of `DIR_VALUE`: ada's `enum direction`, in its order. `None`: the")
    w("/// code point is in no range (unassigned).")
    w("#[derive(Clone, Copy, Debug, PartialEq, Eq)]")
    w("#[repr(u8)]")
    w("pub(crate) enum Direction {")
    for i, name in enumerate(BIDI_CLASSES):
        w(f"    /// `{name}`.")
        w(f"    {name.capitalize()} = {i},")
    w("}")
    w("")
    w("/// A Joining_Type value of `JOINING_VALUE`: ada's `enum class joining_type`, in its order.")
    w("/// `U`: the code point is in no range.")
    w("#[derive(Clone, Copy, Debug, PartialEq, Eq)]")
    w("#[repr(u8)]")
    w("pub(crate) enum JoiningType {")
    for i, name in enumerate(JOINING_TYPES):
        w(f"    /// `{name}`.")
        w(f"    {name} = {i},")
    w("}")
    w("")
    w("use Direction as D;")
    w("use JoiningType as J;")
    w("")
    w(f"/// The first code point of each Bidi_Class range ({len(bidi)}).")
    w("pub(crate) static DIR_START: &[u32] = &[")
    o.extend(wrap(hexs(lo for lo, _, _ in bidi)))
    w("];")
    w("")
    w("/// The last code point of each Bidi_Class range, sorted (the binary search key).")
    w("pub(crate) static DIR_FINAL: &[u32] = &[")
    o.extend(wrap(hexs(hi for _, hi, _ in bidi)))
    w("];")
    w("")
    w("/// The Bidi_Class of each range.")
    w("pub(crate) static DIR_VALUE: &[Direction] = &[")
    o.extend(wrap(f"D::{BIDI_CLASSES[v].capitalize()}" for _, _, v in bidi))
    w("];")
    w("")
    w(f"/// The General_Category M ranges (Mn, Mc, Me), merged ({len(combining)}).")
    w("pub(crate) static COMBINING_RANGES: &[[u32; 2]] = &[")
    o.extend(wrap([f"[0x{lo:04X}, 0x{hi:04X}]" for lo, hi in combining]))
    w("];")
    w("")
    w(f"/// The first code point of each Joining_Type range ({len(joining)}).")
    w("pub(crate) static JOINING_START: &[u32] = &[")
    o.extend(wrap(hexs(lo for lo, _, _ in joining)))
    w("];")
    w("")
    w("/// The last code point of each Joining_Type range, sorted (the binary search key).")
    w("pub(crate) static JOINING_FINAL: &[u32] = &[")
    o.extend(wrap(hexs(hi for _, hi, _ in joining)))
    w("];")
    w("")
    w("/// The Joining_Type of each range.")
    w("pub(crate) static JOINING_VALUE: &[JoiningType] = &[")
    o.extend(wrap(f"J::{JOINING_TYPES[v]}" for _, _, v in joining))
    w("];")
    w("")
    o.extend(ASSERTS.strip("\n").split("\n"))
    return "\n".join(o) + "\n"


# The const asserts (ada's static_asserts of table_store.hpp, and the facts its lookup code
# reads without a check). Slice patterns walk the tables: the crate denies indexing.
ASSERTS = r"""
// --- Layout facts (const asserts; ada: the static_asserts of table_store.hpp) ---------------

/// The code points of one index entry of the 3-stage tables.
const INDEX_SPAN: usize = 256;

const _: () = assert!(IDNA_BLOCK_SIZE == 1 << IDNA_BLOCK_BITS);
const _: () = assert!(IDNA_BLOCK_MASK == IDNA_BLOCK_SIZE - 1);
const _: () = assert!(IDNA_LOW_RANGE_END.is_multiple_of(IDNA_BLOCK_SIZE));
const _: () = assert!(IDNA_STAGE1.len() == (IDNA_LOW_RANGE_END >> IDNA_BLOCK_BITS) as usize);
const _: () = assert!(IDNA_STAGE2.len().is_multiple_of(IDNA_BLOCK_SIZE as usize));
const _: () = assert!(IDNA_LOW_RANGE_END <= IDNA_HIGH_IGNORED_START);
const _: () = assert!(IDNA_HIGH_IGNORED_START < IDNA_HIGH_IGNORED_END);
const _: () = assert!(IDNA_HIGH_IGNORED_END <= 0x11_0000);
const _: () = assert!(stage1_refs_in_bounds(IDNA_STAGE1));
const _: () = assert!(stage2_values_valid(IDNA_STAGE2));
const _: () = assert!(matches!(IDNA_UTF8_MAPPINGS, [0, .., 0]));
const _: () = assert!(IDNA_UTF8_MAPPINGS.len() < IDNA_DISALLOWED as usize);

const _: () = assert!(DECOMPOSITION_INDEX.len() == 0x11_0000 / INDEX_SPAN);
const _: () = assert!(CCC_INDEX.len() == 0x11_0000 / INDEX_SPAN);
const _: () = assert!(COMPOSITION_INDEX.len() == 0x11_0000 / INDEX_SPAN);
const _: () = assert!(all_below(DECOMPOSITION_INDEX, DECOMPOSITION_BLOCK.len()));
const _: () = assert!(all_below(CCC_INDEX, CCC_BLOCK.len()));
const _: () = assert!(all_below(COMPOSITION_INDEX, COMPOSITION_BLOCK.len()));
const _: () = assert!(NFC_QUICK_INDEX.len() == 0x11_0000 / INDEX_SPAN);
const _: () = assert!(all_below(NFC_QUICK_INDEX, NFC_QUICK_BLOCK.len()));
const _: () = assert!(NFC_QUICK_BLOCK_WORDS * 32 == INDEX_SPAN);
const _: () = assert!(DECOMPOSITION_BLOCK_COLS == INDEX_SPAN + 1);
const _: () = assert!(CCC_BLOCK_COLS == INDEX_SPAN);
const _: () = assert!(COMPOSITION_BLOCK_COLS == INDEX_SPAN + 1);
const _: () = assert!(DECOMPOSITION_DATA.len() << 2 <= u16::MAX as usize);
const _: () = assert!(decomposition_rows_ascend(DECOMPOSITION_BLOCK, DECOMPOSITION_DATA.len()));
const _: () = assert!(COMPOSITION_DATA.len() <= u16::MAX as usize);
const _: () = assert!(!COMPOSITION_DATA.len().is_multiple_of(2));
const _: () = assert!(composition_rows_ascend(COMPOSITION_BLOCK, COMPOSITION_DATA.len()));

const _: () = assert!(ranges_ascend(ID_CONTINUE, false));
const _: () = assert!(ranges_ascend(ID_START, false));
const _: () = assert!(ranges_ascend(COMBINING_RANGES, true));
const _: () = assert!(DIR_START.len() == DIR_FINAL.len() && DIR_START.len() == DIR_VALUE.len());
const _: () = assert!(soa_ranges_ascend(DIR_START, DIR_FINAL));
const _: () = assert!(no_none(DIR_VALUE));
const _: () = assert!(
    JOINING_START.len() == JOINING_FINAL.len() && JOINING_START.len() == JOINING_VALUE.len()
);
const _: () = assert!(soa_ranges_ascend(JOINING_START, JOINING_FINAL));
const _: () = assert!(no_u(JOINING_VALUE));

/// Each stage1 entry names a bool word or 64 stage2 entries that exist.
const fn stage1_refs_in_bounds(stage1: &[u16]) -> bool {
    let mut rest = stage1;
    while let [entry, tail @ ..] = rest {
        let r = (*entry & !IDNA_BOOL_FLAG) as usize;
        let ok = if *entry & IDNA_BOOL_FLAG != 0 {
            r < IDNA_BOOL_BLOCKS.len()
        } else {
            r.is_multiple_of(IDNA_BLOCK_SIZE as usize)
                && r + IDNA_BLOCK_SIZE as usize <= IDNA_STAGE2.len()
        };
        if !ok {
            return false;
        }
        rest = tail;
    }
    true
}

/// Each stage2 entry is a sentinel or the start of a NUL-ended string of `IDNA_UTF8_MAPPINGS`.
const fn stage2_values_valid(stage2: &[u16]) -> bool {
    let mut rest = stage2;
    while let [v, tail @ ..] = rest {
        if *v != IDNA_VALID && *v != IDNA_DISALLOWED && *v != IDNA_IGNORED {
            let Some((head, _)) = IDNA_UTF8_MAPPINGS.split_at_checked(*v as usize) else {
                return false;
            };
            if !matches!(head, [.., 0]) {
                return false;
            }
        }
        rest = tail;
    }
    true
}

/// Every index entry names a row.
const fn all_below(index: &[u8], rows: usize) -> bool {
    let mut rest = index;
    while let [ix, tail @ ..] = rest {
        if *ix as usize >= rows {
            return false;
        }
        rest = tail;
    }
    true
}

/// In each decomposition row the offsets ascend and end inside the data.
const fn decomposition_rows_ascend(rows: &[[u16; DECOMPOSITION_BLOCK_COLS]], len: usize) -> bool {
    let mut rest = rows;
    while let [row, tail @ ..] = rest {
        let mut cols: &[u16] = row;
        while let [a, more @ ..] = cols {
            if let [b, ..] = more
                && (*a >> 2) > (*b >> 2)
            {
                return false;
            }
            if (*a >> 2) as usize > len {
                return false;
            }
            cols = more;
        }
        rest = tail;
    }
    true
}

/// In each composition row the offsets ascend, end inside the data and hold whole pairs.
const fn composition_rows_ascend(rows: &[[u16; COMPOSITION_BLOCK_COLS]], len: usize) -> bool {
    let mut rest = rows;
    while let [row, tail @ ..] = rest {
        let mut cols: &[u16] = row;
        while let [a, more @ ..] = cols {
            if let [b, ..] = more
                && (*a > *b || !(*b - *a).is_multiple_of(2))
            {
                return false;
            }
            if *a as usize > len {
                return false;
            }
            cols = more;
        }
        rest = tail;
    }
    true
}

/// [first, last] pairs: first <= last, sorted; `gap` = no 2 ranges touch (merged).
const fn ranges_ascend(ranges: &[[u32; 2]], gap: bool) -> bool {
    let mut rest = ranges;
    let mut prev: Option<u32> = None;
    while let [[lo, hi], tail @ ..] = rest {
        if *lo > *hi || *hi > 0x10_FFFF {
            return false;
        }
        if let Some(p) = prev
            && (*lo < p || (gap && *lo <= p + 1))
        {
            return false;
        }
        prev = Some(*hi);
        rest = tail;
    }
    true
}

/// Start and final arrays of one length: each start <= its final, finals strictly ascend
/// with no overlap.
const fn soa_ranges_ascend(start: &[u32], fin: &[u32]) -> bool {
    let (mut s, mut f) = (start, fin);
    let mut prev: Option<u32> = None;
    while let ([lo, s_tail @ ..], [hi, f_tail @ ..]) = (s, f) {
        if *lo > *hi || *hi > 0x10_FFFF {
            return false;
        }
        if let Some(p) = prev
            && *lo <= p
        {
            return false;
        }
        prev = Some(*hi);
        s = s_tail;
        f = f_tail;
    }
    s.is_empty() && f.is_empty()
}

/// No range stores `Direction::None` (it means "no range").
const fn no_none(values: &[Direction]) -> bool {
    let mut rest = values;
    while let [v, tail @ ..] = rest {
        if *v as u8 == Direction::None as u8 {
            return false;
        }
        rest = tail;
    }
    true
}

/// No range stores `JoiningType::U` (it means "no range").
const fn no_u(values: &[JoiningType]) -> bool {
    let mut rest = values;
    while let [v, tail @ ..] = rest {
        if *v as u8 == JoiningType::U as u8 {
            return false;
        }
        rest = tail;
    }
    true
}
"""


def generate(d):
    d = pathlib.Path(d)
    paths = {name: d / name for name in INPUTS}
    for name, p in paths.items():
        if not p.is_file():
            die(f"{p}: missing (crates/ep9_url/data/fetch-ucd.sh {d})")
    versions = {name: version(p) for name, p in paths.items()}
    found = {v for v in versions.values() if v is not None}
    if len(found) != 1:
        die("the inputs name more than one Unicode version: "
            + ", ".join(f"{n} {v}" for n, v in versions.items() if v))
    for name in INPUTS:
        if name != "UnicodeData.txt" and versions[name] is None:
            die(f"{name}: no version line")
    ver = found.pop()
    shas = {name: hashlib.sha256(p.read_bytes()).hexdigest() for name, p in paths.items()}

    ud = unicode_data(paths["UnicodeData.txt"])
    fce = set()
    for lo, hi in property_lines(paths["DerivedNormalizationProps.txt"],
                                 "Full_Composition_Exclusion"):
        fce.update(range(lo, hi + 1))
    if not fce:
        die("DerivedNormalizationProps.txt: no Full_Composition_Exclusion line")
    m = mapping_tables(paths["IdnaMappingTable.txt"])
    decomposition, ccc, composition = normalization_tables(ud, fce)
    nfc_quick = nfc_quick_table(ud, paths["DerivedNormalizationProps.txt"])
    id_start = property_lines(paths["DerivedCoreProperties.txt"], "ID_Start")
    id_continue = property_lines(paths["DerivedCoreProperties.txt"], "ID_Continue")
    if not id_start or not id_continue:
        die("DerivedCoreProperties.txt: no ID_Start or ID_Continue line")
    combining = combining_ranges(ud)
    bidi = bidi_ranges(ud, paths["DerivedBidiClass.txt"])
    joining = joining_ranges(paths["DerivedJoiningType.txt"])
    return render(ver, shas, m, decomposition, ccc, composition, nfc_quick, id_start,
                  id_continue, combining, bidi, joining)


def main():
    args = sys.argv[1:]
    check = "--check" in args
    args = [a for a in args if a != "--check"]
    if len(args) != 1:
        sys.exit("usage: gen-idna-tables.py <dir> [--check]")
    text = generate(args[0])
    if not check:
        sys.stdout.write(text)
        return
    committed = OUTPUT.read_text(encoding="utf-8") if OUTPUT.is_file() else ""
    if committed == text:
        print("gen-idna-tables.py --check: crates/ep9_url/src/idna/tables.rs is up to date")
        return
    diff = list(difflib.unified_diff(committed.splitlines(), text.splitlines(),
                                     "committed", "generated", lineterm="", n=1))
    print("\n".join(diff[:60]))
    sys.exit("gen-idna-tables.py --check: crates/ep9_url/src/idna/tables.rs differs from the "
             "generator output; run: python3 -I crates/ep9_url/data/gen-idna-tables.py <dir> > "
             "crates/ep9_url/src/idna/tables.rs")


if __name__ == "__main__":
    main()
