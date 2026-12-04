//! rubocop-performance's `RegexpMetacharacter` mixin (MIT License, Copyright
//! (c) 2012-26 Bozhidar Batsov): whether a regexp's source is literal text
//! anchored at the start or end of the string, which a string method can do.
use std::sync::LazyLock;

use regex::Regex;
use ruby_prism::Node;

use crate::{
    cops::{
        settings::{Kind, Setting},
        style::correction,
    },
    source::SourceFile,
};

/// The mixin's `SafeMultiline` setting: `^` and `$` match at any line
/// break, so only `\A` and `\z` count unless it is off.
pub(crate) const SAFE_MULTILINE: Setting = Setting {
    name: "safe_multiline",
    kind: Kind::Flag,
};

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

/// `(regexp (str $text) (regopt))`: the text of a regexp literal without
/// options, which the pinned translator makes one `str` of Prism's decoded
/// source, unless a line break other than a continuation splits it.
pub(crate) fn literal_text(node: &Node<'_>) -> Option<String> {
    let regexp = node.as_regular_expression_node()?;
    if regexp.closing_loc().as_slice().len() != 1 || !one_line(regexp.content_loc().as_slice()) {
        return None;
    }
    String::from_utf8(regexp.unescaped().to_vec()).ok()
}

/// `(regexp (str _) (regopt …))`: a regexp literal whose text the pinned
/// translator makes exactly one `str` (not empty, not split by a line
/// break).
pub(crate) fn one_str(regexp: &ruby_prism::RegularExpressionNode<'_>) -> bool {
    let raw = regexp.content_loc();
    !raw.as_slice().is_empty() && one_line(raw.as_slice())
}

/// Whether a regexp's raw content is one line: no line break, other than a
/// `\`-continuation, with more after it.
fn one_line(raw: &[u8]) -> bool {
    let mut i = 0;
    while i < raw.len() {
        match raw[i] {
            // A continuation is `\` and a line break, `\r\n` too.
            b'\\' if raw[i + 1..].starts_with(b"\r\n") => i += 3,
            b'\\' => i += 2,
            b'\n' if i + 1 < raw.len() => return false,
            _ => i += 1,
        }
    }
    true
}

/// The value of the anchor-less `text`, `interpret_string_escapes`, encoded as
/// Ruby's `gsub` encodes it: `None` where Ruby raises, and RuboCop's
/// correction with it.
pub(crate) fn interpreted(text: &str, file: &SourceFile) -> Option<(Vec<u8>, bool)> {
    correction::interpret_string_escapes(text, file.match_pattern_binary())
}

/// `to_string_literal` of an [`interpreted`] value; `None` where rustocop
/// cannot write it.
pub(crate) fn string_literal(
    (value, binary): &(Vec<u8>, bool),
    file: &SourceFile,
) -> Option<String> {
    correction::to_string_literal_as(value, file, *binary)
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
