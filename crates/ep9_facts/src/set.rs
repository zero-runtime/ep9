//! A `.facts` file: the snapshots of a program, end to end, one for each unit.
//!
//! ```text
//!  | snapshot of unit A | snapshot of unit B | ..      each one is cut by its own `total_size` field
//! ```
//!
//! | # | Rule |
//! |---|---|
//! | S1 | The snapshots are in ascending order of their unit hash, one for each hash, so equal sets give equal bytes |
//! | S2 | A file of one snapshot is what [`FactSnapshot::encode`] writes |
//! | S3 | A reader takes the snapshots in any order (a tool may put files end to end), but refuses two of one unit |

use crate::codec::{HEADER_SIZE, offsets};
use crate::snapshot::{FactError, FactSnapshot};

/// The bytes of a set of snapshots (rules S1 and S2). An error: two snapshots of one unit.
pub fn encode_set(snapshots: &[FactSnapshot]) -> Result<Vec<u8>, FactError> {
    let mut order: Vec<&FactSnapshot> = snapshots.iter().collect();
    order.sort_by_key(|s| s.header().unit_hash);
    distinct(&order)?;
    Ok(order.iter().flat_map(|s| s.encode()).collect())
}

/// The snapshots of a file (rule S3), in the order of the file. It never panics.
pub fn decode_set(mut bytes: &[u8]) -> Result<Vec<FactSnapshot>, FactError> {
    let mut out = Vec::new();
    while !bytes.is_empty() {
        let size: [u8; 4] = bytes
            .get(offsets::TOTAL_SIZE..offsets::TOTAL_SIZE + 4)
            .and_then(|b| b.try_into().ok())
            .ok_or(FactError::Truncated)?;
        let size = u32::from_le_bytes(size) as usize;
        // `decode` checks the magic and the version first, so a file of another kind says so.
        if size < HEADER_SIZE || size > bytes.len() {
            FactSnapshot::decode(bytes)?;
            return Err(FactError::TotalSize);
        }
        let (one, rest) = bytes.split_at(size);
        out.push(FactSnapshot::decode(one)?);
        bytes = rest;
    }
    let mut order: Vec<&FactSnapshot> = out.iter().collect();
    order.sort_by_key(|s| s.header().unit_hash);
    distinct(&order)?;
    Ok(out)
}

fn distinct(sorted: &[&FactSnapshot]) -> Result<(), FactError> {
    let same = |w: &[&FactSnapshot]| w[0].header().unit_hash == w[1].header().unit_hash;
    if sorted.windows(2).any(same) {
        return Err(FactError::Invalid("two snapshots of one unit"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BinaryHint, FactHeader, FactSource, SlotFacts};

    fn snapshot(unit: u8, slots: u32) -> FactSnapshot {
        let mut s = FactSnapshot::new(FactHeader {
            bytecode_abi: 7,
            unit_hash: [unit; 32],
            source: FactSource::Hinted,
        });
        for slot in 0..slots {
            s.insert(1, slot, SlotFacts::BinaryOp(BinaryHint::INT32))
                .unwrap();
        }
        s
    }

    #[test]
    fn a_set_comes_back_in_the_order_of_the_hashes() {
        let set = [snapshot(3, 2), snapshot(1, 0), snapshot(2, 5)];
        let bytes = encode_set(&set).unwrap();
        let back = decode_set(&bytes).unwrap();
        assert_eq!(back, [set[1].clone(), set[2].clone(), set[0].clone()]);
        assert_eq!(encode_set(&back).unwrap(), bytes);
        // One snapshot is the file of `ep9 --facts-out`, and no snapshot is an empty file.
        assert_eq!(encode_set(&set[..1]).unwrap(), set[0].encode());
        assert_eq!(decode_set(&[]).unwrap(), []);
    }

    #[test]
    fn two_snapshots_of_one_unit_are_refused() {
        let two = [snapshot(1, 1), snapshot(1, 2)];
        assert!(encode_set(&two).is_err());
        let bytes = [two[0].encode(), two[1].encode()].concat();
        assert!(decode_set(&bytes).is_err());
    }

    #[test]
    fn a_cut_or_changed_file_is_an_error_and_no_panic() {
        let bytes = encode_set(&[snapshot(1, 3), snapshot(2, 3)]).unwrap();
        let one = snapshot(1, 3).encode().len();
        for cut in 1..bytes.len() {
            assert_eq!(
                decode_set(&bytes[..cut]).is_ok(),
                cut == one,
                "cut at {cut}"
            );
        }
        for at in 0..bytes.len() {
            let mut b = bytes.clone();
            b[at] ^= 0x41;
            // Any answer is fine, a panic is not.
            let _ = decode_set(&b);
        }
        assert_eq!(
            decode_set(b"not a facts file, but long enough to have a header of its own......"),
            Err(FactError::Magic)
        );
    }
}
