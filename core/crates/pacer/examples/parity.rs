//! Writes every request in a store as `tools/parity/compare.py` reads them, and
//! checks the store's own sums against the same requests added up and priced in
//! memory. Prints counts only. The file it writes holds ids, so it does not belong
//! in a repository.
//!
//!     cargo run --release -p pacer --example parity -- <store folder> <file>
//!
//! It takes the prices this build carries: a store that was filled with a newer
//! saved list has other costs.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use pacer_domain::price::{PriceFile, Prices};
use pacer_domain::{Fact, Record, Request, Usage, Zone, settle};
use pacer_ports::{Bucket, Cursor, Dim, Filter, Grain, UsageQuery, Views};
use pacer_store_sqlite::SqliteStore;

type Days = BTreeMap<(String, String), Usage>;

fn main() -> Result<(), Box<dyn Error>> {
    let mut arguments = std::env::args_os().skip(1).map(PathBuf::from);
    let folder = arguments.next().ok_or("which store?")?;
    let file = arguments.next().ok_or("which file to write?")?;
    let store = SqliteStore::open(&folder)?;

    let prices = Prices::from(&PriceFile::bundled());
    let (mut rows, mut days) = (Vec::new(), Days::new());
    // Millions of them, so each is let go of once its line is made.
    let mut copies = requests(&store)?.into_iter().peekable();
    while let Some(first) = copies.next() {
        let group = first.group();
        let mut same = vec![first];
        while let Some(copy) = copies.next_if(|copy| copy.group() == group) {
            same.push(copy);
        }
        for request in settle(same) {
            let day = Zone::utc().day_of(request.at).to_string();
            let day = days.entry((day, model(&request).to_owned())).or_default();
            day.add(&Usage::of_request(&request, prices.cost(&request)));
            rows.push(row(&request)?);
        }
    }
    println!("requests               {}", rows.len());
    rows.sort();
    write(&rows, &days, BufWriter::new(File::create(file)?))?;

    let stored = stored(&store)?;
    let wrong = days
        .iter()
        .filter(|(day, sum)| stored.get(*day) != Some(sum));
    println!("days and models        {}", days.len());
    println!("  not as in the store  {}", wrong.count());
    println!(
        "  only in the store    {}",
        stored.keys().filter(|day| !days.contains_key(*day)).count()
    );
    for (name, sums) in [("priced here", &days), ("in the store", &stored)] {
        let mut all = Usage::default();
        sums.values().for_each(|sum| all.add(sum));
        println!(
            "{name:<22} {} nanodollars, {} requests without a price",
            all.cost.all().0,
            all.unpriced
        );
    }
    Ok(())
}

/// Every copy of every request, those of one request together.
fn requests(store: &dyn Views) -> Result<Vec<Request>, Box<dyn Error>> {
    let mut copies = Vec::new();
    let mut cursor = Cursor::default();
    loop {
        let (records, next) = store.records_after(cursor, 20_000)?;
        if records.is_empty() {
            break;
        }
        cursor = next;
        copies.extend(records.into_iter().filter_map(|record| match record {
            Record::Fact(Fact::Request(request)) => Some(request),
            _ => None,
        }));
    }
    copies.sort_by_cached_key(Request::group);
    Ok(copies)
}

/// The store's own answer, in the same shape.
fn stored(store: &dyn Views) -> Result<Days, Box<dyn Error>> {
    let rows = store.usage(&UsageQuery {
        filter: Filter::default(),
        span: None,
        grain: Grain::Day,
        zone: Zone::utc(),
        by: vec![Dim::Model],
        ..UsageQuery::default()
    })?;
    let rows = rows.value.into_iter().map(|row| {
        let day = match row.bucket {
            Bucket::Day(day) => day.to_string(),
            _ => String::new(),
        };
        let model = row.by.into_iter().next().flatten();
        ((day, model.unwrap_or_default()), row.usage)
    });
    Ok(rows.collect())
}

fn model(request: &Request) -> &str {
    request.model.as_ref().map_or("", |model| model.as_str())
}

fn row(request: &Request) -> Result<String, Box<dyn Error>> {
    let session = request.session.as_ref();
    let session = session.map_or("", |session| session.as_str());
    let id = serde_json::to_value(&request.id)?;
    let key = match (request.id.message(), request.id.request()) {
        (Some(message), Some(sent)) => match id["part"].as_u64() {
            Some(part) => format!("{message}:{sent}#{part}"),
            None => format!("{message}:{sent}"),
        },
        _ => format!("nokey:{session}:{}", request.at.0),
    };
    let tokens = &request.tokens;
    let counts = [
        tokens.input,
        tokens.output,
        tokens.cache_read,
        tokens.cache_write_5m,
        tokens.cache_write_1h,
    ];
    let counts = counts
        .map(|count| count.unwrap_or(0).to_string())
        .join("\t");
    let thinking = tokens.thinking.map_or("-".to_owned(), |n| n.to_string());
    Ok(format!(
        "R\t{key}\t{}\t{}\t{counts}\t{thinking}\t{}\t{session}",
        request.at.0,
        model(request),
        u8::from(request.finished),
    ))
}

fn write(rows: &[String], days: &Days, mut out: impl Write) -> Result<(), Box<dyn Error>> {
    writeln!(out, "#pacer-parity 1\n#raw {:016} files=0", 0)?;
    for row in rows {
        writeln!(out, "{row}")?;
    }
    for ((day, model), usage) in days {
        let sums = &usage.tokens;
        let sums = [
            sums.input,
            sums.output,
            sums.cache_read,
            sums.cache_write_5m,
            sums.cache_write_1h,
            sums.thinking,
        ];
        let sums = sums.map(|sum| sum.sum.to_string()).join("\t");
        writeln!(out, "D\t{day}\t{model}\t{}\t{sums}", usage.requests)?;
    }
    out.flush()?;
    Ok(())
}
