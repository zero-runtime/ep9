//! The import table of a Windows library. An addon asks for the functions of Node-API in one of 3 ways:
//!
//! ```text
//!  GetProcAddress of the running program (napi-rs)         works in ep9.exe
//!  a delay-load import of node.exe (node-gyp)              works: the hook in the addon gives the running program
//!  a plain import of node.exe                              the system looks for a file node.exe, and loads it
//!                                                          as a library if there is one: ep9 refuses the addon
//! ```

/// Does the library in `file` import `node.exe` (not by delay-load)? False for bytes that are no PE file: the
/// system says what is wrong with them.
pub(super) fn imports_node(file: &[u8]) -> bool {
    imports(file, "node.exe").unwrap_or(false)
}

fn u16_at(file: &[u8], at: usize) -> Option<usize> {
    let b = file.get(at..at.checked_add(2)?)?;
    Some(usize::from(u16::from_le_bytes(b.try_into().ok()?)))
}

fn u32_at(file: &[u8], at: usize) -> Option<usize> {
    let b = file.get(at..at.checked_add(4)?)?;
    usize::try_from(u32::from_le_bytes(b.try_into().ok()?)).ok()
}

/// The size of an entry of the import table (`IMAGE_IMPORT_DESCRIPTOR`) and of a section header.
const ENTRY: usize = 20;
const SECTION: usize = 40;

fn imports(file: &[u8], name: &str) -> Option<bool> {
    let pe = u32_at(file, 0x3c)?;
    if file.get(..2)? != b"MZ" || file.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let (sections, optional_size) = (u16_at(file, pe + 6)?, u16_at(file, pe + 20)?);
    let optional = pe + 24;
    // Entry 1 of the data directories; they start at 112 in a 64-bit file.
    if u16_at(file, optional)? != 0x20b || optional_size < 128 {
        return None;
    }
    let table = u32_at(file, optional + 120)?;
    if table == 0 {
        return Some(false);
    }
    // The place in the file of an address in the loaded library.
    let place = |address: usize| {
        (0..sections).find_map(|i| {
            let s = optional + optional_size + i * SECTION;
            let (start, size, raw) = (
                u32_at(file, s + 12)?,
                u32_at(file, s + 16)?,
                u32_at(file, s + 20)?,
            );
            let inside = address.checked_sub(start).filter(|at| *at < size)?;
            raw.checked_add(inside)
        })
    };
    let first = place(table)?;
    for i in 0.. {
        let entry = first.checked_add(i * ENTRY)?;
        let text = u32_at(file, entry + 12)?;
        if text == 0 {
            break;
        }
        let at = place(text)?;
        let bytes = file.get(at..)?.get(..name.len() + 1)?;
        if bytes[..name.len()].eq_ignore_ascii_case(name.as_bytes()) && bytes[name.len()] == 0 {
            return Some(true);
        }
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file with 1 section at the address 0x1000 and an import table of `names`.
    fn library(names: &[&str]) -> Vec<u8> {
        let mut f = vec![0u8; 0x400];
        let mut put = |at: usize, bytes: &[u8]| f[at..at + bytes.len()].copy_from_slice(bytes);
        put(0, b"MZ");
        put(0x3c, &0x80u32.to_le_bytes());
        put(0x80, b"PE\0\0");
        put(0x86, &1u16.to_le_bytes());
        put(0x94, &240u16.to_le_bytes());
        put(0x98, &0x20bu16.to_le_bytes());
        put(0x98 + 120, &0x1000u32.to_le_bytes());
        let section = 0x98 + 240;
        for (at, v) in [(12, 0x1000u32), (16, 0x200), (20, 0x200)] {
            put(section + at, &v.to_le_bytes());
        }
        for (i, name) in names.iter().enumerate() {
            let text = 0x100 + 0x20 * i;
            put(
                0x200 + ENTRY * i + 12,
                &(0x1000 + text as u32).to_le_bytes(),
            );
            put(0x200 + text, name.as_bytes());
        }
        f
    }

    #[test]
    fn a_plain_import_of_node_is_found() {
        assert!(imports_node(&library(&["KERNEL32.dll", "NODE.EXE"])));
        assert!(!imports_node(&library(&["KERNEL32.dll", "node.exe.dll"])));
        assert!(!imports_node(&library(&[])));
        assert!(!imports_node(b"no library"));
        // Each cut of the file is an answer, never a panic.
        let whole = library(&["a.dll", "node.exe"]);
        for n in 0..whole.len() {
            imports_node(&whole[..n]);
        }
    }
}
