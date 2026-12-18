//! Everything a store answers, as one value two stores can be compared by.

use pacer_domain::{ModelId, ProjectId, SettingChange, UtcMs, WindowId, Zone, write_record};

use super::conformance::ok;
use super::generate::{self, START};
use crate::{
    Cursor, Dim, Filter, Grain, SessionQuery, SessionSummary, UsageQuery, UsageRow, Views,
};

/// Every question a store can be asked, over everything [`generate`] makes up.
#[derive(Debug, PartialEq)]
pub struct Answers {
    usage: Vec<Vec<UsageRow>>,
    latest: Vec<pacer_domain::LimitReading>,
    history: Vec<pacer_domain::LimitReading>,
    sessions: Vec<SessionSummary>,
    settings: Vec<Option<SettingChange>>,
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
            account: Some(generate::account(0)),
            ..Filter::default()
        },
        Filter {
            model: Some(ModelId::new("model-a")),
            project: Some(ProjectId::new("git:git.example/acme/app")),
            ..Filter::default()
        },
        Filter {
            session: Some(generate::session(1)),
            provider: Some(generate::provider()),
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
                        }))
                        .value,
                    );
                }
            }
        }
    }

    let window = WindowId::new("week");
    let accounts = [generate::account(0), generate::account(1)];
    let mut latest = ok(store.latest_limits(None)).value;
    let mut history = Vec::new();
    for account in &accounts {
        latest.extend(ok(store.latest_limits(Some(account))).value);
        for since in [0, START + 24 * 3_600_000] {
            history.extend(ok(store.limit_history(account, &window, UtcMs(since))).value);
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
        settings,
        records,
    }
}
