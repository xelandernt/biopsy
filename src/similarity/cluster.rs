//! Disjoint clusters from verified, above-cutoff similarity scores.

use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap};

use super::Match;

pub(in crate::similarity) type Group = (u16, Vec<usize>);

#[derive(Clone, Copy)]
pub(crate) enum Algorithm {
    CompleteLinkage,
    ConnectedComponents,
}

impl Algorithm {
    pub(in crate::similarity) fn groups<E>(
        self,
        count: usize,
        batches: impl Iterator<Item = Vec<Match>>,
        check_interrupt: impl Fn() -> Result<(), E>,
    ) -> Result<Vec<Group>, E> {
        let mut partition = Partition::new(count);
        match self {
            Self::CompleteLinkage => complete_linkage(&mut partition, batches, check_interrupt)?,
            Self::ConnectedComponents => {
                for batch in batches {
                    check_interrupt()?;
                    for (score, left, right) in batch {
                        let mut left = partition.root(left);
                        let mut right = partition.root(right);
                        if partition.sizes[left] < partition.sizes[right] {
                            std::mem::swap(&mut left, &mut right);
                        }
                        partition.join(left, right, score);
                    }
                }
            }
        }
        Ok(partition.into_groups())
    }
}

fn complete_linkage<E>(
    partition: &mut Partition,
    batches: impl Iterator<Item = Vec<Match>>,
    check_interrupt: impl Fn() -> Result<(), E>,
) -> Result<(), E> {
    let count = partition.parents.len();
    let mut scores = Scores::Sparse(vec![HashMap::new(); count]);
    let mut edge_count = 0;
    for batch in batches {
        check_interrupt()?;
        for (score, left, right) in batch {
            scores.insert(left, right, score);
            edge_count += 1;
        }
        // Once the graph is dense enough, two bytes per matrix cell cost
        // less than storing each edge in two hash tables.
        if edge_count > count.saturating_mul(count) / 16 {
            scores.make_dense();
        }
    }

    let mut best: Vec<_> = (0..count).map(|left| scores.best_after(left)).collect();
    let mut pending: BTreeSet<_> = best.iter().flatten().copied().collect();
    let mut steps = 0usize;
    while let Some((score, Reverse((left, right)))) = pending.pop_last() {
        if steps.is_multiple_of(256) {
            check_interrupt()?;
        }
        steps += 1;
        // A merge only removes or weakens existing links. A stale priority
        // therefore bounds every remaining link from this row, so refresh it
        // only when it reaches the front.
        if scores.get(left, right) == score {
            partition.join(left, right, score);
            scores.merge(left, right);
            if let Some(removed) = best[right].take() {
                pending.remove(&removed);
            }
        }
        best[left] = scores.best_after(left);
        if let Some(candidate) = best[left] {
            pending.insert(candidate);
        }
    }
    Ok(())
}

type Priority = (u16, Reverse<(usize, usize)>);

enum Scores {
    Sparse(Vec<HashMap<usize, u16>>),
    Dense(Vec<Vec<u16>>),
}

impl Scores {
    fn insert(&mut self, left: usize, right: usize, score: u16) {
        match self {
            Self::Sparse(rows) => {
                rows[left].insert(right, score);
                rows[right].insert(left, score);
            }
            Self::Dense(rows) => {
                rows[left][right] = score;
                rows[right][left] = score;
            }
        }
    }

    fn make_dense(&mut self) {
        if let Self::Sparse(rows) = self {
            let count = rows.len();
            *self = Self::Dense(
                std::mem::take(rows)
                    .into_iter()
                    .map(|entries| {
                        let mut row = vec![0; count];
                        for (other, score) in entries {
                            row[other] = score;
                        }
                        row
                    })
                    .collect(),
            );
        }
    }

    fn get(&self, left: usize, right: usize) -> u16 {
        match self {
            Self::Sparse(rows) => rows[left].get(&right).copied().unwrap_or(0),
            Self::Dense(rows) => rows[left][right],
        }
    }

