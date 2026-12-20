//! Random facts drawn from a few ids, machines and hours, so that copies,
//! replays and late links meet often instead of almost never.

use pacer_domain::{
    AccountId, AccountLink, Amount, AtEnd, ErrorKind, Evidence, Extras, Fact, FolderObservation,
    FolderState, LimitReading, LimitScope, LoginId, MachineObservation, ModelId, ProviderError,
    ProviderId, Remote, RemoteAddress, Repository, Request, RequestId, SessionEvent,
    SessionEventKind, SessionId, SettingChange, SettingScope, SourceId, StoreFile, TRANSCRIPT,
    Tokens, TurnId, UsageTotal, UtcMs, WindowId, WindowKind, WriterId,
};
use proptest::prelude::*;
use proptest::sample::select;

use super::FlatRules;

/// 2026-03-07 12:00 UTC, the day before New York's clocks change.
pub const START: i64 = 1_772_884_800_000;

pub fn provider() -> ProviderId {
    ProviderId::new("claude-code")
}

pub fn account(n: u8) -> AccountId {
    AccountId::in_realm("anthropic", ["acme", "globex"][usize::from(n % 2)])
}

pub fn session(n: u8) -> SessionId {
    SessionId::new(format!("s{n}"))
}

pub fn request(at: i64, id: RequestId, output: u64) -> Request {
    Request {
        provider: provider(),
        writer: WriterId::new("w1"),
        other_writers: vec![],
        source: SourceId::new(TRANSCRIPT),
        reader: 1,
        at: UtcMs(at),
        id,
        session: Some(session(0)),
        other_sessions: vec![],
        turn: None,
        model: Some(ModelId::new("model-a")),
        folder: None,
        other_folders: vec![],
        login: None,
        client: None,
        finished: true,
        tokens: Tokens {
            input: Some(10),
            output: Some(output),
            ..Tokens::default()
        },
        speed: None,
        region: None,
        cost: None,
        extras: Extras::default(),
    }
}

pub fn link(at: i64, to: AccountId, session: Option<SessionId>) -> AccountLink {
    AccountLink {
        provider: provider(),
        writer: WriterId::new("w1"),
        at: UtcMs(at),
        account: Some(to),
        session,
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    }
}

pub fn look(at: i64, folder: &str, remote: &str) -> FolderObservation {
    let address = RemoteAddress::parse(remote);
    FolderObservation {
        provider: provider(),
        writer: WriterId::new("w1"),
        at: UtcMs(at),
        folder: folder.to_owned(),
        state: FolderState::Repository,
        temporary: false,
        repository: Some(Repository {
            main: folder.to_owned(),
            top: folder.to_owned(),
            remotes: vec![Remote {
                name: "origin".into(),
                address,
                extras: Extras::default(),
            }],
            ..Repository::default()
        }),
        extras: Extras::default(),
    }
}

pub fn reading(at: i64, percent: u32) -> LimitReading {
    LimitReading {
        provider: provider(),
        writer: WriterId::new("w1"),
        other_writers: vec![],
        at: UtcMs(at),
        undated: false,
        source: SourceId::new("statusline"),
        account: Some(account(0)),
        linked: false,
        session: None,
        unheard: false,
        login: None,
        window: WindowId::new("week"),
        label: None,
        kind: WindowKind::Fixed,
        length_ms: Some(7 * 24 * 3_600_000),
        scope: LimitScope::Account,
        scope_of: None,
        scope_is_number: false,
        amount: Amount::share(f64::from(percent) / 100.0),
        step: Some(0.01),
        low_by: None,
        starts: None,
        resets: Some(UtcMs(START + 4 * 24 * 3_600_000 + at % 900)),
        at_end: vec![AtEnd::Blocked],
        refusing: None,
        binding: None,
        severity: None,
        extras: Extras::default(),
    }
}

