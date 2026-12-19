//! Which of the feed's releases this machine takes.

use pacer_domain::UtcMs;

use crate::feed::{Build, Feed, Release};
use crate::{Asked, Version};

#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    /// Nothing newer. `pulled`: this version was taken back, and what replaces it
    /// is not out yet.
    Newest {
        pulled: bool,
    },
    Take {
        version: Version,
        build: Build,
    },
    /// There is a newer one, and this machine's turn has not come.
    NotYet {
        version: Version,
        turn: UtcMs,
    },
    /// Only versions that this one cannot go to. The install script can.
    TooOld {
        newest: Version,
    },
}

/// Never an older one, never one that was pulled, and the newest that is left.
/// Someone who asks does not wait for a turn: the turns are there so that a bad
/// release is noticed while few machines have it, and one person is one machine.
pub(crate) fn choose(
    feed: &Feed,
    running: Version,
    target: &str,
    machine: &str,
    now: UtcMs,
    asked: Asked,
) -> Choice {
    let mut newer: Vec<(&Release, &Build)> = feed
        .releases
        .iter()
        .filter(|release| release.version > running && !release.pulled)
        .filter_map(|release| Some((release, release.builds.get(target)?)))
        .collect();
    newer.sort_by_key(|(release, _)| std::cmp::Reverse(release.version));
    let Some((newest, _)) = newer.first().copied() else {
        let this = |release: &&Release| release.version == running;
        return Choice::Newest {
            pulled: feed.releases.iter().find(this).is_some_and(|it| it.pulled),
        };
    };
    newer.retain(|(release, _)| release.minimum.is_none_or(|minimum| minimum <= running));
    let its_turn = |release: &Release| asked == Asked::ByPerson || release.turn(machine) <= now;
    match newer.iter().find(|(release, _)| its_turn(release)) {
        Some((release, build)) => Choice::Take {
            version: release.version,
            build: (*build).clone(),
        },
        None => newer.first().map_or(
            Choice::TooOld {
                newest: newest.version,
            },
            |(release, _)| Choice::NotYet {
                version: release.version,
                turn: release.turn(machine),
            },
        ),
    }
}

#[cfg(test)]
mod tests;
