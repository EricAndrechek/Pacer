//! What is being worked on.

use pacer_api::{
    Activity, Moment, Running, SCHEMA_VERSION, Session, SessionRow, Sessions, public_id,
    seconds_between, usd,
};
use pacer_domain::{AccountId, ProjectId, SessionId, UtcMs};
use pacer_engine::{
    KnownAccounts, KnownProjects, SessionUsed, last_session, models_of, session_now, sessions_now,
};
use pacer_ports::StoreResult;

use super::{Answers, Whose};

const USUAL_SECONDS: f64 = 3600.0;
const MOST: usize = 200;
/// Agents of one session work at the same time with other models: those used this
/// shortly before the last are still at it.
const TOGETHER_MS: i64 = 15 * 60 * 1000;

/// A project as the API tells of it.
pub(super) struct Place {
    pub name: String,
    pub folder: Option<String>,
    pub repository: Option<String>,
}

/// What a project is called.
pub(super) fn name(projects: &KnownProjects, id: &str) -> Option<String> {
    // The app calls a project by its folder, and has no better names.
    let folder = projects.folder(id);
    let last = folder.and_then(|folder| folder.rsplit(['/', '\\']).next());
    let last = last.filter(|last| !last.is_empty()).map(str::to_owned);
    last.or_else(|| projects.name(id))
}

impl Answers<'_> {
    pub(super) fn activity(&self, last: UtcMs) -> Activity {
        Activity::after(seconds_between(last, self.now))
    }

    pub(super) fn place(&self, project: Option<&ProjectId>) -> StoreResult<Option<Place>> {
        let Some(project) = project else {
            return Ok(None);
        };
        let projects = self.keep.projects(self.store, Some(project))?;
        let id = projects.shown(project);
        let folder = projects.folder(&id).map(str::to_owned);
        let name = name(&projects, &id);
        let address = projects.address(&id);
        Ok(Some(Place {
            name: name.unwrap_or_else(|| id.clone()),
            folder,
            repository: address.map(|address| format!("https://{address}")),
        }))
    }

    pub(super) fn running(&self, whose: Option<&Whose>) -> StoreResult<Option<Running>> {
        let session = match whose {
            None => last_session(self.store, None, self.now)?,
            Some(Whose::Account(account)) => {
                last_session(self.store, Some([account.clone()].into()), self.now)?
            }
            Some(Whose::Nobody) => {
                let last = sessions_now(self.store, UtcMs(0), MOST)?.into_iter();
                last.into_iter().find(|session| session.account.is_none())
            }
        };
        let Some(session) = session else {
            return Ok(None);
        };
        let Some(place) = self.place(session.project.as_ref())? else {
            return Ok(None);
        };
        let tokens = &session.usage.tokens;
        Ok(Some(Running {
            project: place.name,
            project_path: place.folder.unwrap_or_default(),
            cost_usd: usd(session.usage.cost.all()),
            tokens: tokens.input.sum + tokens.output.sum,
            last_active_at: Moment(session.last),
        }))
    }

    /// Whose the next request of `session` would be. One that is not used now stays with
    /// the account it was used with: nothing says that there will be another.
    pub(super) fn current_of(
        &self,
        session: &SessionUsed,
        accounts: &KnownAccounts,
    ) -> Option<AccountId> {
        let current = match self.activity(session.last) {
            Activity::Active => accounts.current_of(&session.session),
            _ => None,
        };
        let current = current.map(|current| current.account);
        current.or_else(|| session.account.clone())
    }

    /// `/v1/sessions`: those used in the last `within` seconds.
    pub fn sessions(&self, within: Option<f64>, whose: Option<&Whose>) -> StoreResult<Sessions> {
        let within = within.filter(|within| within.is_finite());
        let within = within.unwrap_or(USUAL_SECONDS).clamp(0.0, 1e10);
        #[allow(clippy::cast_possible_truncation)] // it was just made to fit
        let since = UtcMs(self.now.0 - (within * 1000.0) as i64);
        let accounts = self.keep.accounts(self.store, self.now)?;
        let mut sessions = Vec::new();
        for session in self.keep.sessions_now(self.store, since, MOST)? {
            let current = self.current_of(&session.used(), &accounts);
            let is_asked = match whose {
                None => true,
                Some(Whose::Account(account)) => current.as_ref() == Some(account),
                Some(Whose::Nobody) => current.is_none(),
            };
            if !is_asked {
                continue;
            }
            let place = self.place(session.project.as_ref())?;
            let (project, project_path, repository) = match place {
                Some(place) => (Some(place.name), place.folder, place.repository),
                None => (None, None, None),
            };
            let id = |account: &AccountId| public_id(account).to_owned();
            sessions.push(SessionRow {
                session_id: session.session.to_string(),
                account_id: session.account.as_ref().map(id),
                current_account_id: current.as_ref().map(id),
                model: session.top_model.map(|model| model.to_string()),
                project_path,
                project,
                repository,
                last_active_at: Moment(session.last),
                activity: self.activity(session.last),
            });
        }
        Ok(Sessions {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            sessions,
        })
    }

    /// `/v1/session`, or `None` when nothing was used in it yet.
    pub fn session(&self, id: &str) -> StoreResult<Option<Session>> {
        let id = SessionId::new(id.trim());
        let Some(session) = session_now(self.store, &id)? else {
            return Ok(None);
        };
        let models = models_of(self.store, &id)?.into_iter();
        let models = models.filter(|(_, last)| last.0 >= session.last.0 - TOGETHER_MS);
        let models: Vec<_> = models.map(|(model, _)| model.to_string()).collect();
        let accounts = self.keep.accounts(self.store, self.now)?;
        let current = accounts.current_of(&id);
        let place = self.place(session.project.as_ref())?;
        let (project, project_path) = match place {
            Some(place) => (Some(place.name), place.folder),
            None => (None, None),
        };
        let account = session.account.as_ref().map(|id| public_id(id).to_owned());
        Ok(Some(Session {
            schema_version: SCHEMA_VERSION,
            generated_at: Moment(self.now),
            session_id: id.to_string(),
            model: models.first().cloned(),
            models,
            current_account_id: match &current {
                Some(current) => Some(public_id(&current.account).to_owned()),
                None => account.clone(),
            },
            current_account_since: current.and_then(|it| it.since).map(Moment),
            account_id: account,
            project_path,
            project,
            last_active_at: Some(Moment(session.last)),
        }))
    }
}
