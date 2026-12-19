//! Whose a request or a reading was: the links that can tell, read as needed.

use std::collections::HashMap;
use std::ops::Range;

use pacer_domain::{
    AccountId, AccountLink, AccountLinks, LimitReading, LoginId, ProviderId, Request, SessionId,
    UtcMs, WriterId,
};
use rusqlite::{Connection, OptionalExtension};

use crate::error::Result;
use crate::limits::Readings;
use crate::{records, subject, texts};

/// Sessions and logins to remember the links of.
const REMEMBERED: usize = 1_000;

#[derive(Default)]
pub struct Owners {
    /// Whether there are links at all. `None`: not looked yet.
    any: Option<bool>,
    known: HashMap<Vec<u8>, AccountLinks>,
    none: AccountLinks,
    key: Vec<u8>,
}

impl Owners {
    pub fn of_request(&mut self, db: &Connection, request: &Request) -> Result<Option<AccountId>> {
        let Request {
            provider,
            session,
            login,
            ..
        } = request;
        let writers: Vec<_> = request.writers().collect();
        let links = self.links(db, provider, session.as_ref(), &writers, login.as_ref())?;
        Ok(links.account_of(request).cloned())
    }

    pub fn of_reading(
        &mut self,
        db: &Connection,
        reading: &LimitReading,
    ) -> Result<Option<AccountId>> {
        if reading.account.is_some() {
            return Ok(reading.account.clone());
        }
        let LimitReading {
            provider,
            session,
            login,
            ..
        } = reading;
        let writers: Vec<_> = reading.writers().collect();
        let links = self.links(db, provider, session.as_ref(), &writers, login.as_ref())?;
        Ok(links.account_of_reading(reading).cloned())
    }

    /// See [`AccountLinks::is_ended_by`].
    pub fn is_ended_by(&mut self, db: &Connection, reading: &LimitReading) -> Result<bool> {
        if reading.unheard_session().is_none() {
            return Ok(false);
        }
        let LimitReading {
            provider,
            session,
            login,
            ..
        } = reading;
        let writers: Vec<_> = reading.writers().collect();
        let links = self.links(db, provider, session.as_ref(), &writers, login.as_ref())?;
        Ok(links.is_ended_by(reading))
    }

    /// To be called when a link was stored, or a session is unheard.
    pub fn forget(&mut self) {
        self.any = None;
        self.known.clear();
    }

    fn links(
        &mut self,
        db: &Connection,
        provider: &ProviderId,
        session: Option<&SessionId>,
        writers: &[&WriterId],
        login: Option<&LoginId>,
    ) -> Result<&AccountLinks> {
        let any = match self.any {
            Some(any) => any,
            None => {
                let sql = "SELECT 1 FROM record WHERE kind = 'account' LIMIT 1";
                let found: Option<i64> = db.query_row(sql, [], |row| row.get(0)).optional()?;
                *self.any.insert(found.is_some())
            }
        };
        if !any {
            return Ok(&self.none);
        }
        self.key.clear();
        let ids = [
            Some(provider.as_str()),
            session.map(SessionId::as_str),
            login.map(LoginId::as_str),
        ];
        for id in ids
            .into_iter()
            .chain(writers.iter().map(|writer| Some(writer.as_str())))
        {
            let length = id.map_or(0, |id| id.len() as u32 + 1);
            self.key.extend(length.to_le_bytes());
            self.key.extend(id.unwrap_or_default().as_bytes());
        }
        if !self.known.contains_key(&self.key) {
            let mut links: Vec<AccountLink> = Vec::new();
            let about_session = session.map(|session| subject::session(provider, session));
            let about_logins = writers
                .iter()
                .map(|writer| subject::login(provider, writer, login));
            for about in about_session.into_iter().chain(about_logins) {
                let found = records::about(db, "account", &about)?;
                links.extend(found.into_iter().map(records::Stored::link));
            }
            let unheard = match session {
                Some(session) => Readings::default().unheard(db, session)?,
                None => vec![],
            };
            if self.known.len() >= REMEMBERED {
                self.known.clear();
            }
            let links = AccountLinks::new(links).and_unheard(unheard);
            self.known.insert(self.key.clone(), links);
        }
        Ok(self.known.get(&self.key).unwrap_or(&self.none))
    }
}

/// When the work of a link's session or login belongs to its account, at most: from
/// the link to the next one. A session's first link counts for what it did before, too.
pub fn reach(db: &Connection, link: &AccountLink) -> Result<Range<UtcMs>> {
    let about = match &link.session {
        Some(session) => subject::session(&link.provider, session),
        None => subject::login(&link.provider, &link.writer, link.login.as_ref()),
    };
    let about = texts::find(db, &about)?.unwrap_or(0);
    let sql = "SELECT min(at) FILTER (WHERE at > ?2), min(at) FROM record \
               WHERE about = ?1 AND kind = 'account' AND about <> 0";
    let (next, first): (Option<i64>, Option<i64>) = db
        .prepare_cached(sql)?
        .query_row([about, link.at.0], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let is_first = link.session.is_some() && first.is_none_or(|first| link.at.0 <= first);
    let from = if is_first { i64::MIN } else { link.at.0 };
    Ok(UtcMs(from)..UtcMs(next.unwrap_or(i64::MAX)))
}