/// The work of one session, one turn or one day.
pub fn total(at: i64, covers: u8, input: u64) -> UsageTotal {
    let day = START - 12 * 3_600_000;
    UsageTotal {
        provider: provider(),
        writer: WriterId::new("w1"),
        other_writers: vec![],
        source: SourceId::new("bill"),
        reader: 1,
        at: UtcMs(at),
        session: (covers == 0).then(|| session(3)),
        turn: (covers == 1).then(|| TurnId::new("t1")),
        from: (covers == 2).then_some(UtcMs(day)),
        to: (covers == 2).then_some(UtcMs(day + 24 * 3_600_000)),
        account: None,
        model: None,
        requests: Some(2),
        tokens: Tokens {
            input_mixed: Some(input),
            ..Tokens::default()
        },
        cost: None,
        counted: true,
        extras: Extras::default(),
    }
}

/// Forty moments in three days, some in the same minute as another.
fn at() -> impl Strategy<Value = i64> {
    (0i64..40).prop_map(|n| START + (n / 2) * 13_500_000 + (n % 2) * 20_000)
}

fn writer() -> impl Strategy<Value = WriterId> {
    select(vec!["w1", "w2"]).prop_map(WriterId::new)
}

fn requests() -> impl Strategy<Value = Fact> {
    // Only a transcript knows messages, and the Mac app's old store, which was made of some.
    let id = (0u8..5, 0u8..4, 0u8..10).prop_map(|(request, message, kind)| {
        let name = format!("r{request}");
        let id = RequestId::new(&name, (message > 1).then(|| format!("m{message}")));
        match kind {
            0 => (TRANSCRIPT, RequestId::known_as(name)),
            1 => (TRANSCRIPT, id.part(0)),
            2 | 3 => ("telemetry", RequestId::new(name, None)),
            4 | 5 => ("mac-store", id),
            _ => (TRANSCRIPT, id),
        }
    });
    let id = (id, 1u32..3);
    let place = (
        0u8..4,
        prop::option::of(select(vec!["/w/acme", "/w/globex", "/tmp/x"])),
        prop::option::of(select(vec!["model-a", "model-b", FlatRules::UNPRICED])),
    );
    let tokens = (
        any::<bool>(),
        0u64..4,
        prop::option::of(0u64..3),
        // With neither, nothing is known of what was read.
        prop::option::weighted(0.7, select(vec![0u64, 10])),
        prop::option::of(0u64..100),
    );
    (
        writer(),
        at(),
        id,
        place,
        tokens,
        prop::option::of(Just(TurnId::new("t1"))),
    )
        .prop_map(
            |(
                writer,
                at,
                ((source, id), reader),
                (session_no, folder, model),
                (finished, output, thinking, input, cache),
                turn,
            )| {
                let mut made = request(at, id, output);
                made.writer = writer;
                (made.source, made.reader) = (SourceId::new(source), reader);
                made.session = Some(session(session_no));
                made.folder = folder.map(String::from);
                made.model = model.map(ModelId::new);
                made.finished = finished;
                made.tokens.thinking = thinking;
                made.tokens.input = input;
                made.tokens.cache_write_1h = cache;
                made.turn = turn;
                if output == 3 {
                    made.extras.set(&provider(), "effort", "high".into());
                }
                Fact::from(made)
            },
        )
}

fn login() -> impl Strategy<Value = Option<LoginId>> {
    prop::option::weighted(0.2, Just(LoginId::new("desktop")))
}

