//! The rules that turn facts into totals: prices and projects, both from
//! `pacer-domain`.

use std::sync::{PoisonError, RwLock, RwLockReadGuard};

use pacer_domain::price::{PriceFile, PriceFileError, Prices};
use pacer_domain::{
    FolderObservation, ModelId, NanoUsd, PROJECT_RULES, ProjectId, ProviderId, Request, UtcMs,
    WriterId, projects_of,
};
use pacer_ports::Deriver;

/// The prices to use: those this build carries, or newer ones from `saved`, the
/// text of a copy that was downloaded before. A copy that cannot be read costs
/// nothing but itself, and whoever shows the costs should say so.
pub fn price_list(saved: Option<&str>) -> (PriceFile, Option<PriceFileError>) {
    let bundled = PriceFile::bundled();
    match saved.map(PriceFile::read) {
        None => (bundled, None),
        Some(Ok(saved)) => (bundled.newest(saved), None),
        Some(Err(error)) => (bundled, Some(error)),
    }
}

/// What a store is given to count by.
pub struct Rules {
    prices: RwLock<Prices>,
}

impl Rules {
    pub fn new(prices: &PriceFile) -> Self {
        Self {
            prices: RwLock::new(Prices::from(prices)),
        }
    }

    /// Other prices from now on. Only between two times that something is taken in: a store
    /// takes nothing while its totals follow other rules than it is given. The next time
    /// begins with counting anew what was used of the models whose prices changed.
    pub fn count_by(&self, prices: &PriceFile) {
        let prices = Prices::from(prices);
        *self.prices.write().unwrap_or_else(PoisonError::into_inner) = prices;
    }

    fn prices(&self) -> RwLockReadGuard<'_, Prices> {
        self.prices.read().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Deriver for Rules {
    fn cost_version(&self, provider: &ProviderId, model: &ModelId) -> u64 {
        self.prices().cost_version(provider, model)
    }

    fn project_version(&self) -> u64 {
        PROJECT_RULES
    }

    fn cost(&self, request: &Request) -> Option<NanoUsd> {
        self.prices().cost(request)
    }

    fn projects(
        &self,
        writer: &WriterId,
        folder: &str,
        looks: &[&FolderObservation],
    ) -> Vec<(UtcMs, ProjectId)> {
        projects_of(writer, folder, looks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: &str = r#"{"schema":1,"asOf":"2099-01-01","records":[{"model":"model-a",
        "effectiveFrom":"2026-01-01","perMTok":{"input":2,"output":4,"cacheRead":1,
        "cacheWrite5m":1,"cacheWrite1h":1}}]}"#;

    #[test]
    fn a_newer_saved_price_list_is_used_and_a_broken_one_is_reported() {
        let (agent, model) = (ProviderId::new("agent"), ModelId::new("model-a"));
        let version = |saved| Rules::new(&price_list(saved).0).cost_version(&agent, &model);
        assert_eq!(version(None), 0);
        assert_ne!(version(Some(SAVED)), 0);

        let older = SAVED.replace("2099", "2001");
        assert_eq!(version(Some(&older)), 0);

        let (prices, problem) = price_list(Some("<html>"));
        assert_eq!(problem, Some(PriceFileError::NotAPriceFile));
        assert_eq!(prices, PriceFile::bundled());
    }
}
