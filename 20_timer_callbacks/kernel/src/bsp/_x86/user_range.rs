// SPDX-License-Identifier: MIT OR Apache-2.0

/// Check a non-null address range against `[start, end)` without integer overflow.
/// An empty range at `end` is permitted; this check does not validate page mappings.
pub(super) fn contains(address: usize, length: usize, start: usize, end: usize) -> bool {
    address != 0
        && start <= end
        && address >= start
        && address
            .checked_add(length)
            .map_or(false, |limit| limit <= end)
}

#[cfg(test)]
mod tests {
    use super::contains;

    #[test]
    fn accepts_ranges_contained_in_one_region() {
        assert!(contains(0x1000, 0x1000, 0x1000, 0x2000));
        assert!(contains(0x1234, 1, 0x1000, 0x2000));
        assert!(contains(0x2000, 0, 0x1000, 0x2000));
    }

    #[test]
    fn rejects_ranges_outside_or_crossing_the_region() {
        assert!(!contains(0x0fff, 1, 0x1000, 0x2000));
        assert!(!contains(0x1fff, 2, 0x1000, 0x2000));
        assert!(!contains(0x2001, 0, 0x1000, 0x2000));
        assert!(!contains(0x1000, 1, 0x2000, 0x1000));
    }

    #[test]
    fn rejects_null_and_overflow_even_for_invalid_region_definitions() {
        assert!(!contains(0, 0, 0, 0x1000));
        assert!(!contains(usize::MAX, 1, 1, usize::MAX));
        assert!(!contains(usize::MAX - 1, 3, 1, usize::MAX));
    }
}
