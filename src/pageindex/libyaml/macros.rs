//! libyaml's character-class macros over the scanner's character buffer.
//!
//! The buffer holds the unread input; a missing character is the end of the input, which
//! libyaml represents with a NUL sentinel (`IS_Z`).

macro_rules! CHECK_AT {
    ($buffer:expr, $octet:expr, $offset:expr) => {
        $buffer.get($offset).copied() == Some($octet)
    };
}

macro_rules! CHECK {
    ($buffer:expr, $octet:expr) => {
        CHECK_AT!($buffer, $octet, 0)
    };
}

macro_rules! IS_ALPHA {
    ($buffer:expr) => {
        $crate::pageindex::libyaml::macros::is_alpha($buffer.get(0).copied())
    };
}

macro_rules! IS_DIGIT {
    ($buffer:expr) => {
        $buffer.get(0).is_some_and(char::is_ascii_digit)
    };
}

/// The value of the decimal digit at the front; callers check `IS_DIGIT` first.
macro_rules! AS_DIGIT {
    ($buffer:expr) => {
        $buffer
            .get(0)
            .and_then(|ch: &char| ch.to_digit(10))
            .unwrap_or(0)
    };
}

macro_rules! IS_HEX_AT {
    ($buffer:expr, $offset:expr) => {
        $buffer.get($offset).is_some_and(char::is_ascii_hexdigit)
    };
}

/// The value of the hex digit at `$offset`; callers check `IS_HEX_AT` first.
macro_rules! AS_HEX_AT {
    ($buffer:expr, $offset:expr) => {
        $buffer
            .get($offset)
            .and_then(|ch: &char| ch.to_digit(16))
            .unwrap_or(0)
    };
}

macro_rules! IS_Z {
    ($buffer:expr) => {
        $buffer.is_empty()
    };
}

macro_rules! IS_BOM {
    ($buffer:expr) => {
        CHECK!($buffer, '\u{feff}')
    };
}

macro_rules! IS_SPACE {
    ($buffer:expr) => {
        CHECK!($buffer, ' ')
    };
}

macro_rules! IS_TAB {
    ($buffer:expr) => {
        CHECK!($buffer, '\t')
    };
}

macro_rules! IS_BLANK_AT {
    ($buffer:expr, $offset:expr) => {
        $crate::pageindex::libyaml::macros::is_blank($buffer.get($offset).copied())
    };
}

macro_rules! IS_BLANK {
    ($buffer:expr) => {
        IS_BLANK_AT!($buffer, 0)
    };
}

macro_rules! IS_BREAK_AT {
    ($buffer:expr, $offset:expr) => {
        $crate::pageindex::libyaml::macros::is_break($buffer.get($offset).copied())
    };
}

macro_rules! IS_BREAK {
    ($buffer:expr) => {
        IS_BREAK_AT!($buffer, 0)
    };
}

macro_rules! IS_BREAKZ {
    ($buffer:expr) => {
        $crate::pageindex::libyaml::macros::is_breakz($buffer.get(0).copied())
    };
}

macro_rules! IS_BLANKZ_AT {
    ($buffer:expr, $offset:expr) => {
        $crate::pageindex::libyaml::macros::is_blankz($buffer.get($offset).copied())
    };
}

macro_rules! IS_BLANKZ {
    ($buffer:expr) => {
        IS_BLANKZ_AT!($buffer, 0)
    };
}

/// A character allowed in anchor names, tag handles and directive names.
pub const fn is_alpha(ch: Option<char>) -> bool {
    matches!(ch, Some('0'..='9' | 'A'..='Z' | 'a'..='z' | '_' | '-'))
}

/// A space or a tab.
pub const fn is_blank(ch: Option<char>) -> bool {
    matches!(ch, Some(' ' | '\t'))
}

/// A line break: CR, LF, NEL, LS or PS.
pub const fn is_break(ch: Option<char>) -> bool {
    matches!(ch, Some('\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}'))
}

/// A line break or the end of the input.
pub const fn is_breakz(ch: Option<char>) -> bool {
    ch.is_none() || is_break(ch)
}

/// A blank, a line break or the end of the input.
pub const fn is_blankz(ch: Option<char>) -> bool {
    is_blank(ch) || is_breakz(ch)
}

/// A character libyaml's reader accepts (`yaml_parser_update_buffer`): tab, LF, CR, printable
/// ASCII, NEL, and the BMP above U+00A0 except surrogates and U+FFFE/U+FFFF, plus every
/// supplementary-plane character.
pub const fn is_reader_printable(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n'
            | '\r'
            | '\u{20}'..='\u{7e}'
            | '\u{85}'
            | '\u{a0}'..='\u{d7ff}'
            | '\u{e000}'..='\u{fffd}'
            | '\u{10000}'..='\u{10ffff}'
    )
}

#[cfg(test)]
mod tests {
    use super::{is_alpha, is_blankz, is_reader_printable};

    #[test]
    fn reader_accepts_libyaml_printable_set() {
        for ch in [
            '\t', '\n', '\r', ' ', '~', '\u{85}', '\u{a0}', '\u{feff}', '🎉',
        ] {
            assert!(is_reader_printable(ch), "{ch:?}");
        }
        for ch in [
            '\0', '\u{7}', '\u{7f}', '\u{84}', '\u{9f}', '\u{fffe}', '\u{ffff}',
        ] {
            assert!(!is_reader_printable(ch), "{ch:?}");
        }
    }

    #[test]
    fn classes() {
        assert!(is_alpha(Some('_')) && !is_alpha(Some('.')) && !is_alpha(None));
        assert!(is_blankz(None) && is_blankz(Some('\u{2028}')) && !is_blankz(Some('x')));
    }
}
