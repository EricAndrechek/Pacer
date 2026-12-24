//! The few lines of SPDX that a crate's `license` field needs: `OR`, `AND`, brackets, and
//! the old `/` that means `OR`. Small on purpose; a `WITH` exception is read as part of the
//! name, so it is never one that we accept.

use std::collections::BTreeSet;

/// Licences that we accept, in the order that one is taken where a crate offers a choice:
/// MIT, then Apache-2.0, then the others.
pub const ACCEPTED: &[&str] = &[
    "MIT",
    "Apache-2.0",
    "MIT-0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "0BSD",
    "Unlicense",
    "CC0-1.0",
    "Unicode-3.0",
    "CDLA-Permissive-2.0",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    Id(String),
    And(Vec<Expr>),
    Or(Vec<Expr>),
}

pub fn parse(text: &str) -> Result<Expr, String> {
    let tokens = tokens(text);
    let mut at = 0;
    let expr = or(&tokens, &mut at)?;
    if at != tokens.len() {
        return Err(format!("“{text}” has {} where it ends", tokens[at]));
    }
    Ok(expr)
}

fn tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut word = String::new();
    let end = |word: &mut String, tokens: &mut Vec<String>| {
        if !word.is_empty() {
            tokens.push(std::mem::take(word));
        }
    };
    for c in text.chars() {
        match c {
            '(' | ')' => {
                end(&mut word, &mut tokens);
                tokens.push(c.to_string());
            }
            // The old way to write OR.
            '/' => {
                end(&mut word, &mut tokens);
                tokens.push("OR".to_owned());
            }
            c if c.is_whitespace() => end(&mut word, &mut tokens),
            c => word.push(c),
        }
    }
    end(&mut word, &mut tokens);
    tokens
}

fn or(tokens: &[String], at: &mut usize) -> Result<Expr, String> {
    let mut parts = vec![and(tokens, at)?];
    while tokens.get(*at).map(String::as_str) == Some("OR") {
        *at += 1;
        parts.push(and(tokens, at)?);
    }
    Ok(if parts.len() == 1 {
        parts.remove(0)
    } else {
        Expr::Or(parts)
    })
}

fn and(tokens: &[String], at: &mut usize) -> Result<Expr, String> {
    let mut parts = vec![atom(tokens, at)?];
    while tokens.get(*at).map(String::as_str) == Some("AND") {
        *at += 1;
        parts.push(atom(tokens, at)?);
    }
    Ok(if parts.len() == 1 {
        parts.remove(0)
    } else {
        Expr::And(parts)
    })
}

fn atom(tokens: &[String], at: &mut usize) -> Result<Expr, String> {
    let Some(token) = tokens.get(*at) else {
        return Err("the expression ends where a licence should be".to_owned());
    };
    *at += 1;
    match token.as_str() {
        "(" => {
            let inside = or(tokens, at)?;
            if tokens.get(*at).map(String::as_str) != Some(")") {
                return Err("a bracket is not closed".to_owned());
            }
            *at += 1;
            Ok(inside)
        }
        ")" | "AND" | "OR" => Err(format!("{token} is where a licence should be")),
        id => {
            // `MIT WITH exception`: one name, which is not on our list.
            if tokens.get(*at).map(String::as_str) == Some("WITH") {
                let exception = tokens.get(*at + 1).map_or("", String::as_str);
                *at += 2;
                return Ok(Expr::Id(format!("{id} WITH {exception}")));
            }
            Ok(Expr::Id(id.to_owned()))
        }
    }
}

/// What the window program may take besides [`ACCEPTED`], and only where a crate offers nothing
/// on that list: Slint, under the GPL's terms (docs/window-design.md); and the Boost licence of
/// the clipboard crates of Windows, which the GPL can include. Never the engine's.
pub const WINDOW_ALSO: &[&str] = &["GPL-3.0-only", "BSL-1.0"];

/// The licences whose texts have to go with a crate: for each `OR` the one that comes first
/// in [`ACCEPTED`], and all of what an `AND` asks. `Err` names what is not accepted when no
/// way through the expression is.
#[cfg(test)]
pub fn choose(expr: &Expr) -> Result<BTreeSet<String>, String> {
    choose_from(expr, ACCEPTED)
}

