//! Edit distance over the fields of a normalized Python syntax tree.

use std::collections::HashMap;
use std::sync::Arc;

mod cluster;
mod index;

pub(super) use cluster::Algorithm;

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub(super) enum TokenKind {
    Variant(&'static str),
    Marker,
    Length,
    List(&'static str),
    Option(&'static str),
    Data,
    Number,
    Local,
    TypeParameter,
}

#[derive(Default)]
pub(super) struct TokenInterner {
    by_kind: HashMap<TokenKind, HashMap<Box<[u8]>, usize>>,
    next_id: usize,
}

impl TokenInterner {
    pub(super) fn intern(&mut self, kind: TokenKind, value: &[u8]) -> usize {
        let tokens = self.by_kind.entry(kind).or_default();
        if let Some(&id) = tokens.get(value) {
            return id;
        }
        let id = self.next_id;
        self.next_id += 1;
        tokens.insert(value.into(), id);
        id
    }
}

pub(super) struct Profile {
    tokens: Arc<[usize]>,
    trigrams: [u16; 64],
    max_edits: usize,
}

impl Profile {
    pub(super) fn new(tokens: Arc<[usize]>, threshold: u8) -> Self {
        let mut trigrams = [0u16; 64];
        for window in tokens.windows(3) {
            let hash = window[0]
                .wrapping_mul(31)
                .wrapping_add(window[1])
                .wrapping_mul(31)
                .wrapping_add(window[2]);
            let count = &mut trigrams[hash % 64];
            *count = count.saturating_add(1);
        }
        let max_edits = (tokens.len() as u128 * u128::from(100 - threshold) / 100) as usize;
        Self {
            tokens,
            trigrams,
            max_edits,
        }
    }

    fn minimum_length(&self) -> usize {
        self.tokens.len() - self.max_edits
    }
}

pub(super) type Match = (u16, usize, usize);

pub(super) struct Search {
    profiles: Vec<Profile>,
    matcher: Matcher,
    index: index::Index,
    next_left: usize,
    right_candidates: Vec<usize>,
    next_right: usize,
}

impl Search {
    // Profiles are ordered by length, with source locations breaking ties.
    pub(super) fn new(profiles: Vec<Profile>) -> Self {
        let index = index::Index::new(&profiles);
        Self {
            profiles,
            matcher: Matcher::default(),
            index,
            next_left: 0,
            right_candidates: Vec::new(),
            next_right: 0,
        }
    }

    pub(super) fn next_batch(&mut self) -> Option<Vec<Match>> {
        if self.next_left + 1 >= self.profiles.len()
            && self.next_right == self.right_candidates.len()
        {
            return None;
        }
        let mut matches = Vec::new();
        // Bound both the allocation and the work in each batch.
        for _ in 0..4096 {
            if let Some(&right) = self.right_candidates.get(self.next_right) {
                let left = self.next_left - 1;
                if let Some(score) = self
                    .matcher
                    .score(&self.profiles[left], &self.profiles[right])
                {
                    matches.push((score, left, right));
                }
                self.next_right += 1;
            } else {
                if self.next_left + 1 >= self.profiles.len() {
                    break;
                }
                self.index
                    .candidates(&self.profiles, self.next_left, &mut self.right_candidates);
                self.next_left += 1;
                self.next_right = 0;
            }
        }
        Some(matches)
    }

    pub(super) fn groups<E>(
        mut self,
        algorithm: Algorithm,
        check_interrupt: impl Fn() -> Result<(), E>,
    ) -> Result<Vec<cluster::Group>, E> {
        algorithm.groups(
            self.profiles.len(),
            std::iter::from_fn(|| self.next_batch()),
            check_interrupt,
        )
    }
}

#[derive(Default)]
pub(super) struct Matcher {
    previous: Vec<usize>,
    current: Vec<usize>,
}

impl Matcher {
    /// Score distinct exact keys in hundredths of a percent, rounded down.
    /// The caller orders candidates by increasing token count.
    fn score(&mut self, left: &Profile, right: &Profile) -> Option<u16> {
        let max_edits = right.max_edits;
        if max_edits == 0 || left.tokens.len() < right.minimum_length() {
            return None;
        }

        // A single edit can remove up to three trigrams and add up to three.
        // Bucketing and saturating counts can only reduce the observed difference.
        let mut difference = 0;
        for (&a, &b) in left.trigrams.iter().zip(&right.trigrams) {
            difference += usize::from(a.abs_diff(b));
            if difference > 6 * max_edits {
                return None;
            }
        }

        let length = right.tokens.len();
        let edits = self
            .edit_distance(&left.tokens, &right.tokens, max_edits)
            .max(1);
        if edits > max_edits {
            return None;
        }
        Some(((length - edits) as u128 * 10_000 / length as u128) as u16)
    }

    fn edit_distance(&mut self, mut left: &[usize], mut right: &[usize], limit: usize) -> usize {
        while let (Some((first_left, rest_left)), Some((first_right, rest_right))) =
            (left.split_first(), right.split_first())
            && first_left == first_right
        {
            left = rest_left;
            right = rest_right;
        }
        while let (Some((last_left, rest_left)), Some((last_right, rest_right))) =
            (left.split_last(), right.split_last())
            && last_left == last_right
        {
            left = rest_left;
            right = rest_right;
        }
        if left.is_empty() || right.is_empty() {
            return left.len().max(right.len());
        }

        // A path within the budget cannot drift more than `limit` positions.
        let outside = limit + 1;
        let Self { previous, current } = self;
        previous.resize(right.len() + 1, outside);
        current.resize(right.len() + 1, outside);
        for (col, value) in previous.iter_mut().enumerate() {
            *value = col.min(outside);
        }
        for (index, token) in left.iter().enumerate() {
            let row = index + 1;
            let first = row.saturating_sub(limit).max(1);
            let last = (row + limit).min(right.len());
            current[first - 1] = if first == 1 {
                row.min(outside)
            } else {
                outside
            };
            let mut best = current[first - 1];
            for col in first..=last {
                let replace = previous[col - 1] + usize::from(*token != right[col - 1]);
                current[col] = replace.min(previous[col] + 1).min(current[col - 1] + 1);
                best = best.min(current[col]);
            }
            if best > limit {
                return outside;
            }
            if last < right.len() {
                current[last + 1] = outside;
            }
            std::mem::swap(previous, current);
        }
        previous[right.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::{Matcher, Profile, Search};

    fn score(left: &[usize], right: &[usize], threshold: u8) -> Option<u16> {
        Matcher::default().score(
            &Profile::new(left.into(), threshold),
            &Profile::new(right.into(), threshold),
        )
    }

    #[test]
    fn scores_symmetric_edits_at_the_threshold() {
        let original: Vec<_> = (0..10).collect();
        let mut changed = original.clone();
        changed[5] = 100;
        assert_eq!(score(&original, &changed, 90), Some(9000));
        assert_eq!(score(&changed, &original, 90), Some(9000));
        assert_eq!(score(&original, &changed, 91), None);

        changed[5] = 5;
        changed.insert(5, 100);
        assert_eq!(score(&original, &changed, 90), Some(9090));
        assert_eq!(score(&original, &changed, 91), None);
    }

    #[test]
    fn banded_distance_matches_full_alignment_within_budget() {
        let mut matcher = Matcher::default();
        let sequences: Vec<Vec<_>> = (0..=5)
            .flat_map(|len| {
                (0..1 << len).map(move |bits| (0..len).map(|pos| (bits >> pos) & 1).collect())
            })
            .collect();
        for left in &sequences {
            for right in &sequences {
                let expected = full_distance(left, right);
                for limit in left.len().abs_diff(right.len())..=left.len().max(right.len()) {
                    let actual = matcher.edit_distance(left, right, limit);
                    assert_eq!(actual.min(limit + 1), expected.min(limit + 1));
                }
                if left.len() <= right.len() {
                    for threshold in [50, 75, 90] {
                        let left = Profile::new(left.as_slice().into(), threshold);
                        let right = Profile::new(right.as_slice().into(), threshold);
                        assert_eq!(
                            matcher.score(&left, &right).is_some(),
                            expected.max(1) <= right.max_edits
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn indexed_search_matches_exhaustive_search() {
        let mut sequences = Vec::new();
        for group in 0..18 {
            let base: Vec<_> = (0..40).map(|pos| (pos * pos + group * 7) % 80).collect();
            let mut inserted = base.clone();
            inserted.splice(8..8, [91, 92]);
            let mut deleted = base.clone();
            deleted.drain(11..13);
            let mut replaced = base.clone();
            replaced[3..6].copy_from_slice(&[94, 95, 96]);
            sequences.extend([base, inserted, deleted, replaced]);
        }
        sequences.extend([vec![7; 40], vec![7; 41]]);
        sequences.sort_unstable_by_key(Vec::len);

        for threshold in [50, 80, 90, 97] {
            let profiles = || {
                sequences
                    .iter()
                    .map(|tokens| Profile::new(tokens.as_slice().into(), threshold))
                    .collect::<Vec<_>>()
            };
            let brute = profiles();
            let mut expected = Vec::new();
            let mut matcher = Matcher::default();
            for (i, left) in brute.iter().enumerate() {
                for (j, right) in brute.iter().enumerate().skip(i + 1) {
                    if let Some(score) = matcher.score(left, right) {
                        expected.push((score, i, j));
                    }
                }
            }

            let mut search = Search::new(profiles());
            let mut actual = Vec::new();
            while let Some(mut batch) = search.next_batch() {
                actual.append(&mut batch);
            }
            assert_eq!(actual, expected, "threshold {threshold}");
        }
    }

    fn full_distance(left: &[usize], right: &[usize]) -> usize {
        let mut row: Vec<_> = (0..=right.len()).collect();
        for token in left {
            let mut diagonal = row[0];
            row[0] += 1;
            for col in 1..row.len() {
                let above = row[col];
                row[col] = (diagonal + usize::from(*token != right[col - 1]))
                    .min(above + 1)
                    .min(row[col - 1] + 1);
                diagonal = above;
            }
        }
        row[right.len()]
    }
}
