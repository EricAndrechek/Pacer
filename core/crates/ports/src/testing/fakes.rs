use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pacer_domain::{
    AccountId, Cost, FolderObservation, ModelId, NanoUsd, ProjectId, ProviderId, Request, SourceId,
    TokenTotals, UtcMs, WriterId, Zone,
};

use super::lock;
use crate::{
    Ask, Batch, Checkpoint, Clock, CredentialReader, CredentialRef, DaysFrom, Deriver, Forecasts,
    Keychain, KeychainItem, Kind, LiveAsk, LiveNow, MonthOutlook, Notice, Notifier, OnChange,
    OnPressed, Outlook, Pass, Permission, PlatformError, Pressed, Revision, Secret, SourceError,
    SpendAsk, SpendForecasts, SpendOutlook, SpendUnsaid, Spender, Stop, Unsaid, UsageSource, Vault,
    Wake, WatchGuard, Watcher,
};

/// A clock that moves only when told to, or when something sleeps on it.
pub struct ManualClock(Mutex<UtcMs>);

impl ManualClock {
    pub fn at(now: UtcMs) -> Self {
        Self(Mutex::new(now))
    }

    /// As when somebody sets it, which can be backwards.
    pub fn set(&self, now: UtcMs) {
        *lock(&self.0) = now;
    }
}

impl Clock for ManualClock {
    fn now(&self) -> UtcMs {
        *lock(&self.0)
    }

    fn sleep(&self, time: Duration) {
        lock(&self.0).0 += i64::try_from(time.as_millis()).unwrap_or(i64::MAX);
    }
}

/// One price for every token of a model, and a project for each remote. What was made
/// later than the one before it is another project from then on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlatRules {
    pub nano_per_token: i64,
    /// For `model-b` alone.
    pub nano_per_token_b: i64,
    /// Off: every folder is a project of its own.
    pub by_remote: bool,
}

impl Default for FlatRules {
    fn default() -> Self {
        Self {
            nano_per_token: 3,
            nano_per_token_b: 3,
            by_remote: true,
        }
    }
}

impl FlatRules {
    /// A model with no price.
    pub const UNPRICED: &str = "model-unpriced";

    fn price(&self, model: &ModelId) -> Option<i64> {
        match model.as_str() {
            Self::UNPRICED => None,
            "model-b" => Some(self.nano_per_token_b),
            _ => Some(self.nano_per_token),
        }
    }
}

impl Deriver for FlatRules {
    fn cost_version(&self, _provider: &ProviderId, model: &ModelId) -> u64 {
        self.price(model).map_or(0, |price| price as u64 + 1)
    }

    fn project_version(&self) -> u64 {
        u64::from(self.by_remote)
    }

    fn cost(&self, request: &Request) -> Option<Cost> {
        let price = self.price(request.model.as_ref()?)?;
        let tokens = TokenTotals::from(&request.tokens);
        let cost = |count: u64| NanoUsd(count as i64 * price);
        Some(Cost {
            input: cost(tokens.input.sum + tokens.input_mixed.sum),
            output: cost(tokens.output.sum),
            cache_read: cost(tokens.cache_read.sum),
            cache_write_5m: cost(tokens.cache_write_5m.sum),
            cache_write_1h: cost(tokens.cache_write_1h.sum),
        })
    }

    fn projects(
        &self,
        writer: &WriterId,
        folder: &str,
        looks: &[&FolderObservation],
    ) -> Vec<(UtcMs, ProjectId)> {
        let by_folder = ProjectId::new(format!("{writer}:{folder}"));
        let (mut projects, mut from) = (Vec::new(), UtcMs(i64::MIN));
        let mut project = by_folder.clone();
        let looks = if self.by_remote { looks } else { &[] };
        for repository in looks.iter().filter_map(|look| look.repository.as_ref()) {
            if let Some(made) = repository.made.filter(|made| *made > from) {
                projects.push((from, project));
                (from, project) = (made, by_folder.clone());
            }
            let address = repository.remotes.first().map(|remote| &remote.address);
            if let Some(address) = address.filter(|address| !address.as_str().is_empty()) {
                project = ProjectId::new(format!("git:{address}"));
            }
        }
        projects.push((from, project));
        projects
    }
}

/// Hands over prepared batches, one after the other, and remembers in its
/// checkpoint how many it has handed over.
pub struct ListSource {
    pub id: SourceId,
    pub batches: Vec<Batch>,
}