pub fn facts() -> impl Strategy<Value = Fact> {
    let whose = (
        prop::option::of(0u8..2),
        prop::option::of(0u8..4),
        login(),
        prop::option::of(select(vec!["model-a", "model-b", "7"])),
        prop::option::of(select(vec!["model-a", "model-b"])),
    );
    let limits = (
        writer(),
        at(),
        40u32..60,
        whose,
        select(vec!["statusline", "plugin", "undated", "unheard"]),
    )
        .prop_map(
            |(writer, at, percent, (whose, of, login, model, label), source)| {
                Fact::from(LimitReading {
                    writer,
                    undated: source == "undated",
                    account: whose.map(account),
                    session: of.map(session),
                    unheard: source == "unheard",
                    login,
                    label: label.map(String::from),
                    scope: model.map_or(LimitScope::Account, |_| LimitScope::Model),
                    scope_of: model.map(String::from),
                    scope_is_number: model == Some("7"),
                    source: SourceId::new(source),
                    ..reading(at, percent)
                })
            },
        );
    let events =
        (writer(), at(), 0u8..4, prop::option::of("[a-c]")).prop_map(|(writer, at, n, name)| {
            Fact::from(SessionEvent {
                provider: provider(),
                writer,
                other_writers: vec![],
                at: UtcMs(at),
                session: session(n),
                event: if n == 3 {
                    SessionEventKind::Started
                } else {
                    SessionEventKind::Named
                },
                name,
                folder: None,
                extras: Extras::default(),
            })
        });
    let looks = (
        writer(),
        at(),
        select(vec!["/w/acme", "/w/globex"]),
        prop::option::of(select(vec![
            "git@git.example:acme/app",
            "https://git.example/globex/app",
        ])),
        prop::option::of(0i64..3),
    )
        .prop_map(|(writer, at, folder, remote, made)| {
            let mut look = look(at, folder, remote.unwrap_or_default());
            look.writer = writer;
            if let Some(repository) = &mut look.repository {
                repository.made = made.map(|n| UtcMs(START + n * 86_400_000));
            }
            if remote.is_none() {
                (look.state, look.repository) = (FolderState::Gone, None);
            }
            Fact::from(look)
        });
    let evidence = select(vec![
        Evidence::Response,
        Evidence::ResetTime,
        Evidence::SessionRecord,
    ]);
    let links = (
        writer(),
        at(),
        0u8..3,
        prop::option::of(0u8..4),
        login(),
        evidence,
    )
        .prop_map(|(writer, at, whose, of, login, evidence)| {
            Fact::from(AccountLink {
                writer,
                login,
                evidence,
                account: (whose < 2).then(|| account(whose)),
                plan: of.is_none().then(|| format!("Plan {whose}")),
                ..link(at, account(whose), of.map(session))
            })
        });
    let machines = (writer(), at(), 0u8..2).prop_map(|(writer, at, n)| {
        Fact::from(MachineObservation {
            provider: ProviderId::new("pacer"),
            writer,
            at: UtcMs(at),
            name: Some(format!("acme-{n}")),
            os: Some("linux 6".into()),
            arch: None,
            kind: Some("linux".into()),
            pacer: Some("1.0.0".into()),
            zone: Some("Asia/Kathmandu".into()),
            store: Some(StoreFile {
                made: None,
                inode: Some(at.cast_unsigned() % 2),
                extras: Extras::default(),
            }),
            extras: Extras::default(),
        })
    });
    let whose = prop::option::of(0u8..2);
    let totals = (writer(), at(), 0u8..3, 0u64..50, whose, 0u8..4).prop_map(
        |(writer, at, covers, input, whose, kind)| {
            Fact::from(UsageTotal {
                writer,
                account: whose.map(account),
                counted: kind > 0,
                ..total(at, covers, input)
            })
        },
    );
    let errors = (writer(), at(), 0u8..2, any::<bool>()).prop_map(|(writer, at, n, told)| {
        Fact::from(ProviderError {
            provider: provider(),
            writer,
            source: told.then(|| SourceId::new("telemetry")),
            at: UtcMs(at),
            kind: ErrorKind::LimitReached,
            status: Some(429),
            session: Some(session(n)),
            request: None,
            model: None,
            window: Some(WindowId::new("week")),
            extras: Extras::default(),
        })
    });
    prop_oneof![
        8 => requests(),
        3 => limits,
        2 => events,
        2 => looks,
        2 => links,
        1 => totals,
        1 => errors,
        1 => machines,
    ]
}

pub const SETTING: &str = "gate.safe_percent";

pub fn scopes() -> Vec<SettingScope> {
    vec![
        SettingScope::Everywhere,
        SettingScope::Machine(WriterId::new("w1")),
        SettingScope::Account(account(0)),
        SettingScope::Other {
            word: "project".into(),
            of: Some("git.example/acme/app".into()),
        },
    ]
}

pub fn settings() -> impl Strategy<Value = SettingChange> {
    (
        writer(),
        at(),
        select(scopes()),
        prop::option::of(80u64..99),
    )
        .prop_map(|(writer, at, scope, value)| SettingChange {
            key: SETTING.to_owned(),
            scope,
            value: value.map(Into::into),
            at: UtcMs(at),
            writer,
            extras: Extras::default(),
        })
}
