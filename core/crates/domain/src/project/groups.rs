//! Names put together into projects.

use std::collections::BTreeMap;

use super::name;
use crate::{ProjectId, UtcMs};

/// Groups of names, and which of them may never be put together. What is said
/// first holds: a later word that goes against it is ignored.
pub(super) struct Groups {
    names: BTreeMap<ProjectId, usize>,
    /// For each name the one it was put under, or itself.
    under: Vec<usize>,
    size: Vec<usize>,
    /// Whether the group holds an address. True for the name at its top.
    has_address: Vec<bool>,
    apart: Vec<(usize, usize)>,
    /// What each name is now part of.
    into: BTreeMap<ProjectId, ProjectId>,
    /// Every name something is part of, the most telling first.
    targets: Vec<ProjectId>,
}

impl Groups {
    pub fn new(names: impl Iterator<Item = ProjectId>) -> Self {
        let mut names: BTreeMap<_, _> = names.map(|name| (name, 0)).collect();
        for (number, (_, at)) in names.iter_mut().enumerate() {
            *at = number;
        }
        Self {
            under: (0..names.len()).collect(),
            size: vec![1; names.len()],
            has_address: names.keys().map(name::is_address).collect(),
            names,
            apart: Vec::new(),
            into: BTreeMap::new(),
            targets: Vec::new(),
        }
    }

    /// The name at the top of the group; `None` for a name that is not here.
    fn top(&self, name: &ProjectId) -> Option<usize> {
        self.names.get(name).map(|number| self.top_of(*number))
    }

    fn top_of(&self, mut number: usize) -> usize {
        while self.under[number] != number {
            number = self.under[number];
        }
        number
    }

    /// Puts two names together, if nothing said before keeps them apart. Whether
    /// they are one now.
    pub fn join(&mut self, a: &ProjectId, b: &ProjectId) -> bool {
        let (Some(a), Some(b)) = (self.top(a), self.top(b)) else {
            return false;
        };
        if a != b {
            if self.kept_apart(a, b) {
                return false;
            }
            let (small, large) = if self.size[a] < self.size[b] {
                (a, b)
            } else {
                (b, a)
            };
            self.under[small] = large;
            self.size[large] += self.size[small];
            self.has_address[large] |= self.has_address[small];
        }
        true
    }

    /// As [`Self::join`], where `name` is now part of `into`, which the project
    /// is shown as.
    pub fn fold(&mut self, name: &ProjectId, into: &ProjectId) {
        if name != into && self.join(name, into) {
            self.into
                .entry(name.clone())
                .or_insert_with(|| into.clone());
            self.targets.push(into.clone());
        }
    }

    pub fn is_folded(&self, name: &ProjectId) -> bool {
        self.into.contains_key(name)
    }

    pub fn keep_apart(&mut self, a: &ProjectId, b: &ProjectId) {
        if let (Some(a), Some(b)) = (self.top(a), self.top(b))
            && a != b
        {
            self.apart.push((a, b));
        }
    }

    fn kept_apart(&self, a: usize, b: usize) -> bool {
        self.apart.iter().any(|(one, other)| {
            let pair = (self.top_of(*one), self.top_of(*other));
            pair == (a, b) || pair == (b, a)
        })
    }

    pub fn are_one(&self, a: &ProjectId, b: &ProjectId) -> bool {
        self.top(a) == self.top(b)
    }

    /// Two projects, and nobody said they are.
    pub fn are_undecided(&self, a: &ProjectId, b: &ProjectId) -> bool {
        match (self.top(a), self.top(b)) {
            (Some(a), Some(b)) => a != b && !self.kept_apart(a, b),
            _ => false,
        }
    }

    pub fn has_address(&self, name: &ProjectId) -> bool {
        self.top(name).is_some_and(|top| self.has_address[top])
    }

    /// For each name the one its group is shown as.
    pub fn shown_as(
        &self,
        first_seen: &BTreeMap<ProjectId, UtcMs>,
    ) -> BTreeMap<ProjectId, ProjectId> {
        let mut shown: BTreeMap<usize, &ProjectId> = BTreeMap::new();
        for target in &self.targets {
            if let Some(top) = self.top(target) {
                shown.entry(top).or_insert_with(|| self.end_of(target));
            }
        }
        // A group nothing was folded in: an address if there is one, else the
        // folder that was found last, because a folder that was moved is found
        // again in its new place.
        let mut rest: BTreeMap<usize, Vec<&ProjectId>> = BTreeMap::new();
        for (name, number) in &self.names {
            rest.entry(self.top_of(*number)).or_default().push(name);
        }
        for (top, names) in rest {
            let best = names.into_iter().max_by(|a, b| {
                let rank = |name| (name::is_address(name), first_seen.get(name));
                rank(*a).cmp(&rank(*b)).then(b.cmp(a))
            });
            if let Some(best) = best {
                shown.entry(top).or_insert(best);
            }
        }
        let shown_as = |(name, number): (&ProjectId, &usize)| {
            let shown = shown.get(&self.top_of(*number)).copied().unwrap_or(name);
            (name.clone(), shown.clone())
        };
        self.names.iter().map(shown_as).collect()
    }

    /// Follows what each name is part of to the last one. Where that goes in a
    /// circle, as after a rename and back, the first one stands.
    fn end_of<'a>(&'a self, first: &'a ProjectId) -> &'a ProjectId {
        let mut end = first;
        for _ in 0..self.into.len() {
            match self.into.get(end) {
                Some(next) if next == first => return first,
                Some(next) => end = next,
                None => return end,
            }
        }
        first
    }
}