impl UsageSource for ListSource {
    fn id(&self) -> SourceId {
        self.id.clone()
    }

    fn wake(&self) -> Wake {
        Wake::NotYet
    }

    fn catch_up(
        &self,
        _changed: Option<&[PathBuf]>,
        from: &[Checkpoint],
        out: &mut dyn FnMut(Batch) -> Result<(), Stop>,
    ) -> Result<Pass, SourceError> {
        let done = from
            .first()
            .and_then(|checkpoint| checkpoint.state.as_ref()?.first().copied())
            .unwrap_or(0);
        for (index, batch) in (1u8..).zip(&self.batches).skip(usize::from(done)) {
            let mut batch = batch.clone();
            batch.checkpoints = vec![Checkpoint {
                source: self.id.clone(),
                item: "list".into(),
                state: Some(vec![index]),
            }];
            out(batch)?;
        }
        Ok(Pass::default())
    }
}

/// Logins given by the test.
#[derive(Default)]
pub struct MemoryCredentials(pub BTreeMap<CredentialRef, String>);

impl CredentialReader for MemoryCredentials {
    fn list(&self, provider: &ProviderId) -> Result<Vec<CredentialRef>, PlatformError> {
        Ok(self
            .0
            .keys()
            .filter(|which| which.provider == *provider)
            .cloned()
            .collect())
    }

    fn read(&self, which: &CredentialRef) -> Result<Secret, PlatformError> {
        let secret = self
            .0
            .get(which)
            .ok_or(PlatformError::Unavailable("no such login"))?;
        Ok(Secret::new(secret.clone()))
    }
}

/// One item at most, and what was asked of it.
pub struct MemoryKeychain {
    file: PathBuf,
    item: Mutex<Option<(KeychainItem, String)>>,
    refuses: Mutex<Option<PlatformError>>,
    hides: Mutex<Option<PlatformError>>,
    asked: Mutex<Vec<&'static str>>,
}

impl MemoryKeychain {
    /// With a file that the test makes and changes.
    pub fn new(file: PathBuf) -> Self {
        Self {
            file,
            item: Mutex::default(),
            refuses: Mutex::default(),
            hides: Mutex::default(),
            asked: Mutex::default(),
        }
    }

    /// What is in it from now on, if anything, with a date as the Mac has it.
    pub fn has(&self, item: Option<(&str, &str, UtcMs)>) {
        *lock(&self.item) = item.map(|(service, text, at)| {
            let item = KeychainItem {
                service: service.to_owned(),
                account: Some("sam".to_owned()),
                written: UtcMs(at.0.div_euclid(1000) * 1000),
            };
            (item, text.to_owned())
        });
    }

    /// What comes of reading from now on, if not what is in it.
    pub fn refuses(&self, error: Option<PlatformError>) {
        *lock(&self.refuses) = error;
    }

    /// What comes of looking for it from now on, if not what it is called.
    pub fn hides(&self, error: Option<PlatformError>) {
        *lock(&self.hides) = error;
    }

    /// `find` or `read`, for each time since this was called last.
    pub fn asked(&self) -> Vec<&'static str> {
        std::mem::take(&mut lock(&self.asked))
    }
}

impl Keychain for MemoryKeychain {
    fn file(&self) -> &Path {
        &self.file
    }

    fn find(&self, service: &str) -> Result<Option<KeychainItem>, PlatformError> {
        lock(&self.asked).push("find");
        if let Some(error) = lock(&self.hides).clone() {
            return Err(error);
        }
        let item = lock(&self.item);
        let item = item.as_ref().map(|(item, _)| item.clone());
        Ok(item.filter(|item| item.service == service))
    }

    fn read(&self, item: &KeychainItem) -> Result<Option<Secret>, PlatformError> {
        lock(&self.asked).push("read");
        if let Some(error) = lock(&self.refuses).clone() {
            return Err(error);
        }
        let known = lock(&self.item);
        let known = known.as_ref().filter(|(known, _)| known == item);
        Ok(known.map(|(_, text)| Secret::new(text.clone())))
    }
}

/// Holds its text in memory, and says how often it was opened and written.
#[derive(Default)]
pub struct MemoryVault {
    text: Mutex<Option<String>>,
    refuses: Mutex<Option<PlatformError>>,
    asked: Mutex<Vec<&'static str>>,
    earlier: Mutex<Vec<String>>,
    earlier_key: Mutex<Option<String>>,
}

