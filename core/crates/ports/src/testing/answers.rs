//! Everything a store answers, as one value two stores can be compared by.

use std::collections::BTreeSet;

use pacer_domain::{
    AccountLink, LIMIT_BUCKET_MS, LimitId, LimitReading, MachineObservation, ModelId, ProjectId,
    ProviderError, SettingChange, UtcMs, Zone, write_record,
};

use super::conformance::ok;
use super::generate::{self, START};
use crate::{
    Cursor, Dim, Filter, FolderLooks, Grain, SessionQuery, SessionSummary, UsageQuery, UsageRow,
    Views,
};

/// Every question a store can be asked, over everything [`generate`] makes up.
#[derive(Debug, PartialEq)]
pub struct Answers {
    usage: Vec<Vec<UsageRow>>,
    latest: Vec<LimitReading>,
    history: Vec<LimitReading>,
    sessions: Vec<SessionSummary>,
    links: Vec<AccountLink>,
    folders: Vec<FolderLooks>,
    machines: Vec<MachineObservation>,
    errors: Vec<ProviderError>,
    settings: Vec<Option<SettingChange>>,
    all_settings: Vec<SettingChange>,
    records: Vec<String>,
}

pub fn answers(store: &dyn Views) -> Answers {
    let one = |by: Dim| vec![by];
    let groups = [
        vec![],
        one(Dim::Provider),
        one(Dim::Session),
        vec![Dim::Model, Dim::Account],
        vec![Dim::Account, Dim::Project],
        vec![Dim::Session, Dim::Project],
    ];
    let new_york = Zone::with_changes(-300, [(UtcMs(1_772_953_200_000), -240)]);
    let second_day = new_york.slots_of(new_york.day_of(UtcMs(1_772_953_200_000)));
    let filters = [
        Filter::default(),
        Filter {
            accounts: Some([generate::account(0)].into()),
            ..Filter::default()
        },
        Filter {
            models: Some([ModelId::new("model-a")].into()),
            projects: Some(
                ["git:git.example/acme/app", "w1:/w/globex"]
                    .map(ProjectId::new)
                    .into(),
            ),
            ..Filter::default()
        },
        Filter {
            sessions: Some([generate::session(1), generate::session(2)].into()),
            providers: Some([generate::provider()].into()),
            ..Filter::default()
        },
        Filter {
            projects: Some(BTreeSet::new()),
            ..Filter::default()
        },
    ];

    let mut usage = Vec::new();
    for filter in &filters {
        for by in &groups {
            for (grain, span) in [
                (Grain::Slot, Some(second_day)),
                (Grain::Day, None),
                (Grain::Month, None),
                (Grain::Whole, None),
                (Grain::Whole, Some(second_day)),
            ] {
                for zone in [&Zone::fixed(345), &new_york] {
                    let (filter, zone, by) = (filter.clone(), zone.clone(), by.clone());
                    usage.push(
                        ok(store.usage(&UsageQuery {
                            filter,
                            span,
                            grain,
                            zone,
                            by,
                            ..UsageQuery::default()
                        }))
                        .value,
                    );
                }
            }
        }
    }

    let second_noon = UtcMs(START + 24 * 3_600_000);
    let mut latest = Vec::new();
    for until in [second_noon, UtcMs(i64::MAX)] {
        for account in [None, Some(generate::account(0)), Some(generate::account(1))] {
            latest.extend(ok(store.latest_limits(account.as_ref(), until)).value);
        }
    }
    let limits: BTreeSet<_> = latest.iter().map(LimitReading::limit).collect();
    let mut history = Vec::new();
    for limit in &limits {
        for since in [UtcMs(0), second_noon] {
            let whole = ok(store.limit_history(limit, since)).value;
            assert_eq!(
                pages(store, limit, since, 2),
                whole,
                "{limit:?} from {since:?}"
            );
            history.extend(whole);
        }
    }

    let mut sessions = Vec::new();
    for filter in filters {
        // Page by page, the way a list is read.
        let mut query = SessionQuery {
            filter,
            span: None,
            limit: 2,
            after: None,
        };
        loop {
            let page = ok(store.sessions(&query)).value;
            let Some(last) = page.last() else { break };
            query.after = Some(last.place());
            sessions.extend(page);
            assert!(sessions.len() < 1_000, "the pages never end");
        }
    }

    let settings = generate::scopes()
        .iter()
        .map(|scope| ok(store.setting(generate::SETTING, scope)))
        .collect();
    let (records, _) = ok(store.records_after(Cursor::default(), usize::MAX));
    let mut records: Vec<_> = records.iter().map(write_record).collect();
    records.sort();
    Answers {
        usage,
        latest,
        history,
        sessions,
        links: ok(store.account_links()).value,
        folders: ok(store.folders()).value,
        machines: ok(store.machines()).value,
        errors: ok(store.errors(second_noon)).value,
        settings,
        all_settings: ok(store.settings()).value,
        records,
    }
}

/// Every reading of `limit` from `since` on, read in pages of about `most`, one after the other.
pub(crate) fn pages(
    store: &dyn Views,
    limit: &LimitId,
    since: UtcMs,
    most: usize,
) -> Vec<LimitReading> {
    let (mut all, mut from) = (Vec::new(), since);
    loop {
        let page = ok(store.limit_page(limit, from..UtcMs(i64::MAX), most)).value;
        assert!(
            !page.readings.is_empty() || page.more_from.is_none(),
            "{page:?}"
        );
        assert!(page.readings.iter().all(|it| it.at >= from), "{page:?}");
        all.extend(page.readings);
        let Some(next) = page.more_from else {
            return all;
        };
        assert!(
            next > from && next.0 % LIMIT_BUCKET_MS == 0,
            "{next:?} after {from:?}"
        );
        assert!(all.iter().all(|it| it.at < next), "{next:?}");
        from = next;
    }
}
