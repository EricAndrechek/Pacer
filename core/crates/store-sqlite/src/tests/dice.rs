//! Random facts and questions, made by throwing dice and not by strategies for each
//! field: there are some eighty fields, and nearly every one has "missing" among its
//! values. A 0 is the first choice everywhere, so a failure shrinks to a plain case.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use pacer_domain::{
    AccountId, AccountLink, Amount, AtEnd, ErrorKind, Evidence, Extras, Fact, FolderObservation,
    FolderState, LimitReading, LimitScope, LoginId, MachineObservation, ModelId, ProjectId,
    ProviderError, ProviderId, Remote, RemoteAddress, ReportedCost, Repository, Request, RequestId,
    SessionEvent, SessionEventKind, SessionId, SettingChange, SettingScope, Slot, SlotSpan,
    SourceId, StoreFile, TRANSCRIPT, Tokens, TurnId, Unit, UsageTotal, UtcMs, WindowId, WindowKind,
    WriterId, Zone,
};
use pacer_ports::testing::FlatRules;
use pacer_ports::{
    Batch, Checkpoint, Dim, Filter, Gap, Gaps, Grain, Mark, SessionQuery, UsageQuery, Why,
};
use serde_json::json;

/// 2026-03-07 12:00 UTC, the day before New York's clocks change.
pub const START: i64 = 1_772_884_800_000;

pub struct Dice(std::vec::IntoIter<u8>);

impl Dice {
    pub fn new(throws: Vec<u8>) -> Self {
        Self(throws.into_iter())
    }