impl MemoryVault {
    /// What it holds, for a test to look into.
    pub fn text(&self) -> Option<String> {
        lock(&self.text).clone()
    }

    /// As if something else had written it.
    pub fn put(&self, text: Option<&str>) {
        *lock(&self.text) = text.map(str::to_owned);
    }

    /// What comes of opening or keeping from now on, if not what it holds.
    pub fn refuses(&self, error: Option<PlatformError>) {
        *lock(&self.refuses) = error;
    }

    /// `open`, `keep`, `forget`, `earlier` or `earlier key`, for each time since this was called last.
    pub fn asked(&self) -> Vec<&'static str> {
        std::mem::take(&mut lock(&self.asked))
    }

    /// What an earlier Pacer left, as it wrote it.
    pub fn left(&self, texts: &[&str]) {
        *lock(&self.earlier) = texts.iter().map(|it| (*it).to_owned()).collect();
    }

    /// The key to Claude Desktop's logins that an earlier Pacer left.
    pub fn left_desktop_key(&self, key: Option<&str>) {
        *lock(&self.earlier_key) = key.map(str::to_owned);
    }
}

impl Vault for MemoryVault {
    fn open(&self) -> Result<Option<Secret>, PlatformError> {
        lock(&self.asked).push("open");
        if let Some(error) = lock(&self.refuses).clone() {
            return Err(error);
        }
        Ok(lock(&self.text).clone().map(Secret::new))
    }

    fn keep(&self, text: &Secret) -> Result<(), PlatformError> {
        lock(&self.asked).push("keep");
        if let Some(error) = lock(&self.refuses).clone() {
            return Err(error);
        }
        *lock(&self.text) = Some(text.expose().to_owned());
        Ok(())
    }

    fn place(&self) -> String {
        "memory".to_owned()
    }

    fn forget(&self) -> Result<(), PlatformError> {
        lock(&self.asked).push("forget");
        if let Some(error) = lock(&self.refuses).clone() {
            return Err(error);
        }
        *lock(&self.text) = None;
        Ok(())
    }

    fn earlier(&self) -> Vec<Secret> {
        lock(&self.asked).push("earlier");
        lock(&self.earlier)
            .iter()
            .cloned()
            .map(Secret::new)
            .collect()
    }

    fn earlier_desktop_key(&self) -> Option<Secret> {
        lock(&self.asked).push("earlier key");
        lock(&self.earlier_key).clone().map(Secret::new)
    }
}

/// Keeps what is on screen, by id.
#[derive(Default)]
pub struct RecordingNotifier {
    showing: Mutex<BTreeMap<String, Notice>>,
    posted: Mutex<Vec<Notice>>,
    refuses: Mutex<Option<PlatformError>>,
    listening: Mutex<Option<OnPressed>>,
}

impl RecordingNotifier {
    pub fn showing(&self) -> Vec<Notice> {
        lock(&self.showing).values().cloned().collect()
    }

    /// All that was posted since this was last asked.
    pub fn take_posted(&self) -> Vec<Notice> {
        std::mem::take(&mut *lock(&self.posted))
    }

    /// Says this from now on instead of showing anything.
    pub fn refuse(&self, why: Option<PlatformError>) {
        *lock(&self.refuses) = why;
    }

    /// Does what a person would.
    pub fn press(&self, what: Pressed, id: &str) {
        if let Some(pressed) = &*lock(&self.listening) {
            pressed(what, id);
        }
    }
}

impl Notifier for RecordingNotifier {
    fn permission(&self) -> Result<Permission, PlatformError> {
        match lock(&self.refuses).clone() {
            None => Ok(Permission::Granted),
            Some(PlatformError::Denied) => Ok(Permission::Denied),
            Some(why) => Err(why),
        }
    }

    fn ask(&self) -> Result<Permission, PlatformError> {
        self.permission()
    }

    fn post(&self, notice: &Notice) -> Result<(), PlatformError> {
        if let Some(why) = lock(&self.refuses).clone() {
            return Err(why);
        }
        lock(&self.posted).push(notice.clone());
        lock(&self.showing).insert(notice.id.clone(), notice.clone());
        Ok(())
    }

    fn withdraw(&self, id: &str) -> Result<(), PlatformError> {
        lock(&self.showing).remove(id);
        Ok(())
    }

