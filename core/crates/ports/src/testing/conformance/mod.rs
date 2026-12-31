//! What every [`Store`] must do, as tests that take one. A store's own tests
//! need a single line:
//!
//! ```ignore
//! #[test]
//! fn keeps_the_rules_of_a_store() {
//!     pacer_ports::testing::conformance::check(&|| Box::new(open_an_empty_store()));
//! }
//! ```
//!
//! Every random test compares with [`super::MemoryStore`], so passing them also means
//! giving the same answers as a count from scratch. What these cannot see is
//! what happens between processes and over a restart: a store that outlives its
//! process tests that itself.

#![allow(clippy::panic)] // a failed test panics

mod histories;
mod limits;
mod screens;
mod usage;
mod writing;

use std::fmt::Debug;

use pacer_domain::{Fact, NanoUsd, RequestId, Zone};

use super::FlatRules;
use crate::{Batch, ChangeSet, Dim, Filter, Grain, Store, UsageQuery, Views, WriterRole};

/// Opens a new, empty store.
pub type Open<'a> = &'a dyn Fn() -> Box<dyn Store>;

const RULES: FlatRules = FlatRules {
    nano_per_token: 3,
    nano_per_token_b: 3,
    by_remote: true,
};

/// Runs every test. Panics at the first that fails, after printing its name.
pub fn check(open: Open) {
    macro_rules! run {
        ($($group:ident::$test:ident,)+) => {$(
            println!("conformance: {}", stringify!($group::$test));
            $group::$test(open);
        )+};
    }
    run![
        usage::adds_up_by_hand,
        usage::a_request_seen_two_ways_counts_once,
        usage::telemetry_stands_in_for_what_no_transcript_has,
        usage::telemetry_says_what_a_line_used_that_does_not,
        usage::a_folder_has_one_project_after_another,
        usage::links_and_looks_learned_late_move_it,
        usage::who_is_not_known_gets_a_name_later,
        usage::an_imported_copy_takes_nothing_away,
        usage::a_total_that_is_not_counted_is_only_kept,
        usage::a_total_never_adds_to_requests_it_covers,
        usage::a_total_is_what_its_kept_copy_says,
        usage::projects_that_are_one_make_one_list,
        usage::the_counted_requests_come_by_when_they_were_made,
        screens::one_question_has_many_shapes,
        screens::projects_that_are_one_are_one_before_they_are_counted,
        screens::a_session_has_the_version_it_ended_with,
        screens::what_a_session_asked_itself_is_told_from_its_helpers,
        screens::a_long_stretch_of_readings_comes_in_pages,
        usage::folders_nobody_has_looked_at_are_listed,
        limits::one_window_can_hold_several,
        limits::a_reading_finds_its_account_later,
        limits::a_reading_from_the_future_hides_nothing,
        limits::a_number_keeps_every_model_seen,
        limits::every_window_that_is_open_has_its_last_reading,
        limits::a_window_that_is_over_has_the_highest_that_was_said,
        limits::a_clock_that_was_ahead_hides_nothing_later,
        limits::a_clock_that_is_behind_changes_nothing,
        limits::a_session_that_is_unheard_has_no_account,
        limits::a_long_history_comes_in_pages_that_are_one_read,
        writing::a_store_has_an_id_of_its_own,
        writing::a_batch_is_all_or_nothing,
        writing::one_writer_at_a_time,
        writing::two_commands_do_no_work_twice,
        writing::a_change_needs_only_its_own_checkpoints,
        writing::changes_are_reported_and_can_be_followed,
        writing::a_change_says_how_far_back_it_reaches,
        writing::only_a_changed_price_is_worked_out_again,
        writing::what_is_in_no_total_is_kept_by_what_it_is_in,
        histories::any_order_and_any_repetition_give_one_answer,
        histories::changed_rules_are_worked_out_again,
        histories::two_machines_merge_either_way,
    ];
}

pub(super) fn ok<T, E: Debug>(result: Result<T, E>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{error:?}"),
    }
}

fn batch(facts: impl IntoIterator<Item = Fact>) -> Batch {
    Batch {
        facts: facts.into_iter().collect(),
        ..Batch::default()
    }
}

fn apply(store: &dyn Store, batch: Batch) -> ChangeSet {
    ok(ok(store.writer(WriterRole::Command)).apply(batch, &RULES))
}

fn usage(
    store: &dyn Views,
    filter: Filter,
    by: &[Dim],
) -> Vec<(Vec<Option<String>>, u64, NanoUsd)> {
    let query = UsageQuery {
        filter,
        span: None,
        grain: Grain::Whole,
        zone: Zone::utc(),
        by: by.to_vec(),
        ..UsageQuery::default()
    };
    let rows = ok(store.usage(&query)).value;
    rows.into_iter()
        .map(|row| (row.by, row.usage.tokens.all(), row.usage.cost.all()))
        .collect()
}

fn by_name(name: &str, tokens: u64) -> (Vec<Option<String>>, u64, NanoUsd) {
    (
        vec![Some(name.to_owned())],
        tokens,
        NanoUsd(tokens as i64 * RULES.nano_per_token),
    )
}

fn id(request: &str) -> RequestId {
    RequestId::new(request, Some("m".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::MemoryStore;

    #[test]
    fn the_in_memory_store_conforms() {
        check(&|| Box::new(MemoryStore::default()));
    }
}
