//! `/v1/usage` and `/v1/limits/readings`: what a screen is drawn from. One general
//! question each, where the routes before them answer one question of one screen.
//!
//! Both can be long, so both are written while they are read ([`write`]).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Display;
use std::io;

use pacer_domain::{Day, Month, NanoUsd, Usage, UtcMs};
use serde::ser::{Error, SerializeSeq};
use serde::{Serialize, Serializer};

use crate::json::Short;
use crate::{Moment, Understood, usd};

/// Writes an answer in one line, fields in their order here.
pub fn write(answer: &impl Serialize, out: &mut impl io::Write) -> serde_json::Result<()> {
    answer.serialize(&mut serde_json::Serializer::with_formatter(out, Short))
}

/// A list that is read while it is written, so that nobody ever holds all of it. An error
/// breaks off in the middle of it, which is no JSON, and nobody takes it for the whole.
pub struct Each<I>(RefCell<I>);

impl<I> Each<I> {
    pub fn of(all: impl IntoIterator<IntoIter = I>) -> Self {
        Self(RefCell::new(all.into_iter()))
    }
}

impl<I, T, E> Serialize for Each<I>
where
    I: Iterator<Item = Result<T, E>>,
    T: Serialize,
    E: Display,
{
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut list = serializer.serialize_seq(None)?;
        for one in &mut *self.0.borrow_mut() {
            list.serialize_element(&one.map_err(S::Error::custom)?)?;
        }
        list.end()
    }
}

/// `/v1/usage`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Asked<'a, Rows: Serialize> {
    pub schema_version: u32,
    pub generated_at: Moment,
    /// Of the store. What came after it can be in here, and nothing of before is missing.
    pub revision: u64,
    /// The stretch of time this is about, `to` not in it. Absent where it has no end.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Moment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Moment>,
    pub grain: &'static str,
    pub by: Vec<&'static str>,
    /// The oldest first, then by what they are of.
    pub rows: Rows,
    /// What is to be said of each project in `rows` and `sessions`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projects: Option<&'a [ProjectIs]>,
    /// And of each session in `rows`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sessions: Option<&'a [SessionIs]>,
    /// And of each subfolder in `rows`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subfolders: Option<&'a [SubfolderIs]>,
    /// In that time.
    #[serde(flatten)]
    pub understood: &'a Understood,
}

/// What was used by one of each of [`Asked::by`], in one stretch of time.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsedRow<'a> {
    #[serde(flatten)]
    pub when: When,
    /// The id of each, and none where it is not known.
    #[serde(flatten)]
    pub by: BTreeMap<&'static str, &'a str>,
    pub requests: u64,
    /// How many sessions made them. One can be in several rows, so these do not add up.
    pub sessions: u64,
    pub first_at: Moment,
    pub last_at: Moment,
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    #[serde(rename = "cacheCreation5m")]
    pub cache_creation_5m: u64,
    #[serde(rename = "cacheCreation1h")]
    pub cache_creation_1h: u64,
    /// Of `output`, where the agent says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking: Option<u64>,
    /// Where an agent does not tell what was read from a cache from what was not, and in
    /// none of the others then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_mixed: Option<u64>,
    /// None when no request here has a known price.
    #[serde(rename = "costUSD", skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<CostOf>,
    /// How many requests are in no cost, as nobody knows their price.
    pub unpriced: u64,
}

/// What each kind of token cost. They add up to `costUSD`, digit by digit.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostOf {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    #[serde(rename = "cacheCreation5m")]
    pub cache_creation_5m: f64,
    #[serde(rename = "cacheCreation1h")]
    pub cache_creation_1h: f64,
}

/// The stretch of time that a row is of: nothing when there is only one.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum When {
    Whole {},
    Month {
        #[serde(serialize_with = "text")]
        month: Month,
    },
    Day {
        #[serde(serialize_with = "text")]
        date: Day,
    },
    /// Of an hour, or a quarter of one, that begins then.
    Begins {
        at: Moment,
    },
}

fn text<S: Serializer>(one: &impl Display, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(one)
}

impl<'a> UsedRow<'a> {
    pub fn new(
        when: When,
        by: BTreeMap<&'static str, &'a str>,
        usage: &Usage,
        sessions: u64,
        [first, last]: [UtcMs; 2],
    ) -> Self {
        let tokens = &usage.tokens;
        let cost = usage.known_cost();
        Self {
            when,
            by,
            requests: usage.requests,
            sessions,
            first_at: Moment(first),
            last_at: Moment(last),
            input: tokens.input.sum,
            output: tokens.output.sum,
            cache_read: tokens.cache_read.sum,
            cache_creation_5m: tokens.cache_write_5m.sum,
            cache_creation_1h: tokens.cache_write_1h.sum,
            thinking: tokens.thinking.known(),
            input_mixed: tokens.input_mixed.known(),
            cost_usd: cost.as_ref().map(|cost| usd(cost.all())),
            cost: cost.map(|cost| {
                let [
                    input,
                    output,
                    cache_read,
                    cache_creation_5m,
                    cache_creation_1h,
                ] = cost.parts().map(|part: NanoUsd| usd(part));
                CostOf {
                    input,
                    output,
                    cache_read,
                    cache_creation_5m,
                    cache_creation_1h,
                }
            }),
            unpriced: usage.unpriced,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProjectIs {
    pub id: String,
    pub name: String,
    /// On this computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Where its repository comes from.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionIs {
    pub id: String,
    /// What a person called it, or the agent by itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The version of the agent that it ended with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// The one that it used most.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The id of the one it was in last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
}

/// A place in a project.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SubfolderIs {
    /// Below the top of the repository, and empty at the top.
    pub id: String,
    /// That folder on this computer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// In how many worktrees of the repository it was used.
    #[serde(skip_serializing_if = "is_none")]
    pub worktrees: u64,
}

pub(crate) fn is_none(number: &u64) -> bool {
    *number == 0
}

/// `/v1/limits/readings`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LimitReadings<Readings: Serialize, Windows: Serialize> {
    pub schema_version: u32,
    pub generated_at: Moment,
    pub revision: u64,
    /// Whose they are, unless nobody knows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub from: Moment,
    /// The oldest first.
    pub readings: Readings,
    /// After them, as only they tell which there are.
    pub windows: Windows,
}

/// One answer to how much of a limit is used, as it came.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReadingRow {
    /// [`WindowIs::identity`].
    pub window: String,
    pub at: Moment,
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<Moment>,
    /// Who told.
    pub source: String,
    /// It does not say of when it is: `at` is when it was heard, and it can be older.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub undated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowIs {
    pub identity: String,
    pub label: String,
    pub group: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length_seconds: Option<i64>,
}