    fn listen(&self, pressed: OnPressed) {
        *lock(&self.listening) = Some(pressed);
    }
}

type Watch = (Vec<PathBuf>, OnChange);

/// Reports the changes a test says happened.
#[derive(Default)]
pub struct ManualWatcher(Arc<Mutex<BTreeMap<u64, Watch>>>);

impl ManualWatcher {
    pub fn change(&self, paths: &[PathBuf]) {
        for (roots, changed) in lock(&self.0).values() {
            let seen: Vec<_> = paths
                .iter()
                .filter(|path| roots.iter().any(|root| path.starts_with(root)))
                .cloned()
                .collect();
            if !seen.is_empty() {
                changed(Ok(&seen));
            }
        }
    }

    /// Ends every watch, as the system does when a folder is gone.
    pub fn lose(&self, why: &PlatformError) {
        for (_, (_, changed)) in std::mem::take(&mut *lock(&self.0)) {
            changed(Err(why.clone()));
        }
    }
}

impl Watcher for ManualWatcher {
    fn watch(&self, roots: &[PathBuf], changed: OnChange) -> Result<WatchGuard, PlatformError> {
        let mut watches = lock(&self.0);
        let id = watches.last_key_value().map_or(0, |(id, _)| id + 1);
        watches.insert(id, (roots.to_vec(), changed));
        let all = Arc::clone(&self.0);
        Ok(WatchGuard::new(move || {
            lock(&all).remove(&id);
        }))
    }
}

/// Forecasts as a test sets them, of a kind's account by the kind's name, and
/// [`Unsaid::Building`] of all others. Every ask is written down, and what it heard.
#[derive(Default)]
pub struct SetForecasts {
    said: Mutex<BTreeMap<(String, Option<AccountId>), Outlook>>,
    live: Mutex<BTreeMap<(String, Option<AccountId>), LiveNow>>,
    down: Mutex<BTreeSet<(String, Option<AccountId>)>>,
    asked_live: Mutex<Vec<(Kind, Vec<LiveAsk>)>>,
    asked: Mutex<Vec<Asked>>,
    heard: Mutex<Vec<UtcMs>>,
    used: Mutex<Vec<UtcMs>>,
}

/// One ask of a [`SetForecasts`].
#[derive(Debug, Clone, PartialEq)]
pub struct Asked {
    pub kind: Kind,
    pub asked: Vec<Ask>,
    pub limits: Revision,
    pub now: UtcMs,
}

impl SetForecasts {
    /// From now on, that is said of `account`'s limit of the kind named `kind`.
    pub fn set(&self, kind: &str, account: Option<&str>, outlook: Outlook) {
        let account = account.map(AccountId::new);
        lock(&self.said).insert((kind.to_owned(), account), outlook);
    }

    pub fn asked(&self) -> Vec<Asked> {
        lock(&self.asked).clone()
    }

    /// From now on, that is the live estimate of `account`'s limit of the kind named `kind`.
    pub fn set_live(&self, kind: &str, account: Option<&str>, live: LiveNow) {
        let account = account.map(AccountId::new);
        lock(&self.live).insert((kind.to_owned(), account), live);
    }

    /// From now on, `account`'s live estimate of the kind named `kind` stands down: none, and
    /// [`Forecasts::live_down`] says so.
    pub fn set_live_down(&self, kind: &str, account: Option<&str>) {
        let key = (kind.to_owned(), account.map(AccountId::new));
        lock(&self.live).remove(&key);
        lock(&self.down).insert(key);
    }

    /// What live estimates were asked for, in order.
    pub fn asked_live(&self) -> Vec<(Kind, Vec<LiveAsk>)> {
        lock(&self.asked_live).clone()
    }

    /// What [`Forecasts::heard`] was told, in order.
    pub fn heard_of(&self) -> Vec<UtcMs> {
        lock(&self.heard).clone()
    }

    /// What [`Forecasts::used`] was told, in order.
    pub fn used_of(&self) -> Vec<UtcMs> {
        lock(&self.used).clone()
    }
}

