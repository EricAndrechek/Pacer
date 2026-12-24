//! The licence texts of a crate, and which licence each one is.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// What a crate has of texts besides its root folder, by crate name: C code that it compiles in
/// brings its own licences, and the crate's own file does not hold them.
///
/// Fiat's is the one of the three that it names in its own LICENSE that the published crate
/// has a file for (s2n-bignum and Jitter Entropy have none there); the other two are in that
/// LICENSE itself, which has the texts of every licence it names.
const INSIDE: &[(&str, &[&str])] = &[("aws-lc-sys", &["aws-lc/third_party/fiat/LICENSE"])];

/// The files of a crate that hold a licence: by their names at its root, and the ones above.
pub fn files(name: &str, dir: &Path) -> Result<Vec<(String, String)>, String> {
    let mut found = Vec::new();
    let entries = fs::read_dir(dir).map_err(|error| format!("{name}: {error}"))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("{name}: {error}"))?;
        let file = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_file() && looks_like_one(&file) {
            found.push((file, read(name, &entry.path())?));
        }
    }
    for (crate_name, paths) in INSIDE {
        if *crate_name == name {
            for path in *paths {
                found.push(((*path).to_owned(), read(name, &dir.join(path))?));
            }
        }
    }
    found.sort();
    Ok(found)
}

fn read(name: &str, path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|error| format!("{name}: {}: {error}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn looks_like_one(file: &str) -> bool {
    let file = file.to_ascii_lowercase();
    ["licen", "copying", "unlicense", "notice"]
        .iter()
        .any(|start| file.starts_with(start))
}

pub fn is_notice(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    name.to_ascii_lowercase().starts_with("notice")
}

/// The licences that a text is, by the words that only each has. A file may hold several, as
/// aws-lc's does; none, when it only says where to look.
pub fn licences_in(text: &str) -> BTreeSet<&'static str> {
    let text = squeeze(text);
    let has = |words: &str| text.contains(words);
    let mut found = BTreeSet::new();
    let granted = has("permission is hereby granted, free of charge");
    // Boost's grant begins as MIT's does.
    let boost = has("boost software license") && has("version 1.0");
    // "(including the next paragraph)" between the two halves is the X11 wording of MIT.
    let kept = has("copyright notice and this permission notice") && has("shall be included");
    if boost {
        found.insert("BSL-1.0");
    } else if granted && kept {
        found.insert("MIT");
    } else if granted {
        found.insert("MIT-0");
    }
    if has("apache license") && has("version 2.0") {
        found.insert("Apache-2.0");
    }
    if has("redistribution and use in source and binary forms") {
        found.insert(
            if has("neither the name") || has("may be used to endorse") {
                "BSD-3-Clause"
            } else {
                "BSD-2-Clause"
            },
        );
    }
    if has("permission to use, copy, modify, and/or distribute this software for any purpose") {
        found.insert(if has("provided that the above copyright notice") {
            "ISC"
        } else {
            "0BSD"
        });
    }
    if has("this software is provided 'as-is'") && has("altered source versions must be plainly") {
        found.insert("Zlib");
    }
    if has("this is free and unencumbered software released into the public domain") {
        found.insert("Unlicense");
    }
    if has("cc0 1.0 universal") {
        found.insert("CC0-1.0");
    }
    if has("unicode license v3") {
        found.insert("Unicode-3.0");
    }
    if has("community data license agreement") && has("version 2.0") {
        found.insert("CDLA-Permissive-2.0");
    }
    // Its own text cannot say which: "only" or "or later" is in what each file says of it.
    if has("gnu general public license version 3, 29 june 2007") {
        found.extend(["GPL-3.0-only", "GPL-3.0-or-later"]);
    }
    found
}

/// The text of `id` in a REUSE `LICENSES` folder, where Slint's crates keep theirs.
pub fn reuse(name: &str, dir: &Path, id: &str) -> Result<Option<String>, String> {
    for extension in ["txt", "md"] {
        let path = dir.join("LICENSES").join(format!("{id}.{extension}"));
        if path.is_file() {
            return read(name, &path).map(Some);
        }
    }
    Ok(None)
}