/// [`choose`], from `accepted` in its order.
pub fn choose_from(expr: &Expr, accepted: &[&str]) -> Result<BTreeSet<String>, String> {
    match expr {
        Expr::Id(id) if accepted.contains(&id.as_str()) => Ok(BTreeSet::from([id.clone()])),
        Expr::Id(id) => Err(id.clone()),
        Expr::And(parts) => {
            let mut all = BTreeSet::new();
            for part in parts {
                all.extend(choose_from(part, accepted)?);
            }
            Ok(all)
        }
        Expr::Or(parts) => {
            let mut options: Vec<(Vec<usize>, BTreeSet<String>)> = Vec::new();
            let mut refused = Vec::new();
            for part in parts {
                match choose_from(part, accepted) {
                    Ok(set) => options.push((ranks(&set, accepted), set)),
                    Err(id) => refused.push(id),
                }
            }
            // The best list of ranks wins; a list that is a prefix of another has fewer licences.
            options.sort();
            options
                .into_iter()
                .next()
                .map(|(_, set)| set)
                .ok_or_else(|| refused.join(" or "))
        }
    }
}

fn ranks(set: &BTreeSet<String>, accepted: &[&str]) -> Vec<usize> {
    let mut ranks: Vec<usize> = set
        .iter()
        .filter_map(|id| accepted.iter().position(|known| known == id))
        .collect();
    ranks.sort_unstable();
    ranks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chosen(text: &str) -> Result<Vec<String>, String> {
        let set = choose(&parse(text)?)?;
        Ok(set.into_iter().collect())
    }

    #[test]
    fn a_choice_takes_mit_then_apache_then_the_others() {
        assert_eq!(chosen("MIT OR Apache-2.0").unwrap(), ["MIT"]);
        assert_eq!(chosen("Apache-2.0 OR MIT").unwrap(), ["MIT"]);
        assert_eq!(chosen("Zlib OR Apache-2.0 OR MIT").unwrap(), ["MIT"]);
        assert_eq!(chosen("Unlicense OR Apache-2.0").unwrap(), ["Apache-2.0"]);
        assert_eq!(chosen("ISC OR Zlib").unwrap(), ["ISC"]);
        assert_eq!(
            chosen("GPL-3.0-only OR BSD-3-Clause").unwrap(),
            ["BSD-3-Clause"]
        );
    }

    #[test]
    fn the_old_slash_is_or() {
        assert_eq!(chosen("MIT/Apache-2.0").unwrap(), ["MIT"]);
        assert_eq!(chosen("Apache-2.0/ISC").unwrap(), ["Apache-2.0"]);
    }

    #[test]
    fn and_asks_for_all() {
        assert_eq!(
            chosen("ISC AND (Apache-2.0 OR ISC)").unwrap(),
            ["Apache-2.0", "ISC"]
        );
        assert_eq!(
            chosen(
                "ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause \
                 AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0)"
            )
            .unwrap(),
            ["Apache-2.0", "BSD-3-Clause", "ISC", "MIT"]
        );
    }

    #[test]
    fn and_binds_tighter_than_or_and_brackets_change_that() {
        // MIT, or both of the others: MIT is the better way.
        assert_eq!(chosen("MIT OR ISC AND Zlib").unwrap(), ["MIT"]);
        assert_eq!(
            chosen("GPL-2.0-only OR ISC AND Zlib").unwrap(),
            ["ISC", "Zlib"]
        );
        assert_eq!(chosen("(MIT OR Zlib) AND ISC").unwrap(), ["ISC", "MIT"]);
    }

    #[test]
    fn what_is_not_accepted_is_named() {
        assert_eq!(chosen("GPL-3.0-only").unwrap_err(), "GPL-3.0-only");
        assert_eq!(chosen("MIT AND LGPL-2.1").unwrap_err(), "LGPL-2.1");
        assert_eq!(
            chosen("GPL-2.0-only OR MPL-2.0").unwrap_err(),
            "GPL-2.0-only or MPL-2.0"
        );
        // An exception makes it another licence.
        assert_eq!(
            chosen("Apache-2.0 WITH LLVM-exception").unwrap_err(),
            "Apache-2.0 WITH LLVM-exception"
        );
    }

    #[test]
    fn the_window_takes_the_gpl_only_where_nothing_else_is_offered() {
        let window: Vec<&str> = ACCEPTED.iter().chain(WINDOW_ALSO).copied().collect();
        let from = |text: &str| {
            choose_from(&parse(text).unwrap(), &window)
                .map(|set| set.into_iter().collect::<Vec<_>>())
        };
        let slint =
            "GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0";
        assert_eq!(from(slint).unwrap(), ["GPL-3.0-only"]);
        assert_eq!(from("GPL-3.0-only OR MIT").unwrap(), ["MIT"]);
        // The engine's programs never take it.
        assert!(chosen(slint).is_err());
    }

    #[test]
    fn a_broken_expression_is_an_error_and_not_a_guess() {
        for broken in ["", "MIT OR", "(MIT", "MIT)", "AND MIT", "MIT MIT"] {
            assert!(parse(broken).is_err(), "{broken:?}");
        }
    }
}
