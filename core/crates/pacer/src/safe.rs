//! Words that somebody else chose, on their way to a terminal.

/// What shows nothing or turns the text around: the controls, and the format characters that
/// reorder or hide (a name can read as another one, or hide what follows it). Not the two
/// joiners, U+200C and U+200D: Persian, Indic names and many emoji are not themselves without.
pub fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}' | '\u{061C}' | '\u{180E}'
                | '\u{200B}' | '\u{200E}' | '\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{FEFF}'
                | '\u{FFF9}'..='\u{FFFB}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

/// `text` as a terminal may have it. Lines stay lines.
pub fn for_terminal(text: &str) -> String {
    text.chars()
        .filter(|c| *c == '\n' || !is_hidden(*c))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_that_moves_hides_or_turns_the_text_reaches_a_terminal() {
        let text = "x\u{1b}[31m a\u{202e}b\u{200b}c\u{2066}d\u{feff}e\nf";
        assert_eq!(for_terminal(text), "x[31m abcde\nf");
        let joined = "\u{1f469}\u{200d}\u{1f680} می\u{200c}روم";
        assert_eq!(for_terminal(joined), joined);
    }
}