    fn best_after(&self, left: usize) -> Option<Priority> {
        let priority = |(right, score)| (score, Reverse((left, right)));
        match self {
            Self::Sparse(rows) => rows[left]
                .iter()
                .filter(|&(&right, _)| right > left)
                .map(|(&right, &score)| priority((right, score)))
                .max(),
            Self::Dense(rows) => rows[left]
                .iter()
                .copied()
                .enumerate()
                .skip(left + 1)
                .filter(|&(_, score)| score != 0)
                .map(priority)
                .max(),
        }
    }

    fn merge(&mut self, left: usize, right: usize) {
        // A missing edge is below the cutoff. Keep only common neighbors,
        // with the smaller of the two scores to each.
        match self {
            Self::Dense(rows) => {
                let dropped = std::mem::take(&mut rows[right]);
                for (other, right_score) in dropped.into_iter().enumerate() {
                    let score = rows[left][other].min(right_score);
                    rows[left][other] = score;
                    if !rows[other].is_empty() {
                        rows[other][left] = score;
                        rows[other][right] = 0;
                    }
                }
            }
            Self::Sparse(rows) => {
                rows[left].remove(&right);
                let mut dropped = std::mem::take(&mut rows[right]);
                dropped.remove(&left);
                let mut retained = std::mem::take(&mut rows[left]);
                retained.retain(|&other, previous| {
                    let Some(&right_score) = dropped.get(&other) else {
                        rows[other].remove(&left);
                        return false;
                    };
                    if right_score < *previous {
                        *previous = right_score;
                        rows[other].insert(left, right_score);
                    }
                    true
                });
                rows[left] = retained;
                for (other, _) in dropped {
                    rows[other].remove(&right);
                }
            }
        }
    }
}

struct Partition {
    parents: Vec<usize>,
    sizes: Vec<usize>,
    scores: Vec<u16>,
}

impl Partition {
    fn new(count: usize) -> Self {
        Self {
            parents: (0..count).collect(),
            sizes: vec![1; count],
            scores: vec![10_000; count],
        }
    }

    fn root(&mut self, mut member: usize) -> usize {
        while self.parents[member] != member {
            let parent = self.parents[member];
            self.parents[member] = self.parents[parent];
            member = self.parents[member];
        }
        member
    }

    fn join(&mut self, left: usize, right: usize, score: u16) {
        self.scores[left] = self.scores[left].min(self.scores[right]).min(score);
        if left != right {
            self.parents[right] = left;
            self.sizes[left] += self.sizes[right];
        }
    }

    fn into_groups(mut self) -> Vec<Group> {
        let mut members = vec![Vec::new(); self.parents.len()];
        for member in 0..members.len() {
            let root = self.root(member);
            if self.sizes[root] > 1 {
                members[root].push(member);
            }
        }
        self.scores
            .into_iter()
            .zip(members)
            .filter(|(_, group)| !group.is_empty())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_linkage_updates_the_priority_to_the_weakest_cross_pair() {
        let matches = vec![
            (9_900, 0, 1),
            (9_500, 0, 2),
            (9_100, 1, 2),
            (9_200, 0, 3),
            (9_300, 2, 3),
        ];
        for count in [4, 16] {
            let groups = Algorithm::CompleteLinkage
                .groups(count, std::iter::once(matches.clone()), || Ok::<_, ()>(()))
                .unwrap();
            assert_eq!(groups, vec![(9_900, vec![0, 1]), (9_300, vec![2, 3])]);
        }
    }

    #[test]
    fn component_uses_the_weakest_edge_even_after_all_members_join() {
        let matches = vec![(9_583, 0, 1), (9_583, 0, 2), (9_166, 1, 2)];
        let groups = Algorithm::ConnectedComponents
            .groups(3, std::iter::once(matches), || Ok::<_, ()>(()))
            .unwrap();
        assert_eq!(groups, vec![(9_166, vec![0, 1, 2])]);
    }
}