    /// The same throws for the same number, everywhere.
    pub fn seeded(seed: u64, throws: usize) -> Self {
        let mut state = seed;
        let throw = || {
            // SplitMix64
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mixed = (state ^ state >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            let mixed = (mixed ^ mixed >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
            (mixed ^ mixed >> 31) as u8
        };
        Self::new(std::iter::repeat_with(throw).take(throws).collect())
    }

    /// A number below `sides`.
    pub fn throw(&mut self, sides: u8) -> u8 {
        self.0.next().unwrap_or(0) % sides
    }

    fn pick<T: Clone>(&mut self, from: &[T]) -> T {
        from[usize::from(self.throw(from.len() as u8))].clone()
    }

    /// One time in `times`.
    fn rarely<T>(&mut self, times: u8, make: impl FnOnce(&mut Self) -> T) -> Option<T> {
        (self.throw(times) + 1 == times).then(|| make(self))
    }

    fn some_of<T: Clone + Ord>(&mut self, all: &[T]) -> BTreeSet<T> {
        all.iter().filter(|_| self.throw(2) == 1).cloned().collect()
    }

    fn provider(&mut self) -> ProviderId {
        ProviderId::new(self.pick(&["claude-code", "claude-code", "codex"]))
    }

    fn writers(&mut self) -> (WriterId, Vec<WriterId>) {
        let names = self.pick(&[
            &["w1"][..],
            &["w2"],
            &["w1"],
            &["w1", "w2"],
            &["w1", "w2", "w3"],
        ]);
        let mut writers = names.iter().map(|name| WriterId::new(*name));
        (writers.next().unwrap(), writers.collect())
    }

    /// Few enough to meet, in three days; some are in one minute, some in one slot.
    pub fn at(&mut self) -> UtcMs {
        let near = self.pick(&[0, 20_000, 61_000, 899_999]);
        UtcMs(START + i64::from(self.throw(16)) * 13_500_000 + near)
    }

    fn session(&mut self) -> SessionId {
        SessionId::new(self.pick(&SESSIONS))
    }

    fn account(&mut self) -> AccountId {
        AccountId::in_realm("anthropic", self.pick(&ACCOUNTS))
    }

    fn login(&mut self) -> LoginId {
        LoginId::new(self.pick(&["desktop", "ci"]))
    }

    fn folder(&mut self) -> String {
        self.pick(&FOLDERS).to_owned()
    }

    fn model(&mut self) -> ModelId {
        ModelId::new(self.pick(&MODELS))
    }

    fn extras(&mut self, provider: &ProviderId) -> Extras {
        let mut extras = Extras::default();
        for (name, values) in [
            (
                "effort",
                [json!("high"), json!("low"), json!("a \"b\", \\c\u{1f}é")],
            ),
            (
                "took_ms",
                [json!(-0.0), json!(1234.5678901), json!(u64::MAX)],
            ),
            (
                "from",
                [json!({"at": 1.5, "n": [1, null]}), json!({}), json!("")],
            ),
        ] {
            if let Some(value) = self.rarely(5, |dice| dice.pick(&values)) {
                extras.set(provider, name, value);
            }
        }
        extras
    }

    fn count(&mut self) -> Option<u64> {
        let many = [0, 1, 3, 250, 100_000];
        (self.throw(3) > 0).then(|| self.pick(&many))
    }

    fn tokens(&mut self) -> Tokens {
        Tokens {
            input: self.count(),
            output: self.count(),
            cache_read: self.count(),
            cache_write_5m: self.count(),
            cache_write_1h: self.count(),
            input_mixed: self.rarely(4, |dice| dice.count()).flatten(),
            thinking: self.count(),
        }
    }

    fn cost(&mut self) -> Option<ReportedCost> {
        self.rarely(6, |dice| ReportedCost {
            amount: dice.pick(&[0.5, 0.0, 1.0 / 3.0]),
            unit: Unit::usd(),
            extras: Extras::default(),
        })
    }

    fn request_id(&mut self) -> RequestId {
        let names = ["line-1", UUIDS[0], "req_01FzqnM7d2wTYXKJwG9ovmUZ"];
        let known = self.rarely(6, |dice| RequestId::known_as(dice.pick(&names)));
        if let Some(id) = known {
            return match self.rarely(6, |dice| dice.throw(2)) {
                Some(part) => id.part(part.into()),
                None => id,
            };
        }
        let message = self.pick(&[None, None, Some("m1"), Some("msg_01FzqnM7d2wTYXKJwG9ovmUZ")]);
        let request = self.pick(&["r1", "req_01FzqnM7d2wTYXKJwG9ovmUZ", UUIDS[1], "ré/2"]);
        let id = RequestId::new(request, message.map(str::to_owned));
        match self.rarely(6, |dice| dice.throw(2)) {
            Some(part) => id.part(part.into()),
            None => id,
        }
    }

    fn request(&mut self) -> Request {
        let (provider, (writer, other_writers)) = (self.provider(), self.writers());
        Request {
            writer,
            other_writers,
            source: SourceId::new(self.pick(&[TRANSCRIPT, TRANSCRIPT, "telemetry"])),
            reader: self.pick(&[2, 2, 3]),
            at: self.at(),
            id: self.request_id(),
            session: (self.throw(6) < 5).then(|| self.session()),
            other_sessions: match self.throw(6) {
                0 => vec![SessionId::new("s-old"), SessionId::new("s-older")],
                _ => vec![],
            },
            turn: (self.throw(2) == 1).then(|| TurnId::new(self.pick(&["t1", UUIDS[0]]))),
            model: (self.throw(8) < 7).then(|| self.model()),
            folder: (self.throw(4) < 3).then(|| self.folder()),
            other_folders: self
                .rarely(6, |_| "/w/before".to_owned())
                .into_iter()
                .collect(),
            login: self.rarely(4, Self::login),
            client: self.rarely(3, |dice| dice.pick(&["2.1.352", "2.1.353"]).to_owned()),
            finished: self.throw(3) < 2,
            tokens: self.tokens(),
            speed: self.rarely(5, |_| "fast".to_owned()),
            region: self.rarely(5, |_| "us".to_owned()),
            cost: self.cost(),
            extras: self.of_helper(&provider),
            provider,
        }
    }

    /// What a request says besides, often that a helper asked.
    fn of_helper(&mut self, provider: &ProviderId) -> Extras {
        let mut extras = self.extras(provider);
        if self.throw(2) == 1 {
            let (name, value) = self.pick(&marks());
            extras.set(provider, name, value);
        }
        extras
    }

    /// One of those that make up nearly all of a real history: they differ in little
    /// but their numbers, so several are counted in one sum.
    fn plain_request(&mut self) -> Request {
        let id = self.pick(&["r1", "r2", "r3", "r4", "r5", "r6"]);
        let mut request = request_named(UtcMs(START), id.to_owned());
        request.at = UtcMs(START + i64::from(self.throw(6)) * 250_000);
        request.session = Some(SessionId::new("s3"));
        request.model = Some(ModelId::new(self.pick(&["model-a", "model-a", "model-b"])));
        request.folder = Some(FOLDERS[0].to_owned());
        request.finished = self.throw(3) < 2;
        request.tokens = self.tokens();
        request.cost = self.cost();
        request.extras = self.of_helper(&request.provider);
        request
    }

    /// Whose last own request to ask for, and until when.
    pub fn whose(&mut self) -> (ProviderId, SessionId, UtcMs) {
        let session = match self.throw(2) {
            0 => SessionId::new("s3"),
            _ => self.session(),
        };
        (self.provider(), session, self.at())
    }

    pub fn reading(&mut self) -> LimitReading {
        let (provider, (writer, other_writers)) = (self.provider(), self.writers());
        let model = self.rarely(4, Self::model);
        let source = self.pick(&["statusline", "plugin", "statusline", "plugin-usage"]);
        LimitReading {
            writer,
            other_writers,
            at: self.at(),
            undated: self.rarely(6, |_| ()).is_some(),
            source: SourceId::new(source),
            account: self.rarely(3, Self::account),
            linked: false,
            session: (self.throw(4) < 3).then(|| self.session()),
            unheard: source == "plugin-usage",
            login: self.rarely(4, Self::login),
            window: WindowId::new(self.pick(&["week", "day"])),
            label: self.rarely(3, Self::model).map(|model| model.to_string()),
            kind: WindowKind::Fixed,
            length_ms: self.rarely(2, |_| 86_400_000),
            scope: model
                .as_ref()
                .map_or(LimitScope::Account, |_| LimitScope::Model),
            scope_is_number: model.is_some() && self.throw(2) == 1,
            scope_of: model.map(|model| model.to_string()),
            amount: Amount {
                fraction: self.pick(&[Some(0.44), Some(1.0), Some(0.0), None, Some(1.0 / 3.0)]),
                used: self.rarely(4, |_| 34.0),
                left: self.rarely(4, |_| -0.0),
                total: self.rarely(4, |_| 100.0),
                unit: self.rarely(4, |_| Unit::new("prompts")),
            },
            step: Some(0.01),
            low_by: self.rarely(3, |_| 0.01),
            starts: self.rarely(5, Self::at),
            resets: self.rarely(2, Self::at),
            at_end: self.pick(&[vec![], vec![AtEnd::Budget, AtEnd::Blocked]]),
            refusing: self.rarely(3, |dice| dice.throw(2) == 1),
            binding: self.rarely(3, |dice| dice.throw(2) == 1),
            severity: self.rarely(3, |_| "warning".to_owned()),
            extras: self.extras(&provider),
            provider,
        }
    }

    fn link(&mut self) -> AccountLink {
        let session = (self.throw(3) < 2).then(|| self.session());
        AccountLink {
            provider: self.provider(),
            writer: self.writers().0,
            at: self.at(),
            account: (self.throw(4) > 0).then(|| self.account()),
            session,
            login: self.rarely(4, Self::login),
            evidence: self.pick(&[Evidence::Response, Evidence::ResetTime, Evidence::Person]),
            plan: None,
            name: None,
            extras: Extras::default(),
        }
    }

    fn look(&mut self) -> FolderObservation {
        let folder = self.folder();
        let state = self.pick(&[
            FolderState::Repository,
            FolderState::Plain,
            FolderState::Gone,
        ]);
        let remote = self.pick(&["git@git.example:acme/app", "https://git.example/globex/app"]);
        let repository = (state == FolderState::Repository).then(|| Repository {
            main: folder.clone(),
            top: folder.clone(),
            made: self.rarely(2, Self::at),
            remotes: vec![Remote {
                name: "origin".into(),
                address: RemoteAddress::parse(remote),
                extras: Extras::default(),
            }],
            ..Repository::default()
        });
        FolderObservation {
            provider: self.provider(),
            writer: self.writers().0,
            at: self.at(),
            folder,
            state,
            temporary: false,
            repository,
            extras: Extras::default(),
        }
    }

    fn total(&mut self) -> UsageTotal {
        let (provider, (writer, other_writers)) = (self.provider(), self.writers());
        let covers = self.throw(4);
        let from = self.at();
        UsageTotal {
            writer,
            other_writers,
            source: SourceId::new("bill"),
            reader: self.pick(&[1, 2]),
            at: self.at(),
            session: (covers < 2).then(|| self.session()),
            turn: (covers == 1 || covers == 2).then(|| TurnId::new("t1")),
            from: (covers == 3).then_some(from),
            to: (covers == 3).then(|| UtcMs(from.0 + self.pick(&[86_400_000, 900_000]))),
            account: self.rarely(3, Self::account),
            model: self.rarely(3, Self::model),
            requests: self.count(),
            tokens: self.tokens(),
            cost: self.cost(),
            counted: self.throw(4) > 0,
            extras: self.extras(&provider),
            provider,
        }
    }

    fn fact(&mut self) -> Fact {
        match self.throw(20) {
            0..5 => self.request().into(),
            5..10 => self.plain_request().into(),
            10..13 => self.reading().into(),
            13..15 => self.link().into(),
            15 => self.look().into(),
            16 => self.total().into(),
            17 => {
                let (writer, other_writers) = self.writers();
                SessionEvent {
                    provider: self.provider(),
                    writer,
                    other_writers,
                    at: self.at(),
                    session: self.session(),
                    event: self.pick(&[SessionEventKind::Named, SessionEventKind::Started]),
                    name: self.pick(&[Some("Ship it".to_owned()), None, Some("Fix".to_owned())]),
                    folder: None,
                    extras: Extras::default(),
                }
                .into()
            }
            18 => ProviderError {
                provider: self.provider(),
                writer: self.writers().0,
                source: self.rarely(2, |_| SourceId::new("telemetry")),
                at: self.at(),
                kind: ErrorKind::LimitReached,
                status: Some(429),
                session: self.rarely(2, Self::session),
                request: None,
                model: None,
                window: self.rarely(2, |_| WindowId::new("week")),
                extras: Extras::default(),
            }
            .into(),
            _ => MachineObservation {
                provider: ProviderId::new("pacer"),
                writer: self.writers().0,
                at: self.at(),
                name: self.rarely(2, |_| "acme".to_owned()),
                os: None,
                arch: None,
                kind: None,
                pacer: self.rarely(2, |_| "1.0.0".to_owned()),
                zone: None,
                store: self.rarely(2, |dice| StoreFile {
                    made: dice.rarely(2, Self::at),
                    inode: Some(u64::MAX),
                    extras: Extras::default(),
                }),
                extras: Extras::default(),
            }
            .into(),
        }
    }

    /// A moment of this history, or one that is far from it.
    pub fn clock(&mut self) -> UtcMs {
        let at = self.at();
        self.pick(&[at, at, UtcMs(0), UtcMs(START + 30 * 86_400_000)])
    }

    pub fn scope(&mut self) -> SettingScope {
        self.pick(&[
            SettingScope::Everywhere,
            SettingScope::Machine(WriterId::new("w1")),
            SettingScope::Other {
                word: "project".into(),
                of: Some("acme".into()),
            },
        ])
    }

    pub fn batch(&mut self, facts: usize) -> Batch {
        let settings = self.rarely(4, |dice| SettingChange {
            key: dice.pick(&SETTINGS).to_owned(),
            scope: dice.scope(),
            value: dice.pick(&[Some(json!(90)), None, Some(json!({"on": true}))]),
            at: dice.at(),
            writer: dice.writers().0,
            extras: Extras::default(),
        });
        let checkpoints = self.rarely(2, |dice| Checkpoint {
            source: SourceId::new(dice.pick(&["transcript", "other"])),
            item: dice.pick(&ITEMS).to_owned(),
            state: dice.pick(&[Some(vec![1]), Some(vec![]), None]),
        });
        let gaps = self.rarely(2, Self::gaps);
        Batch {
            facts: (0..facts).map(|_| self.fact()).collect(),
            settings: settings.into_iter().collect(),
            checkpoints: checkpoints.into_iter().collect(),
            gaps: gaps.into_iter().collect(),
            only_copy: false,
            portion: None,
        }
    }

    /// What a plugin and a transcript bring while sessions work: links, now and then a
    /// reading that says a session is not heard, and the requests and readings that the
    /// links say are whose.
    pub fn links_and_work(&mut self, facts: usize) -> Batch {
        let facts = (0..facts).map(|_| match self.throw(8) {
            0 | 1 => self.link().into(),
            2 => self.request().into(),
            3 | 4 => self.plain_request().into(),
            5 => {
                let mut reading = self.reading();
                reading.source = SourceId::new("plugin-usage");
                reading.unheard = true;
                reading.account = None;
                reading.into()
            }
            _ => self.reading().into(),
        });
        Batch {
            facts: facts.collect(),
            ..Batch::default()
        }
    }

    fn gaps(&mut self) -> Gaps {
        let mut gaps = BTreeMap::new();
        for _ in 0..self.throw(4) {
            let uncounted = |name: &str| Why::Uncounted(name.into());
            let (a, b) = (uncounted("usage.a"), uncounted("usage.b"));
            let why = self.pick(&[Why::Broken, Why::Unfinished, Why::Unknown, a, b]);
            let client = self.pick(&[None, Some("2.1.0".to_owned()), Some("3.0.0".to_owned())]);
            gaps.insert(
                (self.at().slot(), why, client),
                u64::from(self.throw(3)) + 1,
            );
        }
        let gaps = gaps.into_iter().rev();
        Gaps {
            provider: ProviderId::new(self.pick(&["claude-code", "codex"])),
            source: SourceId::new(self.pick(&["transcript", "other"])),
            item: self.pick(&ITEMS).to_owned(),
            gone: self.throw(4) == 0,
            gaps: gaps
                .map(|((at, why, client), lines)| Gap {
                    at,
                    why,
                    client,
                    lines,
                })
                .collect(),
        }
    }

    pub fn rules(&mut self) -> FlatRules {
        FlatRules {
            nano_per_token: self.pick(&[3, 3, 5]),
            nano_per_token_b: self.pick(&[3, 7]),
            by_remote: self.throw(4) < 3,
        }
    }

    fn filter(&mut self) -> Filter {
        Filter {
            providers: self.rarely(4, |dice| {
                dice.some_of(&["claude-code", "codex"].map(ProviderId::new))
            }),
            accounts: self.rarely(4, |dice| {
                dice.some_of(&ACCOUNTS.map(|id| AccountId::in_realm("anthropic", id)))
            }),
            projects: self.rarely(4, |dice| dice.some_of(&PROJECTS.map(ProjectId::new))),
            models: self.rarely(4, |dice| dice.some_of(&MODELS.map(ModelId::new))),
            sessions: self.rarely(3, |dice| dice.some_of(&SESSIONS.map(SessionId::new))),
            folders: self.rarely(4, |dice| dice.some_of(&FOLDERS.map(str::to_owned))),
        }
    }

    fn span(&mut self) -> Option<SlotSpan> {
        self.rarely(2, |dice| {
            let Slot(from) = dice.at().slot();
            SlotSpan {
                from: Slot(from),
                to: Slot(from + dice.pick(&[96, 1, 0, 200])),
            }
        })
    }

    pub fn usage_query(&mut self) -> UsageQuery {
        let dims = [
            Dim::Provider,
            Dim::Account,
            Dim::Project,
            Dim::Model,
            Dim::Session,
            Dim::Folder,
        ];
        UsageQuery {
            filter: self.filter(),
            span: self.span(),
            grain: self.pick(&[
                Grain::Whole,
                Grain::Day,
                Grain::Month,
                Grain::Slot,
                Grain::Hour,
            ]),
            zone: self.pick(&[
                Zone::utc(),
                Zone::fixed(345),
                Zone::with_changes(-300, [(UtcMs(1_772_953_200_000), -240)]),
            ]),
            by: (0..self.throw(4)).map(|_| self.pick(&dims)).collect(),
            folded: match self.throw(3) {
                0 => {
                    // One of which nothing was ever used among them.
                    let shown = self.pick(&[PROJECTS[0], PROJECTS[1], "git:git.example/none"]);
                    let others = PROJECTS[1..].iter().filter(|id| **id != shown);
                    let others = others.filter(|_| self.throw(2) == 0);
                    others
                        .map(|id| (ProjectId::new(*id), ProjectId::new(shown)))
                        .collect()
                }
                _ => BTreeMap::new(),
            },
        }
    }

    pub fn session_query(&mut self) -> SessionQuery {
        let limit = self.pick(&[1, 2, 100]);
        SessionQuery {
            filter: self.filter(),
            span: self.span(),
            limit,
            after: None,
        }
    }

    /// A stretch of time, and how much of it at once.
    pub fn stretch(&mut self) -> (Range<UtcMs>, usize) {
        let (from, to) = (self.at(), self.at());
        let all = UtcMs(i64::MIN)..UtcMs(i64::MAX);
        (self.pick(&[all, from..to]), self.pick(&[1, 2, 3, 100]))
    }

    pub fn limits(&mut self) -> (Option<AccountId>, UtcMs) {
        let until = self.at();
        let until = self.pick(&[UtcMs(i64::MAX), until]);
        (self.rarely(2, Self::account), until)
    }
}

const UUIDS: [&str; 2] = [
    "0199f3a2-7c1d-7e55-9f0a-3b6c2d1e4f50",
    "0199f3a2-7c1d-7e55-9f0a-3b6c2d1e4f51",
];
const SESSIONS: [&str; 4] = [UUIDS[0], UUIDS[1], "s3", "t1"];
const ACCOUNTS: [&str; 2] = ["acme", "globex"];
const PROJECTS: [&str; 4] = [
    "git:git.example/acme/app",
    "w1:/w/acme",
    "w2:/w/acme/app",
    "w1:/tmp/x",
];
const FOLDERS: [&str; 4] = ["/w/acme", "/w/acme/app", "/tmp/x", "t1"];
const MODELS: [&str; 3] = ["model-a", "model-b", FlatRules::UNPRICED];
const SETTINGS: [&str; 2] = ["gate.safe_percent", "other"];
const ITEMS: [&str; 7] = [
    "/w/a",
    "/w/a/1.jsonl",
    "/w/a b/1.jsonl",
    "/w/a/b/2.jsonl",
    "/w/ab/1.jsonl",
    "/w/a/é.jsonl",
    "cursor",
];

pub fn settings() -> impl Iterator<Item = (&'static str, SettingScope)> {
    let scopes = || (0..3).map(|n| Dice::new(vec![n]).scope());
    SETTINGS
        .into_iter()
        .flat_map(move |key| scopes().map(move |scope| (key, scope)))
}

/// One that says as little as a request can.
pub fn request_named(at: UtcMs, id: String) -> Request {
    Request {
        at,
        id: RequestId::new(id, None),
        finished: true,
        ..Dice::new(vec![]).request()
    }
}

pub fn marks() -> [Mark; 3] {
    let kind = |kind: &str| ("kind", kind.into());
    [("aside", true.into()), kind("helper"), kind("run")]
}
