// SPDX-License-Identifier: MIT OR Apache-2.0

use model_compute::{
    sentencepiece::{BpeMerge, VocabularyEntry},
    tinyllama_merge_table::{load, Error},
};

fn vocabulary() -> [VocabularyEntry<'static>; 3] {
    ["a", "b", "ab"].map(|text| VocabularyEntry {
        text,
        score: 0.0,
        token_type: 1,
    })
}

fn sidecar(records: &[(u32, u32, u32)]) -> Vec<u8> {
    let mut bytes = b"RPI5BPE1".to_vec();
    bytes.extend(3u32.to_le_bytes());
    for token in [b"a".as_slice(), b"b", b"ab"] {
        bytes.extend((token.len() as u32).to_le_bytes());
        bytes.extend(token);
    }
    bytes.extend((records.len() as u32).to_le_bytes());
    for &(left, right, rank) in records {
        bytes.extend(left.to_le_bytes());
        bytes.extend(right.to_le_bytes());
        bytes.extend(rank.to_le_bytes());
    }
    bytes
}

fn check(bytes: &[u8]) -> Result<Vec<BpeMerge>, Error> {
    let mut output = [BpeMerge::default(); 4];
    let mut ranks = [false; 4];
    load(bytes, &vocabulary(), &mut output, &mut ranks).map(|result| result.to_vec())
}

#[test]
fn loads_matching_sorted_records_with_original_ranks() {
    let records = [(0, 1, 1), (1, 0, 0)];
    assert_eq!(
        check(&sidecar(&records)).unwrap(),
        vec![
            BpeMerge {
                left: 0,
                right: 1,
                rank: 1
            },
            BpeMerge {
                left: 1,
                right: 0,
                rank: 0
            },
        ]
    );
}

#[test]
fn rejects_truncated_mismatched_and_extra_bytes() {
    let bytes = sidecar(&[(0, 1, 0)]);
    for length in 0..bytes.len() {
        assert!(check(&bytes[..length]).is_err());
    }
    let mut mismatch = bytes.clone();
    mismatch[16] = b'x';
    assert_eq!(check(&mismatch), Err(Error::VocabularyMismatch));
    let mut extra = bytes;
    extra.push(0);
    assert_eq!(check(&extra), Err(Error::InvalidFormat));
}

#[test]
fn rejects_invalid_pairs_ranks_and_short_buffers() {
    for records in [
        vec![],
        vec![(3, 0, 0)],
        vec![(0, 3, 0)],
        vec![(1, 0, 0), (0, 1, 1)],
        vec![(0, 1, 0), (0, 1, 1)],
        vec![(0, 1, 0), (1, 0, 0)],
        vec![(0, 1, 1)],
    ] {
        assert!(check(&sidecar(&records)).is_err());
    }
    let bytes = sidecar(&[(0, 1, 0)]);
    assert_eq!(
        load(&bytes, &vocabulary(), &mut [], &mut [false]),
        Err(Error::BufferTooSmall)
    );
    assert_eq!(
        load(&bytes, &vocabulary(), &mut [BpeMerge::default()], &mut []),
        Err(Error::BufferTooSmall)
    );
}
