//! Whether each session that the import linked to an account of its own was on one, by the old
//! file's own tables and not by the code that made the links. Such a link counts for all that
//! its session ever does and cannot be taken back, and no sum shows one that is wrong.

use std::collections::{BTreeMap, BTreeSet};

use pacer_domain::{AccountId, AccountLink, ProviderId, SessionId, WriterId};
use pacer_source_claude::mac;

use crate::SOURCE;
use crate::error::Result;
use crate::old::{ACTIVATIONS, OldStore, REQUESTS, filled, int};

/// What the rows of one session have said so far.
struct Rows {
    /// Every one is of the account that the session is linked to, and none was made while
    /// that was the one logged in.
    holds: bool,
    /// For one of them it had not been logged in for an hour.
    is_sure: bool,
    is_of_an_agent: bool,
}

/// How many links of sessions the old file does not bear out. `made` are those that it gives
/// as it is now. The app may have gone on since an earlier run made a link, so that one only
/// has to be borne out by what its session did first.
pub fn unfounded(
    old: &OldStore,
    here: &[AccountLink],
    made: &[AccountLink],
    writer: &WriterId,
) -> Result<u64> {
    let is_imported = |link: &&AccountLink| {
        let mark = link.extras.get(&ProviderId::new(SOURCE), "reader");
        link.writer == *writer && mark.is_some()
    };
    let linked: BTreeMap<&str, Option<&AccountId>> = here
        .iter()
        .filter(is_imported)
        .filter_map(|link| Some((link.session.as_ref()?.as_str(), link.account.as_ref())))
        .collect();
    let made = made.iter().filter_map(|link| link.session.as_ref());
    let made: BTreeSet<_> = made.map(SessionId::as_str).collect();

    let names = serde_json::Value::from(linked.keys().copied().collect::<Vec<_>>());
    let mut all: BTreeMap<String, Rows> = BTreeMap::new();
    old.each(&sql(old), [names.to_string()], |row| {
        let Some(session) = filled(row, 0)? else {
            return Ok(true);
        };
        let account = filled(row, 1)?.and_then(|id| mac::account(&id));
        let is_of_an_agent = filled(row, 2)?.is_some_and(|it| mac::is_of_an_agent(&it));
        let login = filled(row, 3)?.and_then(|id| mac::account(&id));
        let was_logged_in_lately = int(row, 4)? != Some(0);

        let of = linked.get(session.as_str()).copied().flatten();
        let holds = of.is_some() && of == account.as_ref() && of != login.as_ref();
        let is_from_earlier = !made.contains(session.as_str());
        let rows = all.entry(session).or_insert(Rows {
            holds: true,
            is_sure: false,
            is_of_an_agent: false,
        });
        rows.holds &= holds || (is_from_earlier && rows.is_sure);
        rows.is_sure |= rows.holds && !was_logged_in_lately;
        rows.is_of_an_agent |= is_of_an_agent;
        Ok(true)
    })?;
    let is_founded = |session: &&&str| {
        let rows = all.get(**session);
        rows.is_some_and(|it| it.is_of_an_agent || (it.holds && it.is_sure))
    };
    Ok((linked.len() - linked.keys().filter(is_founded).count()) as u64)
}

/// The rows of some sessions in time order, each with who was logged in then (of the spans
/// around it the one that began last, as the app looked it up), and whether the account it
/// names was logged in at any time of the hour before.
fn sql(old: &OldStore) -> String {
    let spans = match old.has(&ACTIVATIONS) {
        true => {
            let [from, to, whose, root] = ["ZSTARTEDAT", "ZENDEDAT", "ZACCOUNTID", "ZROOTPATH"]
                .map(|column| old.column(&ACTIVATIONS, column));
            format!(
                "SELECT Z_PK AS pk, {from} AS since, {to} AS until, {whose} AS whose FROM {} \
                 WHERE {root} IS NULL AND {whose} <> '' AND {from} IS NOT {to}",
                ACTIVATIONS.name
            )
        }
        false => "SELECT 0 AS pk, 0 AS since, 0 AS until, '' AS whose WHERE 0".to_owned(),
    };
    let [account, project] = ["ZACCOUNTID", "ZPROJECTPATH"].map(|it| old.column(&REQUESTS, it));
    format!(
        "WITH span AS ({spans}), \
         work AS (SELECT ZSESSIONID AS session, ZSAMPLEDAT AS at, {account} AS account, \
                  {project} AS project FROM {} \
                  WHERE ZSESSIONID IN (SELECT value FROM json_each(?1)) AND ZSAMPLEDAT IS NOT NULL) \
         SELECT session, account, project, \
         (SELECT whose FROM span WHERE since <= at AND (until IS NULL OR at < until) \
          ORDER BY since DESC, pk DESC LIMIT 1), \
         EXISTS (SELECT 1 FROM span WHERE whose = account AND since <= at \
                 AND (until IS NULL OR until > at - 3600)) \
         FROM work ORDER BY session, at",
        REQUESTS.name
    )
}