impl Forecasts for SetForecasts {
    fn at_reset(
        &self,
        kind: &Kind,
        asked: &[Ask],
        limits: Revision,
        _zone: &Zone,
        now: UtcMs,
    ) -> Vec<Outlook> {
        lock(&self.asked).push(Asked {
            kind: kind.clone(),
            asked: asked.to_vec(),
            limits,
            now,
        });
        let said = lock(&self.said);
        let of = |ask: &Ask| {
            let account = kind.accounts.get(ask.holder).map(|it| it.account.clone());
            let outlook = account.and_then(|account| said.get(&(kind.name.clone(), account)));
            outlook
                .cloned()
                .unwrap_or(Outlook::Unsaid(Unsaid::Building))
        };
        asked.iter().map(of).collect()
    }

    fn heard(&self, read: UtcMs) {
        lock(&self.heard).push(read);
    }

    fn used(&self, made: UtcMs) {
        lock(&self.used).push(made);
    }

    fn live(&self, kind: &Kind, asked: &[LiveAsk], _now: UtcMs) -> Vec<Option<LiveNow>> {
        lock(&self.asked_live).push((kind.clone(), asked.to_vec()));
        let live = lock(&self.live);
        let of = |ask: &LiveAsk| {
            let account = kind.accounts.get(ask.holder)?.account.clone();
            live.get(&(kind.name.clone(), account)).cloned()
        };
        asked.iter().map(of).collect()
    }

    fn live_down(&self, kind: &Kind, asked: &[LiveAsk], _now: UtcMs) -> Vec<bool> {
        let down = lock(&self.down);
        let of = |ask: &LiveAsk| {
            let account = kind.accounts.get(ask.holder).map(|it| it.account.clone());
            account.is_some_and(|account| down.contains(&(kind.name.clone(), account)))
        };
        asked.iter().map(of).collect()
    }

    fn bytes(&self) -> usize {
        0
    }
}

/// What a test sets of today's spend and this month's, of each one asked about, and
/// [`SpendUnsaid::Building`] of all others. Every ask is written down.
#[derive(Default)]
pub struct SetSpend {
    said: Mutex<BTreeMap<Spender, SpendOutlook>>,
    of_months: Mutex<BTreeMap<Spender, MonthOutlook>>,
    asked: Mutex<Vec<(SpendAsk, DaysFrom, UtcMs)>>,
}

impl SetSpend {
    /// From now on, that is said of `whose` spend.
    pub fn set(&self, whose: Spender, outlook: SpendOutlook) {
        lock(&self.said).insert(whose, outlook);
    }

    /// From now on, that is said of `whose` month.
    pub fn set_month(&self, whose: Spender, outlook: MonthOutlook) {
        lock(&self.of_months).insert(whose, outlook);
    }

    /// What was asked, with the revision of the days before and the time.
    pub fn asked(&self) -> Vec<(SpendAsk, DaysFrom, UtcMs)> {
        lock(&self.asked).clone()
    }
}

impl SpendForecasts for SetSpend {
    fn at_midnight(
        &self,
        asked: &SpendAsk,
        days: DaysFrom,
        _zone: &Zone,
        now: UtcMs,
    ) -> SpendOutlook {
        lock(&self.asked).push((asked.clone(), days, now));
        let said = lock(&self.said).get(&asked.whose).cloned();
        said.unwrap_or(SpendOutlook::Unsaid(SpendUnsaid::Building))
    }

    fn at_month_end(
        &self,
        asked: &SpendAsk,
        days: DaysFrom,
        _zone: &Zone,
        now: UtcMs,
    ) -> MonthOutlook {
        lock(&self.asked).push((asked.clone(), days, now));
        let said = lock(&self.of_months).get(&asked.whose).cloned();
        said.unwrap_or(MonthOutlook::Unsaid(SpendUnsaid::Building))
    }

    fn bytes(&self) -> usize {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_guard_ends_the_watch() {
        let (watcher, seen) = (ManualWatcher::default(), Arc::new(Mutex::new(0)));
        let count = Arc::clone(&seen);
        let guard = watcher
            .watch(
                &["/w/acme".into()],
                Box::new(move |paths| *lock(&count) += paths.unwrap().len()),
            )
            .unwrap();
        watcher.change(&["/w/acme/a".into(), "/w/globex/b".into()]);
        drop(guard);
        watcher.change(&["/w/acme/a".into()]);
        assert_eq!(*lock(&seen), 1);
    }

    #[test]
    fn sleeping_moves_a_manual_clock() {
        let clock = ManualClock::at(UtcMs(1_000));
        clock.sleep(Duration::from_secs(2));
        assert_eq!(clock.now(), UtcMs(3_000));
    }
}
