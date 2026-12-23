//! How Pacer was used on one day, from the store and the settings.

use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

use pacer_domain::price::{Prices, claude_name};
use pacer_domain::{AccountLink, Day, ModelId, UtcMs};
use pacer_engine::missing::{Missing, missing};
use pacer_engine::price_list;
use pacer_engine::usage::{Question, Report, usage};
use pacer_platform_native::{Locations, SystemClock};
use pacer_ports::{Clock, Dim, Grain, Views};
use pacer_reports::daily::{Daily, Model, OfModel, Parts};
use pacer_reports::words::{Installed, Plan, Source};
use pacer_source_claude::settings::Plugin;
use pacer_store_sqlite::SqliteStore;

use super::{folder, switches};
use crate::online::Thing;
use crate::setup::{self, Claude, Record};
use crate::{prices, update, usage as command};

const HOUR_MS: i64 = 60 * 60 * 1000;

/// What is asked for it.
pub struct Asked {
    store: Arc<SqliteStore>,
    here: setup::Here,
}

impl Asked {
    pub fn new(store: Arc<SqliteStore>) -> Option<Self> {
        let here = setup::Here::find().ok()?;
        Some(Self { store, here })
    }

    /// What there is and was not understood, of all time.
    pub fn missing(&self) -> Option<Missing> {
        missing(self.store.as_ref(), None, SystemClock.now()).ok()
    }

    /// `None` when the store does not answer. There is another day.
    pub fn day(&self, day: Day) -> Option<Daily> {
        let now = SystemClock.now();
        let by = |dim| {
            let question = Question {
                days: Some((day, day)),
                grain: Grain::Whole,
                zone: command::zone(now),
                by: vec![dim],
                only: vec![],
            };
            usage(self.store.as_ref(), &question).ok()
        };
        let models = by(Dim::Model)?;
        let saved = fs::read_to_string(self.here.data.join(prices::FILE)).ok();
        let list = Prices::from(&price_list(saved.as_deref()).0);
        let models = models.rows.iter().map(|row| {
            let name = row.by.first().and_then(Option::as_ref);
            let id = name.map(|name| ModelId::new(name.id.as_str()));
            OfModel {
                model: Model::of(&list, id.as_ref()),
                usage: row.usage,
            }
        });
        let models: Vec<_> = models.collect();
        let unpriced_models = unpriced_models(&by(Dim::Model)?);
        let accounts = named(&by(Dim::Account)?);
        Some(Daily {
            day,
            installed: installed(),
            parts: self.parts(),
            plans: self.plans(&accounts),
            sources: self.sources(now),
            accounts: accounts.len(),
            sessions: named(&by(Dim::Session)?).len(),
            projects: named(&by(Dim::Project)?).len(),
            unpriced_models,
            store_mb: self.size() / 1_000_000,
            models,
        })
    }

    fn parts(&self) -> Parts {
        let claude = Claude::in_files(&self.here);
        let record = Record::read(&self.here.data).ok().flatten();
        let consent = switches(&folder(&self.here.places));
        let store = self.store.as_ref();
        let updates = update::Here::find().is_ok_and(|here| here.updates_itself(store));
        Parts {
            service: record.is_some_and(|record| record.service),
            readings_plugin: claude.has_plugin(Plugin::Readings),
            agents_plugin: claude.has_plugin(Plugin::Agents),
            statusline_step: claude.has_step(),
            background_requests: claude.tells(),
            limits_online: Thing::Limits.is_on(store),
            prices_online: Thing::Prices.is_on(store),
            automatic_updates: updates,
            crash_reports: consent.crashes,
        }
    }

    /// Of the accounts that were used. What each was called last is what it is.
    fn plans(&self, used: &BTreeSet<String>) -> BTreeSet<Plan> {
        let links = self.store.account_links();
        let mut links: Vec<AccountLink> = links.map(|links| links.value).unwrap_or_default();
        links.sort_by_key(|link| link.at);
        let plans = used.iter().filter_map(|account| {
            let mut of_it = links.iter().rev();
            of_it.find_map(|link| {
                let plan = link.plan.as_deref()?;
                (link.account.as_ref()?.as_str() == account).then(|| Plan::of(plan))
            })
        });
        plans.collect()
    }

