use pacer_domain::{FolderObservation, ProviderId, UtcMs, WriterId};

/// Looks at folders on this machine's disk, to write down what git says about
/// them while they exist.
pub trait Folders: Send + Sync {
    /// One look at `folder`, a path as requests of `provider` name it.
    ///
    /// `None` when it cannot be looked at now: its disk is missing or slow, or
    /// this user may not read it. Then nothing is known, not even that it is
    /// gone, so nothing should be stored; ask again another time. Takes a few
    /// milliseconds, and never more than a few seconds.
    fn look(
        &self,
        provider: &ProviderId,
        writer: &WriterId,
        at: UtcMs,
        folder: &str,
    ) -> Option<FolderObservation>;
}
