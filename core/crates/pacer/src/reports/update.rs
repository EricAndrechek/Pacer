//! An update that failed, by the step that did.

use pacer_ports::NetworkError;
use pacer_reports::problem::{Problem, UpdateStep};
use pacer_reports::words::Doing;
use pacer_update::UpdateError;

use super::problem;

pub fn update_failed(error: &UpdateError) {
    let (step, doing, code) = match error {
        UpdateError::Network { what, why } => match why {
            NetworkError::Status(status) => {
                (UpdateStep::Download, Some(*what), Some(i32::from(*status)))
            }
            NetworkError::WrongSize => (UpdateStep::Download, Some(*what), None),
            // This computer has no network now, or one that looks into everything.
            NetworkError::Unreachable | NetworkError::TooSlow | NetworkError::NotSecure => return,
        },
        UpdateError::FeedNotOurs => (UpdateStep::FeedNotOurs, None, None),
        UpdateError::FeedUnreadable => (UpdateStep::FeedUnreadable, None, None),
        UpdateError::FeedTooNew => (UpdateStep::FeedTooNew, None, None),
        UpdateError::FeedOfAnotherChannel => (UpdateStep::FeedOfAnotherChannel, None, None),
        UpdateError::FeedOlder => (UpdateStep::FeedOlder, None, None),
        UpdateError::FeedExpired => (UpdateStep::FeedExpired, None, None),
        UpdateError::BuildNotOurs => (UpdateStep::BuildNotOurs, None, None),
        UpdateError::BuildDoesNotRun { .. } => (UpdateStep::BuildDoesNotRun, None, None),
        UpdateError::Disk { what, code } => (UpdateStep::Disk, Some(*what), *code),
        // It is updated, or about to be.
        UpdateError::Busy | UpdateError::AlreadyReplaced => return,
    };
    let doing = doing.and_then(Doing::of);
    problem(Problem::Update { step, doing, code });
}