    /// Who told of a limit in the last day and a half.
    fn sources(&self, now: UtcMs) -> BTreeSet<Source> {
        let readings = self.store.latest_limits(None, now);
        let readings = readings.map(|readings| readings.value).unwrap_or_default();
        let fresh = readings.iter().filter(|it| now.0 - it.at.0 < 36 * HOUR_MS);
        fresh.map(|it| Source::of(it.source.as_str())).collect()
    }

    fn size(&self) -> u64 {
        let files = ["store.sqlite", "store.sqlite-wal"];
        let files = files.map(|name| fs::metadata(self.here.data.join(name)));
        files.iter().flatten().map(fs::Metadata::len).sum()
    }
}

fn installed() -> Installed {
    let word = update::Here::find().map(|here| here.installed_by());
    Installed::of(word.unwrap_or_default())
}

/// Those that are known. What nobody knows the account of is of none.
fn named(report: &Report) -> BTreeSet<String> {
    let names = report
        .rows
        .iter()
        .filter_map(|row| row.by.first()?.as_ref());
    names.map(|name| name.id.clone()).collect()
}

/// How many models that something was used of on that day had no price, where one model
/// by several names is one. Of a request that has no model nothing can be said.
fn unpriced_models(report: &Report) -> usize {
    let names = report.rows.iter().filter(|row| row.usage.unpriced > 0);
    let names = names.filter_map(|row| row.by.first()?.as_ref());
    // Never `<synthetic>`, which is not a model (correctness rule 2).
    let names = names.filter(|name| name.id != "<synthetic>");
    let names = names.map(|name| claude_name(&name.id).unwrap_or_else(|| name.id.clone()));
    names.collect::<BTreeSet<_>>().len()
}

/// For a command, which has no store open.
pub fn of_store(here: &Locations, day: Day) -> Option<Daily> {
    if !SqliteStore::is_in(&here.data) {
        return None;
    }
    let store = Arc::new(SqliteStore::open(&here.data).ok()?);
    Asked::new(store)?.day(day)
}

#[cfg(test)]
mod tests {
    use pacer_domain::{RequestId, Zone};
    use pacer_engine::Rules;
    use pacer_ports::testing::{MemoryStore, request};
    use pacer_ports::{Batch, Store, WriterRole};

    use super::*;

    /// As Pacer 0.9 counts `data.unpriced_model`: each model without a price, once, by the
    /// name the list would give it, and any model, not only a versioned Claude's.
    #[test]
    fn the_day_counts_the_models_that_have_no_price() {
        let day = Day(20_900);
        let at = day.0 * 86_400_000 + 3_600_000;
        let store = MemoryStore::default();
        let rules = Rules::new(&pacer_engine::price_list(None).0);
        let models = [
            "claude-opus-5-5", // priced
            "claude-opus-9-9",
            "claude-opus-9-9[1m]", // the same model
            "claude-opus-9-9-20261221",
            "acme-private-model-7", // not a Claude, and counted: nothing of it is told
            "<synthetic>",
        ];
        for (number, model) in models.iter().enumerate() {
            let id = RequestId::new(format!("r{number}"), None);
            let mut request = request(at + number as i64, id, 10);
            request.model = Some(pacer_domain::ModelId::new(*model));
            let batch = Batch {
                facts: vec![request.into()],
                ..Batch::default()
            };
            let mut ledger = store.writer(WriterRole::Command).unwrap();
            ledger.apply(batch, &rules).unwrap();
        }
        let question = Question {
            days: Some((day, day)),
            grain: Grain::Whole,
            zone: Zone::utc(),
            by: vec![Dim::Model],
            only: vec![],
        };
        let report = usage(&store, &question).unwrap();
        assert_eq!(unpriced_models(&report), 2);
    }
}
