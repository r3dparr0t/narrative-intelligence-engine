//! ContentHasher: incremental hashing equals one-shot hashing (DEC-005, contract I1).

use nie_domain::{ContentHash, ContentHasher};
use proptest::prelude::*;

#[test]
fn empty_input_hashes_like_the_one_shot_hash() {
    assert_eq!(ContentHasher::new().finalize(), ContentHash::of_raw_bytes(b""));
}

#[test]
fn chunk_boundaries_do_not_change_the_hash() {
    let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    let whole = ContentHash::of_raw_bytes(&data);
    for chunk in [1usize, 7, 64, 4096, 65_536, 100_000] {
        let mut hasher = ContentHasher::new();
        for part in data.chunks(chunk) {
            hasher.update(part);
        }
        assert_eq!(hasher.finalize(), whole, "chunk size {chunk}");
    }
}

proptest! {
    #[test]
    fn any_split_gives_the_same_hash(data in proptest::collection::vec(any::<u8>(), 0..2000), cut in 0usize..2000) {
        let cut = cut.min(data.len());
        let mut hasher = ContentHasher::new();
        hasher.update(&data[..cut]);
        hasher.update(&data[cut..]);
        prop_assert_eq!(hasher.finalize(), ContentHash::of_raw_bytes(&data));
    }
}
