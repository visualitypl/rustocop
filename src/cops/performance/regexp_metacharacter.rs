//! rubocop-performance's `RegexpMetacharacter` mixin (MIT License, Copyright
//! (c) 2012-26 Bozhidar Batsov): whether a regexp's source is literal text
//! anchored at the start or end of the string, which a string method can do.
use std::sync::LazyLock;

use regex::Regex;

/// RuboCop's `Util::LITERAL_REGEX`: one character that only matches itself.
/// Ruby's `\w` and `\s` are ASCII.
const LITERAL: &str =
    r#"(?:[a-zA-Z0-9_ \t\r\n\f\v\-,"'!#%&<>=;:`~/]|\\[^AbBdDgGhHkpPRwWXsSzZ0-9])"#;

fn anchored(pattern: &'static LazyLock<Regex>, source: &str) -> bool {
    pattern.is_match(source)
}

/// `literal_at_start?`: `\Aliteral`, or `^literal` unless `safe_multiline`.
pub(crate) fn literal_at_start(source: &str, safe_multiline: bool) -> bool {
    static BACKSLASH_A: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A\\A{LITERAL}+\z")).unwrap());
    static CARET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A\^{LITERAL}+\z")).unwrap());
    anchored(&BACKSLASH_A, source) || (!safe_multiline && anchored(&CARET, source))
}

/// `literal_at_end?`: `literal\z`, or `literal$` unless `safe_multiline`.
pub(crate) fn literal_at_end(source: &str, safe_multiline: bool) -> bool {
    static BACKSLASH_Z: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A{LITERAL}+\\z\z")).unwrap());
    static DOLLAR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(&format!(r"\A{LITERAL}+\$\z")).unwrap());
    anchored(&BACKSLASH_Z, source) || (!safe_multiline && anchored(&DOLLAR, source))
}

/// `drop_start_metacharacter`: without its `\A` or `^`.
pub(crate) fn drop_start_metacharacter(source: &str) -> &str {
    source.strip_prefix(r"\A").unwrap_or_else(|| {
        let mut chars = source.chars();
        chars.next();
        chars.as_str()
    })
}

/// `drop_end_metacharacter`: without its `\z` or `$`.
pub(crate) fn drop_end_metacharacter(source: &str) -> &str {
    source.strip_suffix(r"\z").unwrap_or_else(|| {
        let mut chars = source.chars();
        chars.next_back();
        chars.as_str()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_text_with_an_anchor() {
        assert!(literal_at_start(r"\Afoo", true));
        assert!(literal_at_start(r"\Afoo\.bar\/\x41", true));
        assert!(!literal_at_start(r"^foo", true));
        assert!(literal_at_start(r"^foo", false));
        assert!(!literal_at_start(r"\A", true));
        assert!(!literal_at_start(r"\Afo.", true));
        assert!(!literal_at_start(r"\Afoo\d", true));
        assert!(!literal_at_start(r"\Afoo\1", true));
        assert!(literal_at_start("\\A\\é", true));
        assert!(!literal_at_start("\\Aé", true));
        assert!(literal_at_end(r"foo\z", true));
        assert!(!literal_at_end(r"foo\\z", true));
        assert!(literal_at_end(r"foo\\\z", true));
        assert!(!literal_at_end(r"foo$", true));
        assert!(literal_at_end(r"foo$", false));
        assert_eq!(drop_start_metacharacter(r"\Afoo"), "foo");
        assert_eq!(drop_start_metacharacter("^foo"), "foo");
        assert_eq!(drop_end_metacharacter(r"foo\z"), "foo");
        assert_eq!(drop_end_metacharacter("foo$"), "foo");
    }
}
