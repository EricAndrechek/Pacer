//! Reads the transcripts below a Claude Code folder and prints what they add up to:
//! counts only, never a name, a path or anything that was written.
//!
//!     cargo run --release -p pacer-source-claude --example read_transcripts -- \
//!         <folder> [--readers <n>] [--parity <file>] [--keep no]
//!
//! `<folder>` holds `projects`, as `~/.claude` does. With `--parity` the requests
//! are also written as `tools/parity/compare.py` reads them. That file holds ids,
//! so it does not belong in a repository. With `--keep no` nothing is kept, which
//! shows what reading alone takes.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::Duration;

use pacer_domain::{Fact, FactKey, Request, WriterId, Zone};
use pacer_ports::{Checkpoint, Gaps, UsageSource, Why};
use pacer_source_claude::{Places, Transcripts};

struct Options {
    folder: PathBuf,
    readers: Option<usize>,
    parity: Option<PathBuf>,
    keep: bool,
}

fn options() -> Result<Options, Box<dyn Error>> {
    let mut arguments = std::env::args_os().skip(1);
    let mut options = Options {
        folder: arguments.next().ok_or("which folder?")?.into(),
        readers: None,
        parity: None,
        keep: true,
    };
    while let Some(name) = arguments.next() {
        let value = arguments.next().ok_or("an option without a value")?;
        match name.to_str() {
            Some("--readers") => {
                options.readers = Some(value.to_str().ok_or("not a number")?.parse()?);
            }
            Some("--parity") => options.parity = Some(value.into()),
            Some("--keep") => options.keep = value != "no",
            _ => return Err("no such option".into()),
        }
    }
    Ok(options)
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = options()?;
    let places = Places {
        config_dir: Some(options.folder.into()),
        ..Places::default()
    };
    let mut source = Transcripts::new(places, WriterId::new("example"));
    if let Some(readers) = options.readers {
        source = source.readers(readers);
    }

    let mut facts: HashMap<FactKey, Fact> = HashMap::new();
    let mut checkpoints: HashMap<String, Checkpoint> = HashMap::new();
    let mut gaps: HashMap<String, Gaps> = HashMap::new();
    let mut batches = 0;
    let mut handed_over = 0;
    let (pass, took) = timed(|| {
        source.catch_up(None, &[], &mut |batch| {
            batches += 1;
            handed_over += batch.facts.len();
            for checkpoint in batch.checkpoints {
                checkpoints.insert(checkpoint.item.clone(), checkpoint);
            }
            for of in batch.gaps {
                gaps.insert(of.item.clone(), of);
            }
            for fact in batch.facts.into_iter().filter(|_| options.keep) {
                let key = fact.key();
                let merged = match facts.remove(&key) {
                    Some(known) => known.merge(fact),
                    None => fact,
                };
                facts.insert(key, merged);
            }
            Ok(())
        })
    });
    let pass = pass?;
    println!("read in                {took:.1?}");
    println!("transcripts            {}", checkpoints.len());
    println!("not opened             {}", pass.unread);
    println!("batches                {batches}");
    println!("facts handed over      {handed_over}");
    println!("facts                  {}", facts.len());

    // What a daemon does all day: nothing is new, and one file says it changed.
    let checkpoints: Vec<_> = checkpoints.into_values().collect();
    let (again, took) = timed(|| source.catch_up(None, &checkpoints, &mut |_| Ok(())));
    again?;
    println!("a look at everything   {took:.1?}");
    if let Some(one) = checkpoints.first() {
        let changed = [PathBuf::from(&one.item)];
        let known = std::slice::from_ref(one);
        let (again, took) = timed(|| source.catch_up(Some(&changed), known, &mut |_| Ok(())));
        again?;
        println!("a look at one          {took:.1?}");
    }

    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut requests = Vec::new();
    for fact in facts.into_values() {
        *kinds.entry(fact.kind().to_owned()).or_default() += 1;
        if let Fact::Error(error) = &fact {
            *kinds
                .entry(format!("  {}", error.kind.as_str()))
                .or_default() += 1;
        }
        if let Fact::Request(request) = fact {
            requests.push(request);
        }
    }
    for (kind, count) in kinds {
        println!("{kind:<22} {count}");
    }
    let finished = requests.iter().filter(|request| request.finished).count();
    let no_id = |request: &&Request| request.id.request().is_none();
    let no_id = requests.iter().filter(no_id).count();
    println!("finished               {finished}");
    println!("without an id          {no_id}");
    let mut sum = [0; 6];
    for request in &requests {
        add(&mut sum, request);
    }
    let names = [
        "input",
        "output",
        "cache read",
        "5 minute writes",
        "hour writes",
        "thinking",
    ];
    for (name, count) in names.iter().zip(sum) {
        println!("{name:<22} {count}");
    }
    let mut missed: BTreeMap<(Why, Option<String>), (u64, usize)> = BTreeMap::new();
    for gap in gaps.into_values().flat_map(|of| of.gaps) {
        let alike = missed.entry((gap.why, gap.client)).or_default();
        *alike = (alike.0 + gap.lines, alike.1 + 1);
    }
    for ((why, client), (lines, times)) in missed {
        let client = client.unwrap_or_default();
        println!("in no total: {why:?} {client} {lines} lines at {times} times");
    }
    for drift in &pass.drift {
        println!("drift: {drift}");
    }
    if let Some(path) = options.parity {
        write_parity(
            &requests,
            checkpoints.len(),
            BufWriter::new(File::create(path)?),
        )?;
    }
    Ok(())
}

