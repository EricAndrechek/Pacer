//! What the plugin sends (`core/plugins/claude-readings`): the limit headers of one
//! answer, untouched, and the organization, session and model they belong to.

use std::borrow::Cow;
use std::collections::BTreeMap;

use pacer_domain::{
    AccountId, AccountLink, AtEnd, Evidence, Extras, LimitReading, SessionId, UtcMs, WriterId,
};
use pacer_ports::Pass;
use serde::Deserialize;

use super::windows::Window;
use super::{Origin, Seen, Told, Unused, first, seconds, share};
use crate::provider;
use crate::transcript::loose::{Amount, Count, Flag, Object, Text};

/// Who counts an organization's use, and gave it its id.
pub const REALM: &str = "anthropic";

/// What is read here of a message's form. Another number is another form.
pub const FORM: u64 = 1;

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Message<'a> {
    v: Count,
    at: Count,
    session: Text<'a>,
    account: Text<'a>,
    model: Text<'a>,
    status: Count,
    limits: Object<BTreeMap<Cow<'a, str>, Text<'a>>>,
}

/// One of the numbered limits.
#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct Scope<'a> {
    /// Its number. Given for the one the request counted towards; the others are
    /// listed by it.
    usage_scope: Text<'a>,
    utilization: Amount,
    resets_at: Count,
    at_limit: Flag,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, bound(deserialize = "'de: 'a"))]
struct UsageScopes<'a> {
    claimed: Object<Scope<'a>>,
    others: Object<BTreeMap<Cow<'a, str>, Object<Scope<'a>>>>,
}

/// Which model was last seen to count towards each numbered limit. A request says it
/// of its own and only numbers the rest.
#[derive(Default)]
pub struct Scopes(BTreeMap<String, String>);

pub fn read(
    message: &[u8],
    received: UtcMs,
    writer: &WriterId,
    scopes: &mut Scopes,
    pass: &mut Pass,
) -> Result<Told, Unused> {
    let message: Message = first(message)?;
    let limits = match (message.v.get(), message.limits.0.get()) {
        (Some(FORM), Some(limits)) => limits,
        (Some(form), _) if form > FORM => return Err(Unused::Newer),
        _ => return Err(Unused::Unreadable),
    };
    let taken = message.at.get().and_then(|at| i64::try_from(at).ok());
    let seen = Seen {
        writer,
        from: Origin::Plugin,
        at: taken.map_or(received, |at| UtcMs(at).min(received)),
    };
    let model = message.model.get();
    let account = message
        .account
        .get()
        .map(|id| AccountId::in_realm(REALM, id));
    let session = message.session.get().map(SessionId::new);

    let headers = Headers::sorted(limits, message.status.get() == Some(429), pass);
    let (mut claimed, others) = headers.scopes(&seen, model, scopes, pass);
    let mut readings = headers.windows(&seen, model, claimed.as_mut(), pass);
    readings.extend(claimed);
    readings.extend(others);
    // Of the account and of none of its windows, so it is kept once.
    if let Some(reading) = readings.first_mut() {
        for (name, value) in headers.beside_windows() {
            keep(reading, name, value);
        }
    }
    for reading in &mut readings {
        reading.account = account.clone();
        reading.session = session.clone();
    }
    let link = account.zip(session).map(|(account, session)| AccountLink {
        provider: provider(),
        writer: writer.clone(),
        at: seen.at,
        account: Some(account),
        session: Some(session),
        login: None,
        evidence: Evidence::Response,
        plan: None,
        name: None,
        extras: Extras::default(),
    });
    Ok((link, readings))
}

/// The headers, without what they all begin with, by what they are about.
struct Headers<'a> {
    /// `5h-utilization` as `5h` and `utilization`.
    windows: BTreeMap<&'a str, BTreeMap<&'a str, &'a str>>,
    /// `status`, `overage-status`.
    overall: BTreeMap<&'a str, &'a str>,
    /// Requests are being refused, whatever the windows say: one that is used up can
    /// still let requests through, paid for beyond the plan.
    refusing: bool,
}

impl<'a> Headers<'a> {
    fn sorted(
        limits: &'a BTreeMap<Cow<'a, str>, Text<'a>>,
        refused: bool,
        pass: &mut Pass,
    ) -> Self {
        let mut sorted = Self {
            windows: BTreeMap::new(),
            overall: BTreeMap::new(),
            refusing: refused,
        };
        for (name, value) in limits {
            // The rest are an API key's limits for each minute: not a plan's, and
            // nothing to pace by.
            let Some(name) = name.strip_prefix("unified-") else {
                continue;
            };
            let Some(value) = value.get() else {
                continue;
            };
            match name.split_once('-') {
                Some((window, field)) if Window::from_short(window, None).is_some() => {
                    let fields = sorted.windows.entry(window).or_default();
                    fields.insert(field, value);
                }
                _ => {
                    if !is_known(name) {
                        pass.drift.insert(format!("limits.{name}"));
                    }
                    sorted.overall.insert(name, value);
                }
            }
        }
        if let Some(status) = sorted.overall.get("status") {
            sorted.refusing = *status == "rejected";
        }
        sorted
    }

