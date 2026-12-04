//! Lossless candidate filtering with disjoint token grams.

use std::collections::{HashMap, HashSet};

use super::Profile;

const WIDTH: usize = 4;
type Gram = [usize; WIDTH];

pub(super) struct Index {
    postings: HashMap<Gram, Vec<usize>>,
    unindexed: Vec<usize>,
    required: Vec<usize>,
    hits: Vec<(usize, usize)>,
    queried: HashSet<Gram>,
}

impl Index {
    pub(super) fn new(profiles: &[Profile]) -> Self {
        let mut postings: HashMap<Gram, Vec<usize>> = HashMap::new();
        let mut unindexed = Vec::new();
        let mut required = Vec::with_capacity(profiles.len());
        for (index, profile) in profiles.iter().enumerate() {
            let (grams, _) = profile.tokens.as_chunks::<WIDTH>();
            let minimum_hits = grams.len().saturating_sub(profile.max_edits);
            required.push(minimum_hits);
            if profile.max_edits == 0 {
                continue;
            }
            if minimum_hits == 0 {
                unindexed.push(index);
            } else {
                for &gram in grams {
                    postings.entry(gram).or_default().push(index);
                }
            }
        }
        Self {
            postings,
            unindexed,
            required,
            hits: vec![(usize::MAX, 0); profiles.len()],
            queried: HashSet::new(),
        }
    }

    pub(super) fn candidates(
        &mut self,
        profiles: &[Profile],
        left: usize,
        output: &mut Vec<usize>,
    ) {
        output.clear();
        let tokens = &profiles[left].tokens;
        let end = profiles.partition_point(|right| right.minimum_length() <= tokens.len());
        let range = left + 1..end;
        // A short candidate range is cheaper to scan than to query.
        if self.postings.is_empty() || range.len() <= 32 {
            output.extend(range);
            return;
        }
        output.extend_from_slice(in_range(&self.unindexed, range.clone()));
        self.queried.clear();
        for window in tokens.windows(WIDTH) {
            let gram = Gram::try_from(window).expect("fixed window width");
            if !self.queried.insert(gram) {
                continue;
            }
            let Some(postings) = self.postings.get(&gram) else {
                continue;
            };
            // One edit can spoil at most one disjoint gram of the right-hand
            // sequence. Count all of its occurrences if the left contains it
            // at least once. This can admit extra pairs, but cannot lose a hit.
            for &right in in_range(postings, range.clone()) {
                let hit = &mut self.hits[right];
                if hit.0 != left {
                    *hit = (left, 0);
                }
                hit.1 += 1;
                if hit.1 == self.required[right] {
                    output.push(right);
                }
            }
        }
        output.sort_unstable();
    }
}

fn in_range(values: &[usize], range: std::ops::Range<usize>) -> &[usize] {
    let start = values.partition_point(|&value| value < range.start);
    let end = values[start..].partition_point(|&value| value < range.end);
    &values[start..start + end]
}