/// The one use of a clock: to say how long reading takes is what this is for.
#[allow(clippy::disallowed_methods)]
fn timed<T>(work: impl FnOnce() -> T) -> (T, Duration) {
    let start = std::time::Instant::now();
    let result = work();
    (result, start.elapsed())
}

fn counts(request: &Request) -> [Option<u64>; 6] {
    let tokens = &request.tokens;
    [
        tokens.input,
        tokens.output,
        tokens.cache_read,
        tokens.cache_write_5m,
        tokens.cache_write_1h,
        tokens.thinking,
    ]
}

fn add(sum: &mut [u64; 6], request: &Request) {
    for (sum, count) in sum.iter_mut().zip(counts(request)) {
        *sum += count.unwrap_or(0);
    }
}

fn write_parity(
    requests: &[Request],
    files: usize,
    mut out: impl Write,
) -> Result<(), Box<dyn Error>> {
    let mut rows = Vec::with_capacity(requests.len());
    let mut days: BTreeMap<(String, String), (u64, [u64; 6])> = BTreeMap::new();
    for request in requests {
        let session = request
            .session
            .as_ref()
            .map_or("", |session| session.as_str());
        let model = request.model.as_ref().map_or("", |model| model.as_str());
        let id = serde_json::to_value(&request.id)?;
        let key = match (request.id.message(), request.id.request()) {
            (Some(message), Some(sent)) => match id["part"].as_u64() {
                Some(part) => format!("{message}:{sent}#{part}"),
                None => format!("{message}:{sent}"),
            },
            _ => format!("nokey:{session}:{}", request.at.0),
        };
        let [input, output, read, five_minutes, hour, thinking] = counts(request);
        let count = |count: Option<u64>| count.unwrap_or(0);
        rows.push(format!(
            "R\t{key}\t{}\t{model}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{session}",
            request.at.0,
            count(input),
            count(output),
            count(read),
            count(five_minutes),
            count(hour),
            thinking.map_or("-".to_owned(), |thinking| thinking.to_string()),
            u8::from(request.finished),
        ));
        let day = Zone::utc().day_of(request.at).to_string();
        let day = days.entry((day, model.to_owned())).or_default();
        day.0 += 1;
        add(&mut day.1, request);
    }
    rows.sort();
    writeln!(out, "#pacer-parity 1\n#raw {:016} files={files}", 0)?;
    for row in rows {
        writeln!(out, "{row}")?;
    }
    for ((day, model), (rows, sum)) in days {
        let sum = sum.map(|count| count.to_string()).join("\t");
        writeln!(out, "D\t{day}\t{model}\t{rows}\t{sum}")?;
    }
    out.flush()?;
    Ok(())
}
