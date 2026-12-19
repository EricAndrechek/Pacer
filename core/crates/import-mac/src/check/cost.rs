//! What it cost, against the app's own totals.

use std::collections::BTreeMap;

use pacer_domain::Zone;
use pacer_ports::{Dim, Store};

use super::days::{Group, counted};
use crate::error::Result;
use crate::old::{DAYS, OldStore, filled, int, real};

/// A hundredth of a cent.
const SAME: f64 = 0.0001;

/// Days of a model, by the app's own days. Only those on which both count the same tokens
/// are compared: a day cut elsewhere, or a request more, says nothing about the prices.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Cost {
    pub compared: u64,
    pub differ: u64,
    pub not_compared: u64,
    /// Of the days compared, in dollars.
    pub there: f64,
    pub here: f64,
    /// Requests of those days that have no price here, and are in no cost.
    pub unpriced: u64,
}

pub fn check(old: &OldStore, store: &dyn Store, zone: &Zone) -> Result<Cost> {
    let mut cost = Cost::default();
    if !old.has(&DAYS) {
        return Ok(cost);
    }
    let here: BTreeMap<Group<String>, _> = counted(store, zone.clone(), vec![Dim::Model])?
        .into_iter()
        .map(|((day, by), of)| ((day.to_string(), by), of))
        .collect();
    let names = [
        "ZDATE",
        "ZMODEL",
        "ZTOTALCOSTUSD",
        "ZINPUTTOKENS",
        "ZOUTPUTTOKENS",
        "ZCACHEREADTOKENS",
        "ZCACHECREATION5MTOKENS",
        "ZCACHECREATION1HTOKENS",
    ];
    let sql = format!("SELECT {} FROM {}", old.columns(&DAYS, &names), DAYS.name);
    old.each(&sql, [], |row| {
        let mut tokens = [0; 5];
        for (count, column) in tokens.iter_mut().zip(3..) {
            *count = int(row, column)?.unwrap_or(0);
        }
        let group = (filled(row, 0)?.unwrap_or_default(), vec![filled(row, 1)?]);
        // Without the number of requests, which the app's totals do not have.
        let here = here
            .get(&group)
            .filter(|(counts, ..)| counts.tokens() == tokens);
        let (Some((_, dollars, unpriced)), Some(there)) = (here, real(row, 2)?) else {
            cost.not_compared += 1;
            return Ok(true);
        };
        cost.compared += 1;
        cost.differ += u64::from((dollars - there).abs() > SAME);
        cost.there += there;
        cost.here += dollars;
        cost.unpriced += unpriced;
        Ok(true)
    })?;
    Ok(cost)
}