/// Lower case, one space between words, straight quotes: for finding words, not for printing.
fn squeeze(text: &str) -> String {
    let plain: String = text
        .chars()
        .map(|c| match c {
            '‘' | '’' | '`' => '\'',
            '“' | '”' => '"',
            c => c.to_ascii_lowercase(),
        })
        .collect();
    // A licence in a comment: `// Permission is hereby granted`.
    let bare = plain.lines().map(|line| {
        let line = line.trim_start();
        line.trim_start_matches(['/', '#', '*', ' '])
    });
    bare.collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text as it is printed: the same bytes, but for line ends and spaces at the ends of lines,
/// which differ between files of one licence without meaning anything.
pub fn tidy(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIT: &str = "Copyright (c) 2020 Acme\n\nPermission is hereby granted, free of charge, to any person\nobtaining a copy of this software, to deal in the Software.\n\nThe above copyright notice and this permission notice shall be\nincluded in all copies.";

    #[test]
    fn mit_is_found_however_its_lines_break() {
        assert_eq!(licences_in(MIT), BTreeSet::from(["MIT"]));
        assert_eq!(
            licences_in("PERMISSION is hereby granted, free of charge, to anyone, to deal."),
            BTreeSet::from(["MIT-0"])
        );
    }

    #[test]
    fn mit_in_x11_words_and_boost_are_told_apart() {
        let x11 = "Permission is hereby granted, free of charge, to any person.\n\nThe above copyright notice and this permission notice (including the next paragraph) shall be included in all copies.";
        assert_eq!(licences_in(x11), BTreeSet::from(["MIT"]));
        let boost = "Boost Software License - Version 1.0 - August 17th, 2003\n\nPermission is hereby granted, free of charge, to any person or organization";
        assert_eq!(licences_in(boost), BTreeSet::from(["BSL-1.0"]));
    }

    #[test]
    fn a_file_with_several_licences_has_them_all() {
        let both = format!("{MIT}\n\nApache License\nVersion 2.0, January 2004");
        assert_eq!(licences_in(&both), BTreeSet::from(["Apache-2.0", "MIT"]));
    }

    #[test]
    fn isc_and_zero_clause_bsd_differ_by_one_condition() {
        let fee = "Permission to use, copy, modify, and/or distribute this software for any purpose with or without fee is hereby granted";
        assert_eq!(licences_in(fee), BTreeSet::from(["0BSD"]));
        let isc = format!(
            "{fee}, provided that the above copyright notice and this permission notice appear"
        );
        assert_eq!(licences_in(&isc), BTreeSet::from(["ISC"]));
    }

    #[test]
    fn a_licence_in_a_comment_is_found() {
        let fee = "// Permission to use, copy, modify, and/or distribute this software for any\n// purpose with or without fee is hereby granted, provided that the above\n// copyright notice and this permission notice appear in all copies.";
        assert_eq!(licences_in(fee), BTreeSet::from(["ISC"]));
    }

    #[test]
    fn the_gpl_is_found_and_the_lesser_one_is_not() {
        let gpl = "GNU GENERAL PUBLIC LICENSE\n   Version 3, 29 June 2007\n\n Copyright (C) 2007";
        assert_eq!(
            licences_in(gpl),
            BTreeSet::from(["GPL-3.0-only", "GPL-3.0-or-later"])
        );
        let lesser = "GNU LESSER GENERAL PUBLIC LICENSE\n   Version 3, 29 June 2007\n\nthe GNU General Public License";
        assert!(licences_in(lesser).is_empty());
    }

    #[test]
    fn a_pointer_is_no_licence() {
        assert!(licences_in("Dual licensed: see UNLICENSE or LICENSE-MIT.").is_empty());
    }

    #[test]
    fn tidying_keeps_the_words_and_drops_the_invisible() {
        assert_eq!(tidy("\r\n\nA  \r\n b\t\r\n\r\n"), "A\n b");
    }

    #[test]
    fn notices_are_found_by_name() {
        assert!(is_notice("NOTICE"));
        assert!(is_notice("sub/notice.txt"));
        assert!(!is_notice("LICENSE"));
    }
}