    /// `claimed` is the numbered limit that the request counted towards.
    fn windows(
        &self,
        seen: &Seen,
        model: Option<&str>,
        mut claimed: Option<&mut LimitReading>,
        pass: &mut Pass,
    ) -> Vec<LimitReading> {
        let mut readings = Vec::new();
        for (name, fields) in &self.windows {
            let Some(window) = Window::from_short(name, model) else {
                continue;
            };
            let used = fields.get("utilization").and_then(|used| used.parse().ok());
            let used = used.and_then(share);
            let refused = self.refusing && fields.get("status") == Some(&"rejected");
            // What to make of a window that does not say how much of it is used: it is
            // there, and if it is what refuses, that is worth more than a number.
            if used.is_none() {
                pass.drift.insert(format!("limits.{name}-utilization"));
                if !refused {
                    continue;
                }
            }
            let resets = fields.get("reset").and_then(|at| at.parse().ok());
            let resets = resets.and_then(seconds);
            // One limit under two names would be shown twice.
            if let Some(claimed) = claimed.as_deref_mut()
                && Window::is_of_the_asked(name)
                && claimed.resets == resets
            {
                if refused {
                    claimed.refusing = Some(true);
                }
                // It was never heard to be another than the numbered one's.
                if used.is_some() && used != claimed.amount.fraction {
                    let field = format!("{name}-utilization");
                    keep(claimed, &field, fields["utilization"]);
                }
                continue;
            }
            let mut reading = seen.reading(window, used);
            reading.resets = resets;
            reading.at_end = self.at_end();
            reading.refusing = Some(refused);
            for (field, value) in fields {
                match *field {
                    "utilization" | "reset" => {}
                    "status" if matches!(*value, "allowed" | "rejected") => {}
                    field => keep(&mut reading, field, value),
                }
            }
            readings.push(reading);
        }
        readings
    }

    /// The one that the request counted towards, and the others.
    fn scopes(
        &self,
        seen: &Seen,
        model: Option<&str>,
        known: &mut Scopes,
        pass: &mut Pass,
    ) -> (Option<LimitReading>, Vec<LimitReading>) {
        let Some(text) = self.overall.get("usage-scopes") else {
            return (None, vec![]);
        };
        let Ok(UsageScopes { claimed, others }) = serde_json::from_str(text) else {
            pass.drift.insert("limits.usage-scopes".to_owned());
            return (None, vec![]);
        };
        let mut of_the_asked = None;
        if let Some(scope) = claimed.0.get()
            && let Some(number) = scope.usage_scope.get()
        {
            if let Some(model) = model {
                known.0.insert(number.to_owned(), model.to_owned());
            }
            of_the_asked = self.scope(seen, number, scope, known, self.refusing);
        }
        let mut readings = Vec::new();
        for (number, scope) in others.0.get().into_iter().flatten() {
            if let Some(scope) = scope.0.get() {
                // Nothing was asked of it, so nothing says whether it would refuse: it
                // would, unless use beyond the plan is allowed.
                let refusing = self.at_end() != [AtEnd::Budget, AtEnd::Blocked];
                readings.extend(self.scope(seen, number, scope, known, refusing));
            }
        }
        (of_the_asked, readings)
    }

    fn scope(
        &self,
        seen: &Seen,
        number: &str,
        scope: &Scope,
        known: &Scopes,
        refusing: bool,
    ) -> Option<LimitReading> {
        let used = share(scope.utilization.0?)?;
        let window = Window::scoped(number, known.0.get(number).map(String::as_str));
        Some(LimitReading {
            resets: scope.resets_at.get().and_then(seconds),
            at_end: self.at_end(),
            refusing: Some(refusing && scope.at_limit.is_set()),
            ..seen.reading(window, Some(used))
        })
    }

    /// What was said of no window and is not understood here or not in full, such as how
    /// much was paid for beyond the plan. Not as readings: a share of it compared with a
    /// safe limit would stop people who have room.
    fn beside_windows(&self) -> impl Iterator<Item = (&str, &str)> {
        let all = self.overall.iter().map(|(name, value)| (*name, *value));
        all.filter(|(name, value)| match *name {
            "overage-status" => !matches!(*value, "allowed" | "rejected"),
            name => !ALONE.contains(&name) && value.len() <= LONGEST_KEPT,
        })
    }

    /// What happens when a limit is used up: whether the account may pay for more.
    fn at_end(&self) -> Vec<AtEnd> {
        match self.overall.get("overage-status") {
            Some(&"rejected") => vec![AtEnd::Blocked],
            Some(status) if status.starts_with("allowed") => vec![AtEnd::Budget, AtEnd::Blocked],
            _ => vec![],
        }
    }
}

/// Names that say nothing that is not known from the rest: which window decided and when
/// it resets, and what else could be bought.
const ALONE: [&str; 5] = [
    "status",
    "reset",
    "representative-claim",
    "usage-scopes",
    "upgrade-paths",
];

/// Of the values so far, none is longer than a word or a number.
const LONGEST_KEPT: usize = 200;

/// Names this version has heard of. They are no windows: what is paid for beyond the plan
/// and what is let through after the end of it.
fn is_known(name: &str) -> bool {
    const FAMILIES: [&str; 3] = ["overage-", "grace-", "fallback-"];
    let of_family = FAMILIES.iter().any(|family| name.starts_with(family));
    ALONE.contains(&name) || name == "fallback" || of_family
}

fn keep(reading: &mut LimitReading, field: &str, value: &str) {
    let (name, value) = (field.replace('-', "_"), value.to_owned());
    reading.extras.set(&provider(), &name, value.into());
}
